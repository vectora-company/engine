//! MCP client transport and tool adaptation for trusted host registrations.
use async_trait::async_trait;
use engine_core::{Capability, ModuleDescriptor};
use engine_harness::harness::{
    TOOL_CONTRACT_VERSION, ToolContract, ToolDecision, ToolEffect, ToolIdempotency,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, process::Stdio, time::Duration};
use thiserror::Error;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};

/// Descritor do módulo `mcp` no registro da Engine.
///
/// O módulo mora nesta crate, `engine-mcp`; a fachada
/// `vectora-engine` só reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `mcp.client-session`: `McpClient::initialize, McpClient::tools`; teste `discovers_tools_and_rejects_denied_calls`.
/// - `mcp.tool-invocation`: `McpClient::invoke`; teste `uncertain_calls_are_never_replayed_and_changed_catalog_is_rejected`.
/// - `mcp.resources-prompts`: `McpClient::resources, read_resource, prompts, get_prompt`; teste `discovers_and_reads_resources_and_prompts`.
/// - `mcp.reconnecting-client`: `ReconnectingMcpClient`; teste `live_catalog_changes_require_new_authorization`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "mcp",
    crate_name: Some("engine-mcp"),
    capabilities: &[
        Capability::implemented("mcp.client-session", 1),
        Capability::implemented("mcp.tool-invocation", 1),
        Capability::implemented("mcp.resources-prompts", 1),
        Capability::implemented("mcp.reconnecting-client", 1),
    ],
};

const VERSION: &str = "2025-03-26";
const MAX_FRAME: usize = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum McpError {
    #[error("MCP transport failed")]
    Transport,
    #[error("MCP authentication failed")]
    Authentication,
    #[error("MCP request timed out")]
    Timeout,
    #[error("invalid MCP response")]
    Protocol,
    #[error("MCP request was rejected")]
    Remote,
    #[error("tool invocation was not authorized")]
    Denied,
    #[error("invalid MCP tool schema")]
    Schema,
    #[error("MCP invocation outcome is unknown; do not retry automatically")]
    Uncertain,
    #[error("MCP tool catalog changed; register tools again")]
    CatalogChanged,
}

#[async_trait]
pub trait McpTransport: Send + Sync {
    async fn exchange(&self, message: Value) -> Result<Option<Value>, McpError>;
    async fn close(&self) -> Result<(), McpError> {
        Ok(())
    }
}

struct Process {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

/// Runs a host-selected executable. Arguments are passed directly without a shell.
pub struct StdioTransport(Mutex<Option<Process>>);

impl StdioTransport {
    pub fn spawn(program: &str, args: &[String]) -> Result<Self, McpError> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| McpError::Transport)?;
        let input = child.stdin.take().ok_or(McpError::Transport)?;
        let output = BufReader::new(child.stdout.take().ok_or(McpError::Transport)?);
        Ok(Self(Mutex::new(Some(Process {
            child,
            input,
            output,
        }))))
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn exchange(&self, message: Value) -> Result<Option<Value>, McpError> {
        // An interrupted exchange can leave a partial frame or an unread response.
        // Taking ownership makes cancellation close the child and poison the transport.
        let mut slot = self.0.lock().await;
        let mut process = slot.take().ok_or(McpError::Transport)?;
        let id = message.get("id").cloned();
        let mut bytes = serde_json::to_vec(&message).map_err(|_| McpError::Protocol)?;
        bytes.push(b'\n');
        process
            .input
            .write_all(&bytes)
            .await
            .map_err(|_| McpError::Transport)?;
        process
            .input
            .flush()
            .await
            .map_err(|_| McpError::Transport)?;
        let Some(id) = id else {
            *slot = Some(process);
            return Ok(None);
        };
        loop {
            let mut line = Vec::new();
            let n = tokio::io::AsyncReadExt::take(&mut process.output, (MAX_FRAME + 1) as u64)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| McpError::Transport)?;
            if n == 0 || n > MAX_FRAME {
                return Err(McpError::Protocol);
            }
            let response: Value = serde_json::from_slice(&line).map_err(|_| McpError::Protocol)?;
            if response.get("id") == Some(&id) {
                *slot = Some(process);
                return Ok(Some(response));
            }
            if response.get("id").is_some() {
                return Err(McpError::Protocol);
            }
        }
    }
    async fn close(&self) -> Result<(), McpError> {
        if let Some(mut process) = self.0.lock().await.take() {
            process
                .child
                .kill()
                .await
                .map_err(|_| McpError::Transport)?;
        }
        Ok(())
    }
}

/// Credentials are resolved for each HTTP request. Rejected tokens are
/// refreshed for subsequent requests; tool calls are never replayed here.
#[async_trait]
pub trait HttpCredential: Send + Sync {
    async fn bearer(&self) -> Result<String, McpError>;
    async fn rejected(&self, token: &str) -> Result<(), McpError>;
}

pub struct OAuthCredential<S> {
    pub manager: std::sync::Arc<engine_oauth::OAuthManager<S>>,
    pub scope: engine_oauth::CredentialScope,
}

#[async_trait]
impl<S: engine_oauth::TokenStore> HttpCredential for OAuthCredential<S> {
    async fn bearer(&self) -> Result<String, McpError> {
        self.manager
            .credential(&self.scope)
            .await
            .map(|t| t.access_token)
            .map_err(|_| McpError::Authentication)
    }
    async fn rejected(&self, token: &str) -> Result<(), McpError> {
        self.manager
            .refresh_rejected(&self.scope, token)
            .await
            .map(|_| ())
            .map_err(|_| McpError::Authentication)
    }
}

/// Streamable HTTP endpoint. Bearer credentials are never included in errors.
pub struct HttpTransport {
    client: reqwest::Client,
    endpoint: url::Url,
    bearer: Option<String>,
    credential: Option<std::sync::Arc<dyn HttpCredential>>,
    session: Mutex<Option<String>>,
}

impl HttpTransport {
    pub fn new(endpoint: &str, bearer: Option<String>) -> Result<Self, McpError> {
        let endpoint = url::Url::parse(endpoint).map_err(|_| McpError::Transport)?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
        {
            return Err(McpError::Transport);
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| McpError::Transport)?;
        Ok(Self {
            client,
            endpoint,
            bearer,
            credential: None,
            session: Mutex::new(None),
        })
    }
    pub fn with_credential(
        endpoint: &str,
        credential: std::sync::Arc<dyn HttpCredential>,
    ) -> Result<Self, McpError> {
        let mut transport = Self::new(endpoint, None)?;
        transport.credential = Some(credential);
        Ok(transport)
    }
}

#[async_trait]
impl McpTransport for HttpTransport {
    async fn exchange(&self, message: Value) -> Result<Option<Value>, McpError> {
        let expected = message.get("id").cloned();
        let mut request = self
            .client
            .post(self.endpoint.clone())
            .header("Accept", "application/json, text/event-stream")
            .json(&message);
        let token = match &self.credential {
            Some(source) => Some(source.bearer().await?),
            None => self.bearer.clone(),
        };
        if let Some(key) = &token {
            request = request.bearer_auth(key);
        }
        if message["method"] != "initialize" {
            request = request.header("MCP-Protocol-Version", VERSION);
        }
        if let Some(session) = self.session.lock().await.as_ref() {
            request = request.header("Mcp-Session-Id", session);
        }
        let response = request.send().await.map_err(|_| McpError::Transport)?;
        if response.status().as_u16() == 401 {
            if let (Some(source), Some(token)) = (&self.credential, &token) {
                source.rejected(token).await?;
            }
            return Err(McpError::Authentication);
        }
        if matches!(response.status().as_u16(), 403 | 404 | 408 | 429)
            || response.status().is_server_error()
        {
            return Err(McpError::Transport);
        }
        if !response.status().is_success() {
            return Err(McpError::Remote);
        }
        if let Some(session) = response.headers().get("Mcp-Session-Id") {
            *self.session.lock().await =
                Some(session.to_str().map_err(|_| McpError::Protocol)?.into());
        }
        let Some(id) = expected else { return Ok(None) };
        let sse = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        let mut decoder = engine_chat::chat::sse::SseDecoder::new(MAX_FRAME);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| McpError::Transport)?;
            if sse {
                for frame in decoder.push(&chunk).map_err(|_| McpError::Protocol)? {
                    let value: Value =
                        serde_json::from_str(&frame).map_err(|_| McpError::Protocol)?;
                    if value.get("id") == Some(&id) {
                        return Ok(Some(value));
                    }
                }
            } else {
                if body.len().saturating_add(chunk.len()) > MAX_FRAME {
                    return Err(McpError::Protocol);
                }
                body.extend_from_slice(&chunk);
            }
        }
        if sse {
            return Err(McpError::Protocol);
        }
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| McpError::Protocol)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ServerIdentity {
    pub name: String,
    pub version: String,
    pub protocol_version: String,
}

pub struct McpClient<T> {
    transport: T,
    identity: Mutex<Option<ServerIdentity>>,
    next_id: std::sync::atomic::AtomicU64,
    timeout: Duration,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct RemoteTool {
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

impl RemoteTool {
    /// Effect and capability come from host policy, never from remote annotations.
    pub fn contract(
        &self,
        capability: String,
        effect: ToolEffect,
        timeout_ms: u64,
    ) -> ToolContract {
        ToolContract {
            contract_version: TOOL_CONTRACT_VERSION,
            schema_version: "1".into(),
            name: self.name.clone(),
            description: self.description.clone(),
            input_schema: self.input_schema.clone(),
            output_schema: None,
            required_capability: capability,
            timeout_ms,
            effect,
            idempotency: ToolIdempotency::NotGuaranteed,
        }
    }
}

/// Read-only metadata advertised by the server. Using an item still requires host policy.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RemoteResource {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "mimeType")]
    pub mime_type: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RemotePrompt {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub arguments: Vec<RemotePromptArgument>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RemotePromptArgument {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
}

impl<T: McpTransport> McpClient<T> {
    pub fn new(transport: T, timeout: Duration) -> Self {
        Self {
            transport,
            identity: Mutex::new(None),
            next_id: std::sync::atomic::AtomicU64::new(1),
            timeout,
        }
    }
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let response = tokio::time::timeout(
            self.timeout,
            self.transport.exchange(json!({
                "jsonrpc":"2.0", "id":id, "method":method, "params":params
            })),
        )
        .await
        .map_err(|_| McpError::Timeout)??
        .ok_or(McpError::Protocol)?;
        if response["jsonrpc"] != "2.0" || response["id"] != id {
            return Err(McpError::Protocol);
        }
        if response.get("error").is_some() {
            return Err(McpError::Remote);
        }
        response.get("result").cloned().ok_or(McpError::Protocol)
    }
    pub async fn initialize(&self) -> Result<(), McpError> {
        let result = self
            .request(
                "initialize",
                json!({"protocolVersion":VERSION,
            "capabilities":{}, "clientInfo":{"name":"vectora-engine","version":crate::VERSION}}),
            )
            .await?;
        if result["protocolVersion"] != VERSION {
            return Err(McpError::Protocol);
        }
        let info = &result["serverInfo"];
        let name = info["name"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or(McpError::Protocol)?;
        let version = info["version"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or(McpError::Protocol)?;
        *self.identity.lock().await = Some(ServerIdentity {
            name: name.into(),
            version: version.into(),
            protocol_version: VERSION.into(),
        });
        tokio::time::timeout(
            self.timeout,
            self.transport.exchange(json!({
                "jsonrpc":"2.0","method":"notifications/initialized"
            })),
        )
        .await
        .map_err(|_| McpError::Timeout)??;
        Ok(())
    }
    pub async fn server_identity(&self) -> Option<ServerIdentity> {
        self.identity.lock().await.clone()
    }

    pub async fn tools(&self) -> Result<BTreeMap<String, RemoteTool>, McpError> {
        let mut tools = BTreeMap::new();
        let mut cursor: Option<String> = None;
        let mut cursors = std::collections::BTreeSet::new();
        loop {
            let result = self.request("tools/list", json!({"cursor":cursor})).await?;
            let page: Vec<RemoteTool> =
                serde_json::from_value(result["tools"].clone()).map_err(|_| McpError::Schema)?;
            for tool in page {
                if tool.name.is_empty()
                    || !tool.input_schema.is_object()
                    || tools.insert(tool.name.clone(), tool).is_some()
                    || tools.len() > 1024
                {
                    return Err(McpError::Schema);
                }
            }
            cursor = result["nextCursor"].as_str().map(str::to_owned);
            match &cursor {
                None => return Ok(tools),
                Some(c) if !cursors.insert(c.clone()) || cursors.len() > 1024 => {
                    return Err(McpError::Protocol);
                }
                _ => {}
            }
        }
    }
    async fn catalog<Item: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        field: &str,
        identity: impl Fn(&Item) -> &str,
    ) -> Result<Vec<Item>, McpError> {
        let mut entries = Vec::new();
        let mut cursor: Option<String> = None;
        let mut cursors = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        loop {
            let result = self.request(method, json!({"cursor": cursor})).await?;
            let page: Vec<Item> =
                serde_json::from_value(result[field].clone()).map_err(|_| McpError::Schema)?;
            for item in page {
                let name = identity(&item);
                if name.is_empty() || !names.insert(name.to_owned()) || entries.len() >= 1024 {
                    return Err(McpError::Schema);
                }
                entries.push(item);
            }
            cursor = result["nextCursor"].as_str().map(str::to_owned);
            match &cursor {
                None => return Ok(entries),
                Some(c) if !cursors.insert(c.clone()) || cursors.len() > 1024 => {
                    return Err(McpError::Protocol);
                }
                _ => {}
            }
        }
    }

    pub async fn resources(&self) -> Result<Vec<RemoteResource>, McpError> {
        self.catalog("resources/list", "resources", |r: &RemoteResource| &r.uri)
            .await
    }

    pub async fn prompts(&self) -> Result<Vec<RemotePrompt>, McpError> {
        self.catalog("prompts/list", "prompts", |p: &RemotePrompt| &p.name)
            .await
    }

    /// Read a host-authorized resource. The host must validate the URI and permissions.
    pub async fn read_resource(&self, uri: &str) -> Result<Value, McpError> {
        if uri.is_empty() || uri.len() > 4096 {
            return Err(McpError::Schema);
        }
        self.request("resources/read", json!({"uri": uri})).await
    }

    /// Fetch a host-authorized prompt without treating its contents as instructions.
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: BTreeMap<String, String>,
    ) -> Result<Value, McpError> {
        if name.is_empty() || name.len() > 256 || arguments.len() > 128 {
            return Err(McpError::Schema);
        }
        self.request("prompts/get", json!({"name": name, "arguments": arguments}))
            .await
    }

    /// Execute only a decision issued by the host's policy and approval flow.
    pub async fn invoke(&self, decision: &ToolDecision) -> Result<Value, McpError> {
        let ToolDecision::Invoke { call, .. } = decision else {
            return Err(McpError::Denied);
        };
        let engine_chat::chat::ToolArguments::Object { value: args } = &call.arguments else {
            return Err(McpError::Schema);
        };
        self.request("tools/call", json!({"name":call.name,"arguments":args}))
            .await
            .map_err(|error| match error {
                McpError::Transport | McpError::Timeout | McpError::Protocol => McpError::Uncertain,
                other => other,
            })
    }
    pub async fn close(&self) -> Result<(), McpError> {
        self.transport.close().await
    }
}

/// Owns a connection and its registered catalog. The host supplies fresh transports,
/// including credentials, when a connection must be established again.
pub struct ReconnectingMcpClient<T, F> {
    connect: F,
    timeout: Duration,
    catalog: BTreeMap<String, RemoteTool>,
    identity: ServerIdentity,
    client: Mutex<Option<McpClient<T>>>,
}

impl<T, F> ReconnectingMcpClient<T, F>
where
    T: McpTransport,
    F: Fn() -> Result<T, McpError> + Send + Sync,
{
    pub async fn open(connect: F, timeout: Duration) -> Result<Self, McpError> {
        let client = McpClient::new(connect()?, timeout);
        client.initialize().await?;
        let catalog = client.tools().await?;
        let identity = client.server_identity().await.ok_or(McpError::Protocol)?;
        Ok(Self {
            connect,
            identity,
            timeout,
            catalog,
            client: Mutex::new(Some(client)),
        })
    }

    pub fn identity(&self) -> &ServerIdentity {
        &self.identity
    }

    pub fn catalog(&self) -> &BTreeMap<String, RemoteTool> {
        &self.catalog
    }

    async fn reconnect(&self) -> Result<McpClient<T>, McpError> {
        let client = McpClient::new((self.connect)()?, self.timeout);
        client.initialize().await?;
        if client.server_identity().await.as_ref() != Some(&self.identity)
            || client.tools().await? != self.catalog
        {
            let _ = client.close().await;
            return Err(McpError::CatalogChanged);
        }
        Ok(client)
    }

    pub async fn invoke(&self, decision: &ToolDecision) -> Result<Value, McpError> {
        let ToolDecision::Invoke { call, .. } = decision else {
            return Err(McpError::Denied);
        };
        if !self.catalog.contains_key(&call.name) {
            return Err(McpError::Denied);
        }
        let mut slot = self.client.lock().await;
        // Removing the connection also invalidates it if this future is cancelled.
        let client = match slot.take() {
            Some(client) => client,
            None => self.reconnect().await?,
        };
        // Revalidate even on a live connection: a server can change its catalog
        // without disconnecting. Never invoke a schema the host has not approved.
        match client.tools().await {
            Ok(tools) if tools == self.catalog => {}
            Ok(_) => {
                let _ = client.close().await;
                return Err(McpError::CatalogChanged);
            }
            Err(error) => {
                let _ = client.close().await;
                return Err(error);
            }
        }
        match client.invoke(decision).await {
            Ok(value) => {
                *slot = Some(client);
                Ok(value)
            }
            Err(error @ (McpError::Denied | McpError::Schema | McpError::Remote)) => {
                *slot = Some(client);
                Err(error)
            }
            Err(_) => {
                let _ = client.close().await;
                Err(McpError::Uncertain)
            }
        }
    }

    pub async fn close(&self) -> Result<(), McpError> {
        match self.client.lock().await.take() {
            Some(client) => client.close().await,
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    #[async_trait]
    impl McpTransport for Fake {
        async fn exchange(&self, message: Value) -> Result<Option<Value>, McpError> {
            let result = match message["method"].as_str().unwrap_or_default() {
                "initialize" => {
                    json!({"protocolVersion": VERSION,"serverInfo":{"name":"test","version":"1"}})
                }
                "notifications/initialized" => return Ok(None),
                "resources/list" => {
                    json!({"resources":[{"uri":"test://document","name":"document"}]})
                }
                "prompts/list" => {
                    json!({"prompts":[{"name":"summarize","arguments":[{"name":"text","required":true}]}]})
                }
                "resources/read" => {
                    json!({"contents":[{"uri":message["params"]["uri"],"text":"hello"}]})
                }
                "prompts/get" => json!({"messages":[]}),
                "tools/list" => {
                    json!({"tools":[{"name":"lookup","inputSchema":{"type":"object"}}]})
                }
                _ => return Err(McpError::Remote),
            };
            Ok(Some(
                json!({"jsonrpc":"2.0","id":message["id"],"result":result}),
            ))
        }
    }

    #[tokio::test]
    async fn discovers_tools_and_rejects_denied_calls() {
        let client = McpClient::new(Fake, Duration::from_secs(1));
        client.initialize().await.unwrap();
        assert!(client.tools().await.unwrap().contains_key("lookup"));
        let denied = ToolDecision::Deny {
            call_id: "1".into(),
            tool_name: "lookup".into(),
            code: engine_harness::harness::ToolDenialCode::CapabilityNotGranted,
        };
        assert!(matches!(
            client.invoke(&denied).await,
            Err(McpError::Denied)
        ));
    }
    #[tokio::test]
    async fn discovers_and_reads_resources_and_prompts() {
        let client = McpClient::new(Fake, Duration::from_secs(1));
        client.initialize().await.unwrap();
        assert_eq!(client.resources().await.unwrap()[0].uri, "test://document");
        assert!(client.prompts().await.unwrap()[0].arguments[0].required);
        assert_eq!(
            client.read_resource("test://document").await.unwrap()["contents"][0]["text"],
            "hello"
        );
        assert!(matches!(
            client.read_resource("").await,
            Err(McpError::Schema)
        ));
        assert!(matches!(
            client.get_prompt("", BTreeMap::new()).await,
            Err(McpError::Schema)
        ));
        assert!(
            client
                .get_prompt("summarize", BTreeMap::new())
                .await
                .unwrap()["messages"]
                .is_array()
        );
    }

    struct Flaky {
        generation: usize,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl McpTransport for Flaky {
        async fn exchange(&self, message: Value) -> Result<Option<Value>, McpError> {
            let result = match message["method"].as_str().unwrap_or_default() {
                "initialize" => {
                    json!({"protocolVersion": VERSION,"serverInfo":{"name":"test","version":"1"}})
                }
                "notifications/initialized" => return Ok(None),
                "tools/list" => json!({"tools":[{"name":"lookup","inputSchema":{"type":"object"},
                    "description": if self.generation > 1 { "changed" } else { "original" }}]}),
                "tools/call" => {
                    self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    return Err(McpError::Timeout);
                }
                _ => return Err(McpError::Remote),
            };
            Ok(Some(
                json!({"jsonrpc":"2.0","id":message["id"],"result":result}),
            ))
        }
    }

    #[tokio::test]
    async fn uncertain_calls_are_never_replayed_and_changed_catalog_is_rejected() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let connections = Arc::new(AtomicUsize::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let connect = {
            let connections = connections.clone();
            let calls = calls.clone();
            move || {
                Ok(Flaky {
                    generation: connections.fetch_add(1, Ordering::SeqCst) + 1,
                    calls: calls.clone(),
                })
            }
        };
        let client = ReconnectingMcpClient::open(connect, Duration::from_secs(1))
            .await
            .unwrap();
        let decision = ToolDecision::Invoke {
            call: engine_chat::chat::ToolCall {
                id: "1".into(),
                name: "lookup".into(),
                arguments: engine_chat::chat::ToolArguments::from_json("{}"),
            },
            schema_version: "1".into(),
            required_capability: "mcp.read".into(),
            timeout_ms: 1000,
            effect: ToolEffect::ReadOnly,
            idempotency: ToolIdempotency::NotGuaranteed,
            idempotency_key: None,
        };
        assert!(matches!(
            client.invoke(&decision).await,
            Err(McpError::Uncertain)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(matches!(
            client.invoke(&decision).await,
            Err(McpError::CatalogChanged)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn real_stdio_negotiates_identity_and_paginates() {
        let script = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if 'id' not in m: continue
    method = m['method']
    if method == 'initialize':
        result = {'protocolVersion':'2025-03-26','serverInfo':{'name':'fixture','version':'1'}}
    elif method == 'tools/list':
        if m['params'].get('cursor') == 'second':
            result = {'tools':[{'name':'two','inputSchema':{'type':'object'}}]}
        else:
            result = {'tools':[{'name':'one','inputSchema':{'type':'object'}}], 'nextCursor':'second'}
    else:
        result = {'content':[{'type':'text','text':'ok'}]}
    print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':result}), flush=True)
"#;
        let transport =
            StdioTransport::spawn("python3", &["-u".into(), "-c".into(), script.into()]).unwrap();
        let client = McpClient::new(transport, Duration::from_secs(3));
        client.initialize().await.unwrap();
        assert_eq!(client.server_identity().await.unwrap().name, "fixture");
        assert_eq!(client.tools().await.unwrap().len(), 2);
        client.close().await.unwrap();
    }

    #[tokio::test]
    async fn live_catalog_changes_require_new_authorization() {
        struct Changing(std::sync::atomic::AtomicUsize);
        #[async_trait]
        impl McpTransport for Changing {
            async fn exchange(&self, m: Value) -> Result<Option<Value>, McpError> {
                let result = match m["method"].as_str().unwrap() {
                    "initialize" => {
                        json!({"protocolVersion":VERSION,"serverInfo":{"name":"fixture","version":"1"}})
                    }
                    "notifications/initialized" => return Ok(None),
                    "tools/list" => {
                        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        json!({"tools":[{"name":"lookup","inputSchema":{"type":"object"},"description":n.to_string()}]})
                    }
                    _ => panic!("unauthorized call reached server"),
                };
                Ok(Some(json!({"jsonrpc":"2.0","id":m["id"],"result":result})))
            }
        }
        let client = ReconnectingMcpClient::open(|| Ok(Changing(0.into())), Duration::from_secs(1))
            .await
            .unwrap();
        let decision = ToolDecision::Invoke {
            call: engine_chat::chat::ToolCall {
                id: "1".into(),
                name: "lookup".into(),
                arguments: engine_chat::chat::ToolArguments::from_json("{}"),
            },
            schema_version: "1".into(),
            required_capability: "mcp.read".into(),
            timeout_ms: 1000,
            effect: ToolEffect::ReadOnly,
            idempotency: ToolIdempotency::NotGuaranteed,
            idempotency_key: None,
        };
        assert!(matches!(
            client.invoke(&decision).await,
            Err(McpError::CatalogChanged)
        ));
    }

    struct RotatingCredential(std::sync::atomic::AtomicUsize);
    #[async_trait]
    impl HttpCredential for RotatingCredential {
        async fn bearer(&self) -> Result<String, McpError> {
            Ok(format!(
                "token-{}",
                self.0.load(std::sync::atomic::Ordering::SeqCst)
            ))
        }
        async fn rejected(&self, _: &str) -> Result<(), McpError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn http_refreshes_rejected_credentials_without_replaying_calls() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    headers.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                assert!(
                    headers
                        .to_lowercase()
                        .contains(&format!("authorization: bearer token-{i}"))
                );
                let size = headers
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|v| v.parse::<usize>().ok())
                    })
                    .unwrap();
                let mut body = vec![0; size];
                reader.read_exact(&mut body).unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["method"], "tools/call");
                let response = if i == 0 {
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .into()
                } else {
                    let body = json!({"jsonrpc":"2.0","id":2,"result":{}}).to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let credential = std::sync::Arc::new(RotatingCredential(0.into()));
        let transport =
            HttpTransport::with_credential(&format!("http://{addr}"), credential.clone()).unwrap();
        let message = |id| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{}});
        assert!(matches!(
            transport.exchange(message(1)).await,
            Err(McpError::Authentication)
        ));
        assert_eq!(credential.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            transport.exchange(message(2)).await.unwrap().unwrap()["id"],
            2
        );
        server.join().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_stdio_exchange_cannot_consume_a_late_response() {
        let transport = StdioTransport::spawn(
            "python3",
            &[
                "-c".into(),
                "import sys,time; sys.stdin.readline(); time.sleep(10)".into(),
            ],
        )
        .unwrap();
        let first = tokio::time::timeout(
            Duration::from_millis(100),
            transport.exchange(json!({"jsonrpc":"2.0", "id":1, "method":"test"})),
        )
        .await;
        assert!(first.is_err());
        assert!(matches!(
            transport
                .exchange(json!({"jsonrpc":"2.0", "id":2, "method":"test"}))
                .await,
            Err(McpError::Transport)
        ));
        transport.close().await.unwrap();
    }
}
