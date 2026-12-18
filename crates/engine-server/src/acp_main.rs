//! ACP JSON-RPC over stdio, forwarding prompts to an engine-server.
mod acp_stream;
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
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, mpsc, oneshot},
};
use vectora_engine::acp;

struct Session {
    messages: Vec<Value>,
    version: u64,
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
            .timeout(std::time::Duration::from_secs(30))
            .json(&body);
        if let Some(key) = key {
            req = req.header("Idempotency-Key", key);
        }
        req.send().await.is_ok_and(|r| r.status().is_success())
    }
    async fn post_record(&self, path: &str, body: Value) -> Option<Value> {
        self.http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(30))
            .json(&body)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()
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
        let (version, mut messages) = {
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
            (session.version, session.messages.clone())
        };
        let _ = ready.send(());
        let message = json!({"role":"user","content":text});
        let started = self
            .post_record(
                &format!("/v1/sessions/{}/entries", p.session_id),
                json!({"expected_version":version,"idempotency_key":format!("{run}:start"),
                "entry":{"type":"turn_started","run_id":run,"message":message}}),
            )
            .await;
        let Some(sequence) = started.as_ref().and_then(|v| v["sequence"].as_u64()) else {
            // The append may have succeeded. Reload the durable session before retrying.
            self.sessions.lock().await.remove(&p.session_id);
            self.error(rpc_id, -32000).await;
            return;
        };
        messages.push(message);
        if let Some(session) = self.sessions.lock().await.get_mut(&p.session_id) {
            session.version = sequence;
            session.messages = messages.clone();
        }
        if !self.admit(&p.session_id, &run, &messages).await {
            // Keep the durable turn claim. session/load retries admission with
            // the same identity and input after an uncertain response.
            self.sessions.lock().await.remove(&p.session_id);
            self.error(rpc_id, -32000).await;
            return;
        }
        self.follow(Some(rpc_id), p.session_id, run).await;
    }

    async fn admit(&self, session: &str, run: &str, messages: &[Value]) -> bool {
        let mut body = self.template.clone();
        body["identity"]["run_id"] = json!(run);
        body["identity"]["turn_id"] = json!(run);
        body["identity"]["idempotency_key"] = json!(run);
        body["identity"]["thread_id"] = json!(session);
        body["request"]["messages"] = json!(messages);
        self.post("/v1/runs", body, Some(run)).await
    }

    async fn follow(&self, rpc_id: Option<Value>, session_id: String, run: String) {
        let mut answer = String::new();
        let mut reason = None;
        let mut terminal = false;
        {
            let cancelled = self
                .sessions
                .lock()
                .await
                .get(&session_id)
                .is_some_and(|s| s.cancelled);
            if cancelled {
                self.post(&format!("/v1/runs/{run}/cancel"), json!({}), None)
                    .await;
            }
            let mut cursor: Option<(String, u64)> = None;
            'connections: for attempt in 0..3 {
                if attempt > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(200 * attempt)).await;
                }
                let mut request = self
                    .http
                    .get(format!("{}/v1/runs/{run}/events", self.base))
                    .bearer_auth(&self.token);
                if let Some((id, _)) = &cursor {
                    request = request.header("Last-Event-ID", id);
                }
                let response =
                    match tokio::time::timeout(std::time::Duration::from_secs(30), request.send())
                        .await
                    {
                        Ok(Ok(response)) if response.status().is_success() => response,
                        Ok(Ok(response)) if response.status().is_client_error() => break,
                        _ => continue,
                    };
                let mut stream = response.bytes_stream();
                let mut decoder = acp_stream::Decoder::default();
                loop {
                    let chunk = match tokio::time::timeout(
                        std::time::Duration::from_secs(120),
                        stream.next(),
                    )
                    .await
                    {
                        Ok(Some(Ok(chunk))) => chunk,
                        Ok(None) => break,
                        _ => continue 'connections,
                    };
                    let Ok(events) = decoder.push(&chunk) else {
                        break 'connections;
                    };
                    for event in events {
                        if !acp_stream::correlated(
                            &event,
                            &run,
                            &session_id,
                            cursor.as_ref().map(|(_, seq)| *seq),
                        ) {
                            break 'connections;
                        }
                        let next_cursor = (event.event_id.clone(), event.sequence);
                        if let Some(update) = acp::session_update(&session_id, &event) {
                            self.send(update).await;
                        }
                        match &event.kind {
                            vectora_engine::harness::ConversationEventKind::MessageDelta {
                                text,
                            } => answer.push_str(text),
                            vectora_engine::harness::ConversationEventKind::ToolCallRequested {
                                ..
                            } => {
                                answer.clear();
                            }
                            vectora_engine::harness::ConversationEventKind::ApprovalRequested {
                                approval_id,
                            } => {
                                let permission_id = self.id();
                                let (tx, rx) = oneshot::channel();
                                self.permissions
                                    .lock()
                                    .await
                                    .insert(permission_id.clone(), (session_id.clone(), tx));
                                self.send(json!({"jsonrpc":"2.0","id":permission_id,"method":"session/request_permission",
                                        "params":acp::permission_request(&session_id, approval_id, "Tool execution")})).await;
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
                                        json!({"approval_id":approval_id,"approved":approved,"grant":grant}), None).await { break 'connections; }
                            }
                            vectora_engine::harness::ConversationEventKind::Terminal { status } => {
                                reason = acp::stop_reason(status);
                                terminal = !matches!(status, vectora_engine::harness::ConversationTerminalStatus::RecoveryRequired);
                                break 'connections;
                            }
                            _ => {}
                        }
                        cursor = Some(next_cursor);
                    }
                }
            }
        }
        let session = self
            .sessions
            .lock()
            .await
            .get(&session_id)
            .map(|s| (s.version, s.messages.len()));
        // The durable run transcript includes complete tool rounds. Store only
        // the suffix after the admitted session input.
        let transcript: Option<Value> = if terminal {
            async {
                self.http
                    .get(format!("{}/v1/runs/{run}/transcript", self.base))
                    .bearer_auth(&self.token)
                    .timeout(std::time::Duration::from_secs(30))
                    .send()
                    .await
                    .ok()?
                    .error_for_status()
                    .ok()?
                    .json()
                    .await
                    .ok()
            }
            .await
        } else {
            None
        };
        let output = match (&transcript, session) {
            (Some(t), Some((_, prefix))) => t["messages"]
                .as_array()
                .filter(|m| m.len() >= prefix)
                .map(|m| m[prefix..].to_vec()),
            _ => None,
        };
        let output = output.map(|mut messages| {
            if !answer.is_empty() {
                messages.push(json!({"role":"assistant","content":answer}));
            }
            messages
        });
        let version = session.map(|s| s.0);
        let persisted = match version {
            Some(version) if terminal && output.is_some() => {
                self.post_record(
                    &format!("/v1/sessions/{session_id}/entries"),
                    json!({"expected_version":version,"idempotency_key":format!("{run}:finish"),
                    "entry":{"type":"turn_finished","run_id":run,"messages":output,
                        "outcome":reason.unwrap_or("failed")}}),
                )
                .await
            }
            _ => None,
        };
        // A broken stream leaves the turn claimed for explicit recovery.
        let finished = terminal
            && persisted
                .as_ref()
                .and_then(|v| v["sequence"].as_u64())
                .is_some();
        if finished {
            if let Some(session) = self.sessions.lock().await.get_mut(&session_id) {
                session.version = persisted.unwrap()["sequence"].as_u64().unwrap();
                session.messages.extend(output.unwrap_or_default());
                session.active = None;
            }
        } else {
            self.sessions.lock().await.remove(&session_id);
        }
        if let Some(rpc_id) = rpc_id {
            if finished && reason.is_some() {
                self.send(json!({"jsonrpc":"2.0","id":rpc_id,"result":{"stopReason":reason}}))
                    .await;
            } else {
                self.error(rpc_id, -32000).await;
            }
        }
    }
    async fn error(&self, id: Value, code: i32) {
        self.send(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":"Request failed"}}),
        )
        .await;
    }
}

fn history_updates(message: &Value) -> Vec<Value> {
    let mut updates = Vec::new();
    let role = message["role"].as_str().unwrap_or_default();
    if let Some(text) = message["content"].as_str().filter(|text| !text.is_empty()) {
        let kind = match role {
            "user" => Some("user_message_chunk"),
            "assistant" => Some("agent_message_chunk"),
            "tool" => {
                if let Some(id) = message["tool_call_id"].as_str() {
                    updates.push(json!({"sessionUpdate":"tool_call_update","toolCallId":id,
                        "status":if message["is_error"] == true {"failed"} else {"completed"},
                        "rawOutput":text}));
                }
                None
            }
            _ => None,
        };
        if let Some(kind) = kind {
            updates.push(json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}));
        }
    }
    if let Some(calls) = message["tool_calls"].as_array() {
        for call in calls {
            if let (Some(id), Some(name)) = (call["id"].as_str(), call["name"].as_str()) {
                updates.push(
                    json!({"sessionUpdate":"tool_call","toolCallId":id,"title":name,
                    "status":"pending","rawInput":call["arguments"]["value"]}),
                );
            }
        }
    }
    updates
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
    let mut input = BufReader::new(tokio::io::stdin());
    loop {
        let mut line = Vec::new();
        let count = (&mut input)
            .take(2 * 1024 * 1024 + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 || count > 2 * 1024 * 1024 {
            break;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if msg["jsonrpc"] != "2.0" {
            continue;
        }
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
                if params["mcpServers"]
                    .as_array()
                    .is_some_and(|servers| !servers.is_empty())
                {
                    bridge.error(id, -32602).await;
                    continue;
                }
                let session = bridge.id();
                if bridge
                    .post_record(
                        "/v1/sessions",
                        json!({"session_id":session,"title":"ACP session"}),
                    )
                    .await
                    .is_none()
                {
                    bridge.error(id, -32000).await;
                    continue;
                }
                bridge.sessions.lock().await.insert(
                    session.clone(),
                    Session {
                        messages: vec![],
                        version: 1,
                        active: None,
                        cancelled: false,
                    },
                );
                bridge
                    .send(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":session}}))
                    .await;
            }
            Some("session/load") => {
                if params["mcpServers"]
                    .as_array()
                    .is_some_and(|servers| !servers.is_empty())
                {
                    bridge.error(id, -32602).await;
                    continue;
                }
                let session = params["sessionId"].as_str().unwrap_or_default();
                if session.is_empty()
                    || session.len() > 128
                    || !session
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                {
                    bridge.error(id, -32602).await;
                    continue;
                }
                let mut cursor = 0u64;
                let mut messages = Vec::new();
                let mut active: Option<String> = None;
                let mut valid = true;
                loop {
                    let response = bridge
                        .http
                        .get(format!(
                            "{}/v1/sessions/{session}/entries?after={cursor}",
                            bridge.base
                        ))
                        .bearer_auth(&bridge.token)
                        .send()
                        .await;
                    let rows: Vec<Value> = match response {
                        Ok(r) => match r.error_for_status() {
                            Ok(r) => match r.json().await {
                                Ok(rows) => rows,
                                Err(_) => {
                                    valid = false;
                                    break;
                                }
                            },
                            Err(_) => {
                                valid = false;
                                break;
                            }
                        },
                        Err(_) => {
                            valid = false;
                            break;
                        }
                    };
                    if rows.is_empty() {
                        break;
                    }
                    for row in rows {
                        let Some(sequence) = row["sequence"].as_u64() else {
                            valid = false;
                            break;
                        };
                        if sequence <= cursor {
                            valid = false;
                            break;
                        }
                        cursor = sequence;
                        let entry = &row["entry"];
                        match entry["type"].as_str() {
                            Some("messages") | Some("turn_finished") => {
                                let Some(batch) = entry["messages"].as_array() else {
                                    valid = false;
                                    break;
                                };
                                messages.extend(batch.iter().cloned());
                                if entry["type"] == "turn_finished" {
                                    active = None;
                                }
                            }
                            Some("turn_started") => {
                                let Some(run) = entry["run_id"].as_str() else {
                                    valid = false;
                                    break;
                                };
                                active = Some(run.into());
                                messages.push(entry["message"].clone());
                            }
                            Some("run_started") => {
                                active = entry["run_id"].as_str().map(str::to_owned)
                            }
                            Some("run_finished") => active = None,
                            _ => {}
                        }
                    }
                    if !valid {
                        break;
                    }
                }
                if !valid || cursor == 0 {
                    bridge.error(id, -32000).await;
                    continue;
                }
                {
                    let mut sessions = bridge.sessions.lock().await;
                    if sessions.get(session).is_some_and(|s| s.active.is_some()) {
                        drop(sessions);
                        bridge.error(id, -32000).await;
                        continue;
                    }
                    sessions.insert(
                        session.into(),
                        Session {
                            messages: messages.clone(),
                            version: cursor,
                            active: active.clone(),
                            cancelled: false,
                        },
                    );
                }
                for message in messages.clone() {
                    for update in history_updates(&message) {
                        bridge
                            .send(json!({"jsonrpc":"2.0","method":"session/update",
                            "params":{"sessionId":session,"update":update}}))
                            .await;
                    }
                }
                bridge
                    .send(json!({"jsonrpc":"2.0","id":id,"result":{}}))
                    .await;
                if let Some(run) = active {
                    let bridge = bridge.clone();
                    let session = session.to_owned();
                    tokio::spawn(async move {
                        if bridge.admit(&session, &run, &messages).await {
                            bridge.follow(None, session, run).await;
                        } else {
                            bridge.sessions.lock().await.remove(&session);
                        }
                    });
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replays_tool_rounds_and_messages_without_losing_correlation() {
        let call = json!({"role":"assistant","content":"","tool_calls":[
            {"id":"c1","name":"lookup","arguments":{"state":"object","value":{"q":"x"}}}]});
        let updates = history_updates(&call);
        assert_eq!(updates[0]["toolCallId"], "c1");
        assert_eq!(updates[0]["rawInput"]["q"], "x");
        let result = history_updates(&json!({"role":"tool","content":"found","tool_call_id":"c1"}));
        assert_eq!(result[0]["toolCallId"], "c1");
        assert_eq!(result[0]["status"], "completed");
        assert_eq!(
            history_updates(&json!({"role":"user","content":"hello"}))[0]["sessionUpdate"],
            "user_message_chunk"
        );
    }
}
