//! ACP JSON-RPC over stdio, forwarding prompts to an engine-server.
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, mpsc, oneshot},
};
use vectora_engine::{acp, harness::ConversationEvent};

struct Session {
    messages: Vec<Value>,
    active: Option<String>,
    cancelled: bool,
}
struct Bridge {
    http: reqwest::Client,
    base: String,
    token: String,
    template: Value,
    sessions: Mutex<HashMap<String, Session>>,
    permissions: Mutex<HashMap<String, (String, oneshot::Sender<bool>)>>,
    output: mpsc::Sender<Value>,
    serial: AtomicU64,
}
impl Bridge {
    fn id(&self) -> String {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!(
            "acp-{time}-{}-{}",
            std::process::id(),
            self.serial.fetch_add(1, Ordering::Relaxed)
        )
    }
    async fn send(&self, v: Value) {
        let _ = self.output.send(v).await;
    }
    async fn post(&self, path: &str, body: Value, key: Option<&str>) -> bool {
        let mut req = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body);
        if let Some(key) = key {
            req = req.header("Idempotency-Key", key);
        }
        req.send().await.is_ok_and(|r| r.status().is_success())
    }
    async fn prompt(self: Arc<Self>, rpc_id: Value, p: acp::AcpPrompt, ready: oneshot::Sender<()>) {
        let text = match p.text() {
            Ok(t) => t,
            Err(_) => {
                self.error(rpc_id, -32602).await;
                return;
            }
        };
        let run = self.id();
        let key = self.id();
        let mut body = self.template.clone();
        {
            let mut sessions = self.sessions.lock().await;
            let Some(session) = sessions.get_mut(&p.session_id) else {
                drop(sessions);
                self.error(rpc_id, -32602).await;
                return;
            };
            if session.active.is_some() {
                drop(sessions);
                self.error(rpc_id, -32000).await;
                return;
            }
            session.active = Some(run.clone());
            session.cancelled = false;
            let mut messages = session.messages.clone();
            messages.push(json!({"role":"user","content":text}));
            body["identity"]["run_id"] = json!(run);
            body["identity"]["turn_id"] = json!(key);
            body["identity"]["idempotency_key"] = json!(key);
            body["identity"]["thread_id"] = json!(p.session_id);
            body["request"]["messages"] = json!(messages);
        }
        let _ = ready.send(());
        let mut answer = String::new();
        let mut reason = None;
        if self.post("/v1/runs", body, Some(&key)).await {
            // Only commit the prompt after the server accepts the run.
            if let Some(session) = self.sessions.lock().await.get_mut(&p.session_id) {
                session.messages.push(json!({"role":"user","content":text}));
            }
            let cancelled = self
                .sessions
                .lock()
                .await
                .get(&p.session_id)
                .is_some_and(|s| s.cancelled);
            if cancelled {
                self.post(&format!("/v1/runs/{run}/cancel"), json!({}), None)
                    .await;
            }
            let response = self
                .http
                .get(format!("{}/v1/runs/{run}/events", self.base))
                .bearer_auth(&self.token)
                .send()
                .await;
            if let Ok(response) = response
                && response.status().is_success()
            {
                let mut stream = response.bytes_stream();
                let mut buffer = Vec::new();
                'events: while let Some(Ok(chunk)) = stream.next().await {
                    buffer.extend_from_slice(&chunk);
                    if buffer.len() > 4 * 1024 * 1024 {
                        break;
                    }
                    while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                        let line: Vec<_> = buffer.drain(..=end).collect();
                        let Some(data) = line.strip_prefix(b"data:") else {
                            continue;
                        };
                        let Ok(event) = serde_json::from_slice::<ConversationEvent>(data) else {
                            continue;
                        };
                        if let Some(update) = acp::session_update(&p.session_id, &event) {
                            self.send(update).await;
                        }
                        match &event.kind {
                            vectora_engine::harness::ConversationEventKind::MessageDelta {
                                text,
                            } => answer.push_str(text),
                            vectora_engine::harness::ConversationEventKind::ApprovalRequested {
                                approval_id,
                            } => {
                                let permission_id = self.id();
                                let (tx, rx) = oneshot::channel();
                                self.permissions
                                    .lock()
                                    .await
                                    .insert(permission_id.clone(), (p.session_id.clone(), tx));
                                self.send(json!({"jsonrpc":"2.0","id":permission_id,"method":"session/request_permission",
                                        "params":acp::permission_request(&p.session_id, approval_id, "Tool execution")})).await;
                                let approved =
                                    tokio::time::timeout(std::time::Duration::from_secs(120), rx)
                                        .await
                                        .ok()
                                        .and_then(Result::ok)
                                        .unwrap_or(false);
                                self.permissions.lock().await.remove(&permission_id);
                                // The host issues a short-lived grant only after an explicit client approval.
                                let now = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_millis() as u64;
                                let grant = approved.then(|| json!({"contract_version":1,"binding_digest":approval_id,
                                        "approved_by":"acp-client","issued_at_ms":now,"expires_at_ms":now.saturating_add(60000)}));
                                if !self.post(&format!("/v1/runs/{run}/approvals/{approval_id}"),
                                        json!({"approval_id":approval_id,"approved":approved,"grant":grant}), None).await { break 'events; }
                            }
                            vectora_engine::harness::ConversationEventKind::Terminal { status } => {
                                reason = acp::stop_reason(status);
                                break 'events;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        {
            let mut sessions = self.sessions.lock().await;
            if let Some(s) = sessions.get_mut(&p.session_id) {
                s.active = None;
                if !answer.is_empty() {
                    s.messages
                        .push(json!({"role":"assistant","content":answer}));
                }
            }
        }
        if let Some(reason) = reason {
            self.send(json!({"jsonrpc":"2.0","id":rpc_id,"result":{"stopReason":reason}}))
                .await;
        } else {
            self.error(rpc_id, -32000).await;
        }
    }
    async fn error(&self, id: Value, code: i32) {
        self.send(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"Request failed"}}),
        )
        .await;
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base = std::env::var("ENGINE_SERVER_URL")?
        .trim_end_matches('/')
        .to_owned();
    let token = std::env::var("ENGINE_SERVER_TOKEN")?;
    let template: Value =
        serde_json::from_slice(&std::fs::read(std::env::var("ENGINE_ACP_RUN_TEMPLATE")?)?)?;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let (output, mut receiver) = mpsc::channel::<Value>(128);
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(value) = receiver.recv().await {
            let mut bytes = serde_json::to_vec(&value).unwrap_or_default();
            bytes.push(b'\n');
            if stdout.write_all(&bytes).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });
    let bridge = Arc::new(Bridge {
        http,
        base,
        token,
        template,
        sessions: Mutex::new(HashMap::new()),
        permissions: Mutex::new(HashMap::new()),
        output,
        serial: AtomicU64::new(0),
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        if line.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let params = &msg["params"];
        match msg["method"].as_str() {
            Some("initialize") => match acp::initialize(params) {
                Ok(result) => {
                    bridge
                        .send(json!({"jsonrpc":"2.0","id":id,"result":result}))
                        .await
                }
                Err(_) => bridge.error(id, -32602).await,
            },
            Some("session/new") => {
                let session = bridge.id();
                bridge.sessions.lock().await.insert(
                    session.clone(),
                    Session {
                        messages: vec![],
                        active: None,
                        cancelled: false,
                    },
                );
                bridge
                    .send(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":session}}))
                    .await;
            }
            Some("session/prompt") => {
                match serde_json::from_value::<acp::AcpPrompt>(params.clone()) {
                    Ok(prompt) => {
                        let bridge = bridge.clone();
                        let (ready_tx, ready_rx) = oneshot::channel();
                        tokio::spawn(async move {
                            bridge.prompt(id, prompt, ready_tx).await;
                        });
                        let _ = ready_rx.await;
                    }
                    Err(_) => bridge.error(id, -32602).await,
                }
            }
            Some("session/cancel") => {
                let session = params["sessionId"].as_str().unwrap_or_default();
                let run = {
                    let mut sessions = bridge.sessions.lock().await;
                    sessions.get_mut(session).and_then(|s| {
                        s.cancelled = true;
                        s.active.clone()
                    })
                };
                {
                    let mut permissions = bridge.permissions.lock().await;
                    let keys: Vec<_> = permissions
                        .iter()
                        .filter(|(_, (id, _))| id == session)
                        .map(|(key, _)| key.clone())
                        .collect();
                    for key in keys {
                        if let Some((_, sender)) = permissions.remove(&key) {
                            let _ = sender.send(false);
                        }
                    }
                }
                if let Some(run) = run {
                    let bridge = bridge.clone();
                    tokio::spawn(async move {
                        bridge
                            .post(&format!("/v1/runs/{run}/cancel"), json!({}), None)
                            .await;
                    });
                }
            }
            None => {
                if let Some((_, sender)) = bridge
                    .permissions
                    .lock()
                    .await
                    .remove(id.as_str().unwrap_or_default())
                {
                    let _ = sender.send(acp::permission_decision(&msg["result"]).unwrap_or(false));
                }
            }
            _ => {
                if !id.is_null() {
                    bridge.error(id, -32601).await;
                }
            }
        }
    }
    drop(bridge);
    let _ = writer.await;
    Ok(())
}
