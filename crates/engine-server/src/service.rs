use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
use std::collections::VecDeque;

#[cfg(test)]
type MockProvider = Arc<Mutex<VecDeque<Result<ChatCompletion, vectora_engine::chat::ChatError>>>>;

use async_stream::stream;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path as AxumPath, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tower_http::limit::RequestBodyLimitLayer;
use vectora_engine::storage::{
    sqlite_delegation::{DelegationOperation, DelegationStoreError, SqliteDelegationStore},
    sqlite_loop::{ProviderAttemptPhase, ProviderAttemptRecord, SqliteModelToolLoopStore},
    sqlite_policy::SqliteToolPolicyStore,
    sqlite_run::{DurableRunLifecycleState, SqliteRunLifecycleStore},
};
use vectora_engine::{
    chat::{
        CHAT_CONTRACT_VERSION, ChatCompletion, ChatRequest, NativeChatSettings,
        OpenAiCompatibleSettings, PersistableChatRequest,
    },
    harness::{
        ApprovalGrant, ApprovalMode, ConversationEventKind, EvidenceDisposition,
        EvidenceDispositionPolicy, FailureDisposition, ModelToolLoopAction, ModelToolLoopSettings,
        PolicySnapshot, RUN_CONTRACT_VERSION, RunIdentity, RunStatus, TOOL_POLICY_CONTRACT_VERSION,
        ToolContract, ToolDispatchSettings, ToolResult, advance_tool_result, tool_chat_definitions,
        validate_tool_result_output,
    },
    storage::sqlite::{
        ConversationEventDraft, ConversationReadMode, EventDraft, LedgerError, SqliteLedger,
    },
};

#[path = "operations.rs"]
mod operations;
use operations::ServerMetrics;

#[path = "service_automations.rs"]
mod automation_api;
#[path = "service_decisions.rs"]
mod decision_api;
#[path = "service_delegation.rs"]
mod delegation_api;
#[path = "service_services.rs"]
mod services;
pub use services::ServicesConfig;
#[path = "service_workspace.rs"]
mod workspace_api;

const CONFIG_VERSION: u16 = 1;
const SERVICE_SCOPE: &str = "vectora-engine-server";
const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;
const DEFAULT_MAX_CONCURRENT_RUNS: usize = 64;
const DEFAULT_MAX_TOOL_CALLS: usize = 32;
const DEFAULT_PROVIDER_TIMEOUT_SECS: u64 = 300;
const MAX_PROVIDER_TIMEOUT_SECS: u64 = 1800;
const MAX_TOKEN_BYTES: usize = 4096;
const RUN_METADATA_PAGE_SIZE: u32 = 256;
static REQUEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static EVENT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadinessProbe {
    pub url: String,
    pub timeout_ms: u64,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub version: u16,
    #[serde(default = "default_scope")]
    pub scope_id: String,
    #[serde(default = "default_bind")]
    pub bind: SocketAddr,
    pub sqlite_path: PathBuf,
    #[serde(default)]
    pub service_token: Option<String>,
    #[serde(default)]
    pub services: Option<ServicesConfig>,
    /// Optional SystemOne providers and purpose-specific rules.
    #[serde(default)]
    pub decisions: Option<Value>,
    #[serde(default)]
    pub workspace_root: Option<PathBuf>,
    #[serde(default)]
    pub workspace_writes: bool,
    #[serde(default)]
    pub workspace_executables: BTreeSet<PathBuf>,
    /// Optional private file containing the current bearer token. Replaced atomically for rotation.
    #[serde(default)]
    pub service_token_file: Option<PathBuf>,
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Sources authenticated by the host and permitted to install skills.
    #[serde(default)]
    pub trusted_skill_sources: BTreeSet<String>,
    /// Optional Ed25519 publisher keys, encoded as base64url without padding.
    #[serde(default)]
    pub trusted_skill_signers: BTreeMap<String, String>,
    /// Explicit opt-in for models using byte-based token bounds.
    #[serde(default)]
    pub context_budgets: BTreeMap<String, vectora_engine::context_window::ContextBudget>,
    #[serde(default)]
    pub resource_policy: Option<vectora_engine::harness::ResourcePolicy>,
    /// Trusted host registry mapping tool names to their owners.
    #[serde(default)]
    pub tool_owners: BTreeMap<String, String>,
    /// Contracts installed and trusted by the server operator.
    #[serde(default)]
    pub trusted_tools: Vec<vectora_engine::harness::RegisteredTool>,
    #[serde(default = "default_approval_mode")]
    pub minimum_approval_mode: ApprovalMode,
    #[serde(default = "default_body_limit")]
    pub max_body_bytes: usize,
    #[serde(default = "default_concurrency")]
    pub max_concurrent_runs: usize,
    #[serde(default = "default_tool_calls")]
    pub max_tool_calls_per_turn: usize,
    #[serde(default = "default_provider_timeout")]
    pub provider_timeout_secs: u64,
    /// Use provider streaming internally to measure time to first output.
    #[serde(default)]
    pub observe_provider_stream: bool,
    /// Trusted operator-configured HTTP health endpoints.
    #[serde(default)]
    pub readiness_probes: BTreeMap<String, ReadinessProbe>,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("version", &self.version)
            .field("bind", &self.bind)
            .field("scope_id", &self.scope_id)
            .field("sqlite_path", &"[REDACTED]")
            .field(
                "service_token",
                &self.service_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("providers", &self.providers.keys().collect::<Vec<_>>())
            .field("max_body_bytes", &self.max_body_bytes)
            .field("max_concurrent_runs", &self.max_concurrent_runs)
            .field("max_tool_calls_per_turn", &self.max_tool_calls_per_turn)
            .field("provider_timeout_secs", &self.provider_timeout_secs)
            .finish()
    }
}

fn default_bind() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8787)
}
fn default_scope() -> String {
    SERVICE_SCOPE.into()
}
fn default_approval_mode() -> ApprovalMode {
    ApprovalMode::RequireAllEffects
}
fn approval_strength(mode: ApprovalMode) -> u8 {
    match mode {
        ApprovalMode::RequireAllEffects => 2,
        ApprovalMode::RequireDestructive => 1,
        ApprovalMode::CapabilityOnly => 0,
    }
}
const fn default_body_limit() -> usize {
    DEFAULT_MAX_BODY_BYTES
}
const fn default_concurrency() -> usize {
    DEFAULT_MAX_CONCURRENT_RUNS
}
const fn default_tool_calls() -> usize {
    DEFAULT_MAX_TOOL_CALLS
}
const fn default_provider_timeout() -> u64 {
    DEFAULT_PROVIDER_TIMEOUT_SECS
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub models: Vec<String>,
    pub client: ProviderClientConfig,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "protocol", content = "settings", rename_all = "snake_case")]
pub enum ProviderClientConfig {
    OpenAiCompatible(Value),
    Native(Value),
    Candle(Value),
}

impl ServerConfig {
    pub fn load(path: Option<&Path>) -> Result<Self, ServerError> {
        let mut config = if let Some(path) = path {
            let text =
                std::fs::read_to_string(path).map_err(|_| ServerError::InvalidConfiguration)?;
            toml::from_str(&text).map_err(|_| ServerError::InvalidConfiguration)?
        } else {
            toml::from_str::<Self>("version = 1\nsqlite_path = \"engine-server.sqlite3\"\n")
                .map_err(|_| ServerError::InvalidConfiguration)?
        };
        if let Some(decisions) = &mut config.decisions {
            resolve_environment_values(decisions)?;
        }
        for provider in config.providers.values_mut() {
            match &mut provider.client {
                ProviderClientConfig::OpenAiCompatible(settings)
                | ProviderClientConfig::Native(settings)
                | ProviderClientConfig::Candle(settings) => {
                    resolve_environment_values(settings)?;
                }
            }
        }
        if let Ok(allowlist) = std::env::var("VECTORA_ENGINE_SERVER_PROVIDER_ALLOWLIST") {
            let allowlist: BTreeMap<String, Vec<String>> =
                serde_json::from_str(&allowlist).map_err(|_| ServerError::InvalidConfiguration)?;
            if allowlist.is_empty()
                || allowlist
                    .keys()
                    .any(|provider| !config.providers.contains_key(provider))
                || allowlist.values().any(|models| {
                    models.is_empty() || models.iter().any(|model| model.trim().is_empty())
                })
            {
                return Err(ServerError::InvalidConfiguration);
            }
            config
                .providers
                .retain(|name, _| allowlist.contains_key(name));
            for (name, models) in allowlist {
                config
                    .providers
                    .get_mut(&name)
                    .ok_or(ServerError::InvalidConfiguration)?
                    .models = models;
            }
        }
        if let Ok(bind) = std::env::var("VECTORA_ENGINE_SERVER_BIND") {
            config.bind = bind
                .parse()
                .map_err(|_| ServerError::InvalidConfiguration)?;
        }
        if let Ok(scope) = std::env::var("VECTORA_ENGINE_SERVER_SCOPE_ID") {
            config.scope_id = scope;
        }
        if let Ok(path) = std::env::var("VECTORA_ENGINE_SERVER_SQLITE_PATH") {
            config.sqlite_path = path.into();
        }
        if let Ok(token) = std::env::var("VECTORA_ENGINE_SERVER_TOKEN") {
            config.service_token = Some(token);
        }
        if let Ok(value) = std::env::var("VECTORA_ENGINE_SERVER_MAX_BODY_BYTES") {
            config.max_body_bytes = value
                .parse()
                .map_err(|_| ServerError::InvalidConfiguration)?;
        }
        if let Ok(value) = std::env::var("VECTORA_ENGINE_SERVER_MAX_CONCURRENT_RUNS") {
            config.max_concurrent_runs = value
                .parse()
                .map_err(|_| ServerError::InvalidConfiguration)?;
        }
        if let Ok(value) = std::env::var("VECTORA_ENGINE_SERVER_MAX_TOOL_CALLS") {
            config.max_tool_calls_per_turn = value
                .parse()
                .map_err(|_| ServerError::InvalidConfiguration)?;
        }
        if let Ok(value) = std::env::var("VECTORA_ENGINE_SERVER_PROVIDER_TIMEOUT_SECS") {
            config.provider_timeout_secs = value
                .parse()
                .map_err(|_| ServerError::InvalidConfiguration)?;
        }
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), ServerError> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        if self.trusted_skill_signers.iter().any(|(source, key)| {
            !self.trusted_skill_sources.contains(source)
                || URL_SAFE_NO_PAD
                    .decode(key)
                    .map_or(true, |bytes| bytes.len() != 32)
        }) {
            return Err(ServerError::InvalidConfiguration);
        }
        let registry = vectora_engine::harness::ToolRegistry::new(self.trusted_tools.clone())
            .map_err(|_| ServerError::InvalidConfiguration)?;
        if !self.tool_owners.is_empty() && self.tool_owners != registry.owners() {
            return Err(ServerError::InvalidConfiguration);
        }
        if let Some(policy) = &self.resource_policy
            && *policy != registry.resource_policy(&self.scope_id, &policy.revision)
        {
            return Err(ServerError::InvalidConfiguration);
        }
        if self.readiness_probes.len() > 32
            || self.readiness_probes.iter().any(|(name, probe)| {
                name.trim().is_empty()
                    || name.len() > 128
                    || probe.url.len() > 2048
                    || !(50..=10_000).contains(&probe.timeout_ms)
                    || reqwest::Url::parse(&probe.url).map_or(true, |url| {
                        !matches!(url.scheme(), "http" | "https")
                            || url.host_str().is_none()
                            || !url.username().is_empty()
                            || url.password().is_some()
                            || url.query().is_some()
                            || url.fragment().is_some()
                    })
            })
        {
            return Err(ServerError::InvalidConfiguration);
        }
        if self.version != CONFIG_VERSION
            || self.scope_id.trim().is_empty()
            || self.sqlite_path.as_os_str().is_empty()
            || self.max_body_bytes == 0
            || self.max_body_bytes > 16 * 1024 * 1024
            || self.max_concurrent_runs == 0
            || self.max_concurrent_runs > 4096
            || self.max_tool_calls_per_turn == 0
            || self.max_tool_calls_per_turn > 1024
            || self.provider_timeout_secs == 0
            || self.provider_timeout_secs > MAX_PROVIDER_TIMEOUT_SECS
            || self.providers.is_empty()
            || self.providers.keys().any(|key| key.trim().is_empty())
        {
            return Err(ServerError::InvalidConfiguration);
        }
        if self
            .service_token
            .as_deref()
            .is_some_and(|token| !valid_token(Some(token)))
        {
            return Err(ServerError::InvalidConfiguration);
        }
        if self.service_token_file.is_none() && !valid_token(self.service_token.as_deref()) {
            return Err(ServerError::InvalidConfiguration);
        }
        if self
            .resource_policy
            .as_ref()
            .is_some_and(|policy| policy.scope_id != self.scope_id)
        {
            return Err(ServerError::InvalidConfiguration);
        }
        if let Some(path) = &self.service_token_file
            && read_service_token(path).is_none()
        {
            return Err(ServerError::InvalidConfiguration);
        }
        for provider in self.providers.values() {
            if provider.models.is_empty()
                || provider.models.iter().any(|model| model.trim().is_empty())
            {
                return Err(ServerError::InvalidConfiguration);
            }
            if let ProviderClientConfig::Candle(settings) = &provider.client {
                #[cfg(feature = "candle")]
                {
                    let settings: vectora_engine::chat::CandleSettings =
                        serde_json::from_value(settings.clone())
                            .map_err(|_| ServerError::InvalidConfiguration)?;
                    if !provider
                        .models
                        .iter()
                        .all(|model| model == &settings.model_id)
                    {
                        return Err(ServerError::InvalidConfiguration);
                    }
                }
                #[cfg(not(feature = "candle"))]
                {
                    let _ = settings;
                    return Err(ServerError::InvalidConfiguration);
                }
            } else {
                ProviderClient::new(provider.client.clone())
                    .map_err(|_| ServerError::InvalidConfiguration)?;
            }
        }
        Ok(())
    }
}

fn resolve_environment_values(value: &mut Value) -> Result<(), ServerError> {
    match value {
        Value::String(raw) if raw.starts_with("${") && raw.ends_with('}') => {
            let name = &raw[2..raw.len() - 1];
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err(ServerError::InvalidConfiguration);
            }
            *raw = std::env::var(name).map_err(|_| ServerError::InvalidConfiguration)?;
        }
        Value::Array(values) => {
            for value in values {
                resolve_environment_values(value)?;
            }
        }
        Value::Object(values) => {
            for value in values.values_mut() {
                resolve_environment_values(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn valid_token(token: Option<&str>) -> bool {
    token.is_some_and(|token| {
        !token.trim().is_empty()
            && token.len() <= MAX_TOKEN_BYTES
            && !token.chars().any(char::is_control)
    })
}

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("server configuration is invalid")]
    InvalidConfiguration,
    #[error("SQLite store is unavailable")]
    StoreUnavailable,
    #[error("service router could not be initialized")]
    Initialization,
}

#[derive(Clone)]
struct AppState {
    config: Arc<ServerConfig>,
    decisions: Arc<vectora_engine::decisions::DecisionCoordinator>,
    scope: String,
    gate: Arc<Semaphore>,
    database: Arc<Mutex<SqliteLedger>>,
    runs: Arc<Mutex<SqliteRunLifecycleStore>>,
    loops: Arc<Mutex<SqliteModelToolLoopStore>>,
    delegations: Arc<Mutex<SqliteDelegationStore>>,
    policies: Arc<Mutex<SqliteToolPolicyStore>>,
    run_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    run_tasks: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
    run_permits: Arc<Mutex<HashMap<String, OwnedSemaphorePermit>>>,
    metrics: Arc<ServerMetrics>,
    probe_cache: Arc<Mutex<Option<(std::time::Instant, Value, bool)>>>,
    #[cfg(feature = "candle")]
    candle: Arc<HashMap<String, vectora_engine::chat::CandleClient>>,
    #[cfg(test)]
    mock_provider: Option<MockProvider>,
}

fn read_service_token(path: &Path) -> Option<String> {
    use std::io::Read;
    #[cfg(target_os = "linux")]
    let file = {
        use rustix::fs::{Mode, OFlags, ResolveFlags};
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = path.file_name()?;
        let dir = rustix::fs::open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        // Projected secrets use relative symlinks. Resolve them atomically
        // beneath the configured directory, including during rotation.
        let fd = rustix::fs::openat2(
            &dir,
            name,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS,
        )
        .ok()?;
        std::fs::File::from(fd)
    };
    #[cfg(all(unix, not(target_os = "linux")))]
    let file = {
        use rustix::fs::{Mode, OFlags};
        let fd = rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        std::fs::File::from(fd)
    };
    #[cfg(not(unix))]
    let file = {
        if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
            return None;
        }
        std::fs::File::open(path).ok()?
    };
    let metadata = file.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    if !metadata.is_file() || metadata.len() > (MAX_TOKEN_BYTES + 2) as u64 {
        return None;
    }
    let mut data = String::new();
    file.take((MAX_TOKEN_BYTES + 3) as u64)
        .read_to_string(&mut data)
        .ok()?;
    if data.len() > MAX_TOKEN_BYTES + 2 {
        return None;
    }
    let token = data.trim_end_matches(['\r', '\n']).to_owned();
    valid_token(Some(&token)).then_some(token)
}

async fn skill_operation<T, F>(state: AppState, operation: F) -> Result<Json<T>, ApiError>
where
    T: Serialize + Send + 'static,
    F: FnOnce(
            &mut vectora_engine::skill_store::SqliteSkillStore,
            &str,
        ) -> Result<T, vectora_engine::skill_store::SkillStoreError>
        + Send
        + 'static,
{
    use vectora_engine::skill_store::{SkillStoreError, SqliteSkillStore};
    let result = tokio::task::spawn_blocking(move || {
        let mut store = SqliteSkillStore::open(
            &state.config.sqlite_path,
            state.config.trusted_skill_sources.clone(),
        )?
        .with_trusted_signers(state.config.trusted_skill_signers.clone());
        operation(&mut store, &state.scope)
    })
    .await
    .map_err(|_| ApiError::unavailable())?;
    result.map(Json).map_err(|error| match error {
        SkillStoreError::Conflict => ApiError::conflict(),
        SkillStoreError::Database(rusqlite_error) => {
            let _ = rusqlite_error;
            ApiError::unavailable()
        }
        _ => ApiError::bad_request(),
    })
}

async fn list_skills(
    State(state): State<AppState>,
) -> Result<Json<Vec<vectora_engine::skill_store::InstalledSkill>>, ApiError> {
    skill_operation(state, |store, scope| store.list(scope)).await
}

async fn install_skills(
    State(state): State<AppState>,
    Json(entries): Json<Vec<vectora_engine::skill_store::InstalledSkill>>,
) -> Result<Json<Vec<vectora_engine::skill_store::InstalledSkill>>, ApiError> {
    skill_operation(state, move |store, scope| {
        store.install(scope, entries)?;
        store.list(scope)
    })
    .await
}

async fn remove_skill(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<Vec<vectora_engine::skill_store::InstalledSkill>>, ApiError> {
    skill_operation(state, move |store, scope| {
        store.remove(scope, &name)?;
        store.list(scope)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillSelection {
    selected: Vec<String>,
}

async fn snapshot_skills(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
    Json(selection): Json<SkillSelection>,
) -> Result<Json<vectora_engine::skill_store::SkillSnapshot>, ApiError> {
    let lock = run_lock(&state, &run_id).await;
    let _guard = lock.lock().await;
    if state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .is_some()
    {
        return Err(ApiError::conflict());
    }
    skill_operation(state, move |store, scope| {
        store.snapshot(scope, &run_id, &selection.selected)
    })
    .await
}

async fn replay_skills(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<vectora_engine::skill_store::SkillSnapshot>, ApiError> {
    skill_operation(state, move |store, scope| store.replay(scope, &run_id)).await
}

impl AppState {
    fn provider_client(
        &self,
        config: ProviderClientConfig,
    ) -> Result<ProviderClient, vectora_engine::chat::ChatError> {
        #[cfg(test)]
        if let Some(mock_provider) = &self.mock_provider {
            return Ok(ProviderClient::Mock(mock_provider.clone()));
        }
        #[cfg(feature = "candle")]
        if let ProviderClientConfig::Candle(settings) = &config {
            return self
                .candle
                .get(&settings.to_string())
                .cloned()
                .map(ProviderClient::Candle)
                .ok_or(vectora_engine::chat::ChatError::InvalidConfiguration(
                    "Candle model is not loaded",
                ));
        }
        ProviderClient::new(config)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRunRequest {
    pub identity: RunIdentity,
    pub request: ChatRequest,
    pub provider: String,
    pub model: String,
    pub tools: Vec<ToolContract>,
    #[serde(default)]
    pub policy: Option<RunPolicyInput>,
    #[serde(default)]
    pub context: Option<vectora_engine::harness::RunContext>,
    /// Opt in to selecting among the server allowlisted models.
    #[serde(default)]
    pub route_with_decision: bool,
    #[serde(skip)]
    routing_purpose: Option<vectora_engine::decisions::DecisionPurpose>,
    #[serde(skip)]
    delegation: Option<delegation_api::DelegationBinding>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunPolicyInput {
    pub digest: String,
    pub revision: String,
    #[serde(default)]
    pub disabled_tools: Vec<String>,
    #[serde(default)]
    pub denied_capabilities: Vec<String>,
    #[serde(default)]
    pub untrusted_content: bool,
    #[serde(default)]
    pub approval_mode: Option<ApprovalMode>,
}

#[derive(Serialize)]
pub struct RunAccepted {
    pub run_id: String,
    pub status: RunStatus,
    pub query_url: String,
}

#[derive(Serialize)]
pub struct RunSnapshot {
    pub run_id: String,
    pub thread_id: String,
    pub turn_id: String,
    pub status: RunStatus,
    pub sequence: u64,
    pub provider: Option<String>,
    pub model: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum RunOperationStatus {
    Accepted(AcceptedStatus),
    Lifecycle(RunStatus),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum AcceptedStatus {
    Accepted,
}

#[derive(Serialize)]
struct RunOperationResponse {
    run_id: String,
    status: RunOperationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_provider_stopped: Option<bool>,
}

impl RunOperationResponse {
    fn accepted(run_id: String) -> Self {
        Self {
            run_id,
            status: RunOperationStatus::Accepted(AcceptedStatus::Accepted),
            remote_provider_stopped: None,
        }
    }

    fn lifecycle(run_id: String, status: RunStatus) -> Self {
        Self {
            run_id,
            status: RunOperationStatus::Lifecycle(status),
            remote_provider_stopped: None,
        }
    }

    fn cancellation(run_id: String, status: RunStatus) -> Self {
        Self {
            run_id,
            status: RunOperationStatus::Lifecycle(status),
            remote_provider_stopped: Some(false),
        }
    }
}

#[derive(Serialize)]
struct ApiErrorBody {
    code: &'static str,
    message: &'static str,
    request_id: String,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
        }
    }
    fn bad_request() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_request",
            "request is invalid",
        )
    }
    fn conflict() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "conflict",
            "operation conflicts with current run state",
        )
    }
    fn unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "runtime_unavailable",
            "runtime dependency is unavailable",
        )
    }
    fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "resource was not found")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let id = request_id();
        (
            self.status,
            Json(ApiErrorBody {
                code: self.code,
                message: self.message,
                request_id: id,
            }),
        )
            .into_response()
    }
}

pub fn build_router(config: ServerConfig) -> Result<Router, ServerError> {
    build_router_inner(
        config,
        #[cfg(test)]
        None,
    )
}

#[cfg(test)]
fn build_router_with_completions(
    config: ServerConfig,
    completions: Vec<ChatCompletion>,
) -> Result<Router, ServerError> {
    build_router_inner(
        config,
        Some(Arc::new(Mutex::new(
            completions.into_iter().map(Ok).collect(),
        ))),
    )
}

fn build_router_inner(
    config: ServerConfig,
    #[cfg(test)] mock_provider: Option<MockProvider>,
) -> Result<Router, ServerError> {
    config.validate()?;
    let path = &config.sqlite_path;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|_| ServerError::StoreUnavailable)?;
    }
    let database =
        SqliteLedger::open_persistent(path).map_err(|_| ServerError::StoreUnavailable)?;
    let runs = SqliteRunLifecycleStore::open(path, &config.scope_id)
        .map_err(|_| ServerError::StoreUnavailable)?;
    let loops = SqliteModelToolLoopStore::open(path, &config.scope_id)
        .map_err(|_| ServerError::StoreUnavailable)?;
    let delegations = SqliteDelegationStore::open(path, config.scope_id.clone())
        .map_err(|_| ServerError::StoreUnavailable)?;
    let policies = SqliteToolPolicyStore::open(path, &config.scope_id)
        .map_err(|_| ServerError::StoreUnavailable)?;
    #[cfg(feature = "candle")]
    let candle = {
        let mut loaded = HashMap::new();
        for provider in config.providers.values() {
            if let ProviderClientConfig::Candle(value) = &provider.client {
                let key = value.to_string();
                if let std::collections::hash_map::Entry::Vacant(entry) = loaded.entry(key) {
                    let settings = serde_json::from_value(value.clone())
                        .map_err(|_| ServerError::InvalidConfiguration)?;
                    let client = vectora_engine::chat::CandleClient::load(settings)
                        .map_err(|_| ServerError::InvalidConfiguration)?;
                    entry.insert(client);
                }
            }
        }
        Arc::new(loaded)
    };
    let decision_config = config
        .decisions
        .clone()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| ServerError::InvalidConfiguration)?
        .unwrap_or_default();
    let decisions = Arc::new(
        vectora_engine::decisions::DecisionCoordinator::new(decision_config)
            .map_err(|_| ServerError::InvalidConfiguration)?,
    );
    let state = AppState {
        decisions,
        #[cfg(feature = "candle")]
        candle,
        gate: Arc::new(Semaphore::new(config.max_concurrent_runs)),
        scope: config.scope_id.clone(),
        config: Arc::new(config),
        database: Arc::new(Mutex::new(database)),
        runs: Arc::new(Mutex::new(runs)),
        loops: Arc::new(Mutex::new(loops)),
        delegations: Arc::new(Mutex::new(delegations)),
        policies: Arc::new(Mutex::new(policies)),
        run_locks: Arc::new(Mutex::new(HashMap::new())),
        run_tasks: Arc::new(Mutex::new(HashMap::new())),
        run_permits: Arc::new(Mutex::new(HashMap::new())),
        metrics: Arc::new(ServerMetrics::default()),
        probe_cache: Arc::new(Mutex::new(None)),
        #[cfg(test)]
        mock_provider,
    };
    let protected = Router::new()
        .route("/v1/operations/status", get(operational_status))
        .route("/v1/operations/dependencies", get(dependency_status))
        .route("/v1/runs/{run_id}/operations", get(run_operations))
        .route("/v1/sessions", get(list_sessions).post(create_session))
        .route(
            "/v1/sessions/{session_id}/entries",
            get(session_entries).post(append_session),
        )
        .route("/v1/skills", get(list_skills).post(install_skills))
        .route("/v1/skills/{name}", axum::routing::delete(remove_skill))
        .route(
            "/v1/skill-snapshots/{run_id}",
            get(replay_skills).post(snapshot_skills),
        )
        .route("/v1/runs", post(create_run))
        .route("/v1/runs/{run_id}", get(get_run))
        .route("/v1/runs/{run_id}/transcript", get(get_run_transcript))
        .route("/v1/runs/{run_id}/events", get(run_events))
        .route(
            "/v1/runs/{run_id}/tool-results/{tool_call_id}",
            post(submit_tool_result),
        )
        .route(
            "/v1/runs/{run_id}/reconcile/{tool_call_id}",
            post(reconcile_tool_result),
        )
        .route(
            "/v1/runs/{run_id}/approvals/{approval_id}",
            post(resolve_approval),
        )
        .route(
            "/v1/runs/{run_id}/delegation",
            get(get_delegation).post(create_delegation),
        )
        .route(
            "/v1/runs/{run_id}/delegation/operations",
            post(apply_delegation),
        )
        .route("/v1/runs/{run_id}/cancel", post(cancel_run))
        .merge(decision_api::routes())
        .merge(delegation_api::routes())
        .merge(automation_api::routes())
        .merge(services::routes())
        .merge(workspace_api::routes())
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate));
    Ok(Router::new()
        .route("/health/live", get(|| async { StatusCode::NO_CONTENT }))
        .route("/health/ready", get(readiness))
        .merge(protected)
        .route("/openapi.json", get(openapi))
        .layer(middleware::from_fn(normalize_http_errors))
        .layer(RequestBodyLimitLayer::new(state.config.max_body_bytes))
        .with_state(state))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSessionInput {
    session_id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppendSessionInput {
    expected_version: u64,
    idempotency_key: String,
    entry: vectora_engine::storage::sqlite::sessions::SessionEntry,
}

fn session_error(error: LedgerError) -> ApiError {
    match error {
        LedgerError::VersionConflict | LedgerError::IdempotencyConflict => ApiError::conflict(),
        LedgerError::InvalidInput => ApiError::bad_request(),
        _ => ApiError::unavailable(),
    }
}

async fn list_sessions(
    State(state): State<AppState>,
) -> Result<Json<Vec<vectora_engine::storage::sqlite::sessions::SessionInfo>>, ApiError> {
    state
        .database
        .lock()
        .await
        .list_sessions(&state.scope)
        .map(Json)
        .map_err(session_error)
}

async fn create_session(
    State(state): State<AppState>,
    Json(input): Json<CreateSessionInput>,
) -> Result<Json<vectora_engine::storage::sqlite::sessions::SessionRecord>, ApiError> {
    use vectora_engine::storage::sqlite::sessions::SessionInfo;
    state
        .database
        .lock()
        .await
        .create_session(SessionInfo {
            scope: state.scope.clone(),
            session_id: input.session_id,
            title: input.title,
        })
        .map(Json)
        .map_err(session_error)
}

async fn session_entries(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    axum::extract::Query(after): axum::extract::Query<BTreeMap<String, String>>,
) -> Result<Json<Vec<vectora_engine::storage::sqlite::sessions::SessionRecord>>, ApiError> {
    let cursor = after
        .get("after")
        .map(|v| v.parse::<u64>())
        .transpose()
        .map_err(|_| ApiError::bad_request())?
        .unwrap_or(0);
    state
        .database
        .lock()
        .await
        .session_history(&state.scope, &id, cursor, 1000)
        .map(Json)
        .map_err(session_error)
}

async fn append_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<AppendSessionInput>,
) -> Result<Json<vectora_engine::storage::sqlite::sessions::SessionRecord>, ApiError> {
    state
        .database
        .lock()
        .await
        .append_session(
            &state.scope,
            &id,
            input.expected_version,
            &input.idempotency_key,
            input.entry,
        )
        .map(Json)
        .map_err(session_error)
}

async fn normalize_http_errors(request: Request<Body>, next: Next) -> Response {
    let response = next.run(request).await;
    if response.status().is_client_error() || response.status().is_server_error() {
        let is_json = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("application/json"));
        if !is_json {
            let status = response.status();
            let (code, message) = match status {
                StatusCode::PAYLOAD_TOO_LARGE => ("payload_too_large", "request body is too large"),
                StatusCode::UNSUPPORTED_MEDIA_TYPE => {
                    ("unsupported_media_type", "content type is unsupported")
                }
                StatusCode::NOT_FOUND => ("not_found", "resource was not found"),
                StatusCode::METHOD_NOT_ALLOWED => ("method_not_allowed", "method is not supported"),
                _ if status.is_server_error() => {
                    ("runtime_unavailable", "runtime dependency is unavailable")
                }
                _ => ("invalid_request", "request is invalid"),
            };
            return (
                status,
                Json(ApiErrorBody {
                    code,
                    message,
                    request_id: request_id(),
                }),
            )
                .into_response();
        }
    }
    response
}

pub async fn recover_startup(config: &ServerConfig) -> Result<(), ServerError> {
    config.validate()?;
    if let Some(parent) = config
        .sqlite_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|_| ServerError::StoreUnavailable)?;
    }
    let ledger = SqliteLedger::open_persistent(&config.sqlite_path)
        .map_err(|_| ServerError::StoreUnavailable)?;
    drop(ledger);
    let mut runs = SqliteRunLifecycleStore::open(&config.sqlite_path, &config.scope_id)
        .map_err(|_| ServerError::StoreUnavailable)?;
    let mut loops = SqliteModelToolLoopStore::open(&config.sqlite_path, &config.scope_id)
        .map_err(|_| ServerError::StoreUnavailable)?;
    let mut after_run_id: Option<String> = None;
    loop {
        let reservations = SqliteLedger::open_persistent(&config.sqlite_path)
            .map_err(|_| ServerError::StoreUnavailable)?
            .run_reservations_after(&config.scope_id, after_run_id.as_deref(), 1000)
            .map_err(|_| ServerError::StoreUnavailable)?;
        if reservations.is_empty() {
            break;
        }
        for reservation in reservations {
            after_run_id = Some(reservation.run_id.clone());
            let Some(state) = runs
                .load_latest(&reservation.run_id)
                .map_err(|_| ServerError::StoreUnavailable)?
            else {
                continue;
            };
            let run_id = reservation.run_id;
            let identity = state.lifecycle.identity.clone();
            match state.lifecycle.status {
                RunStatus::Running | RunStatus::WaitingProvider => {
                    let loop_state = loops
                        .load_latest(&run_id, &identity.turn_id)
                        .map_err(|_| ServerError::StoreUnavailable)?;
                    if let Some(loop_state) = loop_state
                        && matches!(
                            loop_state.loop_state.phase,
                            vectora_engine::harness::ModelToolLoopPhase::AwaitingToolResults
                                | vectora_engine::harness::ModelToolLoopPhase::Cancelling
                        )
                    {
                        let _ =
                            loops.recover(&loop_state, &format!("startup-loop-recovery:{run_id}"));
                    }
                    let latest = runs
                        .load_latest(&run_id)
                        .map_err(|_| ServerError::StoreUnavailable)?
                        .ok_or(ServerError::StoreUnavailable)?;
                    let recovered = runs
                        .transition(
                            &latest,
                            RunStatus::RecoveryRequired,
                            &format!("startup-run-recovery:{run_id}"),
                        )
                        .map_err(|_| ServerError::StoreUnavailable)?;
                    runs.sync_conversation_events(&identity.thread_id, &run_id, now_ms())
                        .map_err(|_| ServerError::StoreUnavailable)?;
                    let _ = recovered;
                }
                RunStatus::ToolRunning => {
                    if let Some(loop_state) = loops
                        .load_latest(&run_id, &identity.turn_id)
                        .map_err(|_| ServerError::StoreUnavailable)?
                    {
                        let _ =
                            loops.recover(&loop_state, &format!("startup-tool-recovery:{run_id}"));
                    }
                    let latest = runs
                        .load_latest(&run_id)
                        .map_err(|_| ServerError::StoreUnavailable)?
                        .ok_or(ServerError::StoreUnavailable)?;
                    let _ = runs
                        .transition(
                            &latest,
                            RunStatus::RecoveryRequired,
                            &format!("startup-tool-run-recovery:{run_id}"),
                        )
                        .map_err(|_| ServerError::StoreUnavailable)?;
                    runs.sync_conversation_events(&identity.thread_id, &run_id, now_ms())
                        .map_err(|_| ServerError::StoreUnavailable)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

async fn authenticate(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let token = if let Some(path) = state.config.service_token_file.clone() {
        tokio::task::spawn_blocking(move || read_service_token(&path))
            .await
            .ok()
            .flatten()
    } else {
        state.config.service_token.clone()
    };
    let Some(token) = token else {
        state
            .metrics
            .authentication_failures
            .fetch_add(1, Ordering::Relaxed);
        return (StatusCode::UNAUTHORIZED, Json(json!({"code":"unauthorized","message":"authentication required","request_id":request_id()}))).into_response();
    };
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let valid = authorization
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|provided| constant_time_equal(provided.as_bytes(), token.as_bytes()));
    if !valid {
        state
            .metrics
            .authentication_failures
            .fetch_add(1, Ordering::Relaxed);
        return (StatusCode::UNAUTHORIZED, Json(json!({"code":"unauthorized","message":"authentication required","request_id":request_id()}))).into_response();
    }
    next.run(request).await
}

async fn operational_status(State(state): State<AppState>) -> Json<Value> {
    let mut metrics = state.metrics.snapshot();
    metrics["version"] = json!(env!("CARGO_PKG_VERSION"));
    metrics["scope"] = json!(state.scope);
    metrics["feature_flags"] = json!({"candle":cfg!(feature = "candle")});
    metrics["available_run_slots"] = json!(state.gate.available_permits());
    Json(metrics)
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        diff |= usize::from(
            left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0),
        );
    }
    diff == 0
}

/// Probe explicitly configured endpoints with a short cache.
async fn probe_dependencies(state: &AppState) -> (Value, bool) {
    use futures_util::future::join_all;
    {
        let cache = state.probe_cache.lock().await;
        if let Some((at, result, ready)) = cache.as_ref()
            && at.elapsed() < Duration::from_secs(5)
        {
            return (result.clone(), *ready);
        }
    }
    static CLIENT: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()
    });
    let results = join_all(state.config.readiness_probes.iter().map(|(name, probe)| {
        let client = client.as_ref();
        async move {
            let start = std::time::Instant::now();
            let ok = match client {
                Some(client) => client
                    .get(&probe.url)
                    .timeout(Duration::from_millis(probe.timeout_ms))
                    .send()
                    .await
                    .is_ok_and(|response| response.status().is_success()),
                None => false,
            };
            (
                name.clone(),
                json!({"ready":ok,"required":probe.required,
                "elapsed_ms":start.elapsed().as_millis().min(u64::MAX as u128) as u64}),
                ok || !probe.required,
            )
        }
    }))
    .await;
    let ready = results.iter().all(|(_, _, ready)| *ready);
    let result = Value::Object(
        results
            .into_iter()
            .map(|(name, value, _)| (name, value))
            .collect(),
    );
    *state.probe_cache.lock().await = Some((std::time::Instant::now(), result.clone(), ready));
    (result, ready)
}

async fn dependency_status(State(state): State<AppState>) -> Json<Value> {
    let (dependencies, ready) = probe_dependencies(&state).await;
    Json(json!({"required_dependencies_ready":ready,"dependencies":dependencies}))
}

async fn readiness(State(state): State<AppState>) -> Response {
    let local = state
        .database
        .lock()
        .await
        .read(&state.scope, "health", 0, 1)
        .is_ok();
    let (_, dependencies) = probe_dependencies(&state).await;
    if local && dependencies {
        StatusCode::NO_CONTENT.into_response()
    } else {
        ApiError::unavailable().into_response()
    }
}

async fn run_operations(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let run = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let identity = &run.lifecycle.identity;
    let policy = state
        .policies
        .lock()
        .await
        .load_latest(&run_id, &identity.turn_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let models = state
        .database
        .lock()
        .await
        .read(&state.scope, &format!("run-model:{run_id}"), 0, 1000)
        .map_err(|_| ApiError::unavailable())?
        .into_iter()
        .map(|event| event.payload)
        .collect::<Vec<_>>();
    Ok(Json(
        json!({"version":env!("CARGO_PKG_VERSION"),"feature_flags":{"candle":cfg!(feature = "candle")},
        "scope":state.scope,"run_id":run_id,"thread_id":identity.thread_id,"turn_id":identity.turn_id,
        "actor_id":identity.actor_id,"provider":identity.provider,"configured_model":identity.model,
        "policy_digest":policy.snapshot.policy_digest,"policy_revision":policy.snapshot.revision,
        "model_selections":models,"status":run.lifecycle.status}),
    ))
}

async fn openapi() -> Json<Value> {
    Json(openapi_document())
}

fn openapi_document() -> Value {
    let mut document = json!({
      "openapi":"3.1.0", "info":{"title":"Vectora Engine Server API","version":"1.0.0","description":"API de runs duráveis da Vectora Engine."},
      "servers":[{"url":"/"}], "security":[{"serviceBearer":[]}],
      "components":{"securitySchemes":{"serviceBearer":{"type":"http","scheme":"bearer"}},"schemas":{
        "ApiError":{"type":"object","required":["code","message","request_id"],"properties":{"code":{"type":"string"},"message":{"type":"string"},"request_id":{"type":"string"}}},
        "RunStatus":{"type":"string","enum":["planned","running","waiting_approval","waiting_provider","tool_running","verifying","completed","degraded","failed","cancelled","recovery_required"]},
        "RunOperationStatus":{"oneOf":[{"type":"string","const":"accepted"},{"$ref":"#/components/schemas/RunStatus"}]},
        "RunOperationResponse":{"type":"object","required":["run_id","status"],"properties":{"run_id":{"type":"string","minLength":1},"status":{"$ref":"#/components/schemas/RunOperationStatus"},"remote_provider_stopped":{"type":"boolean","const":false}}},
        "RunAccepted":{"type":"object","required":["run_id","status","query_url"],"properties":{"run_id":{"type":"string","minLength":1},"status":{"$ref":"#/components/schemas/RunStatus"},"query_url":{"type":"string","format":"uri-reference"}}},
        "RunIdentity":{"type":"object","required":["contract_version","run_id","idempotency_key","thread_id","turn_id"],"properties":{"contract_version":{"type":"integer","const":1},"run_id":{"type":"string","minLength":1},"idempotency_key":{"type":"string","minLength":1},"thread_id":{"type":"string","minLength":1},"turn_id":{"type":"string","minLength":1},"actor_id":{"type":["string","null"]},"scope_id":{"type":["string","null"]},"provider":{"type":["string","null"]},"model":{"type":["string","null"]},"capabilities":{"type":"array","items":{"type":"string"}}}},
        "ChatRequest":{"type":"object","required":["contract_version","model","messages"],"properties":{"contract_version":{"type":"integer","const":1},"model":{"type":"string","minLength":1},"messages":{"type":"array","minItems":1,"items":{"type":"object","description":"Message do contrato chat do vectora-engine."}},"options":{"type":"object","description":"GenerationOptions do contrato chat do vectora-engine."},"tools":{"type":"array","items":{"type":"object","description":"ToolDefinition do contrato chat do vectora-engine."}},"extensions":{"type":"object","additionalProperties":true}}},
        "ToolContract":{"type":"object","required":["contract_version","schema_version","name","input_schema","required_capability","timeout_ms","effect","idempotency"],"properties":{"contract_version":{"type":"integer","const":1},"schema_version":{"type":"string","minLength":1},"name":{"type":"string","minLength":1},"description":{"type":["string","null"]},"input_schema":{"type":"object"},"output_schema":{"type":["object","null"]},"required_capability":{"type":"string","minLength":1},"timeout_ms":{"type":"integer","minimum":1},"effect":{"type":"string","enum":["read_only","external_effect","destructive"]},"idempotency":{"type":"string","enum":["not_guaranteed","idempotent","requires_key"]}}},
        "RunPolicyInput":{"type":"object","additionalProperties":false,"required":["digest","revision"],"properties":{"digest":{"type":"string","minLength":1},"revision":{"type":"string","minLength":1},"disabled_tools":{"type":"array","items":{"type":"string"}},"denied_capabilities":{"type":"array","items":{"type":"string"}},"untrusted_content":{"type":"boolean"},"approval_mode":{"type":["string","null"],"enum":["require_all_effects","require_destructive","capability_only",null]}}},
        "CreateRunRequest":{"type":"object","additionalProperties":false,"required":["identity","request","provider","model","tools"],"properties":{"identity":{"$ref":"#/components/schemas/RunIdentity"},"request":{"$ref":"#/components/schemas/ChatRequest"},"provider":{"type":"string","minLength":1},"model":{"type":"string","minLength":1},"tools":{"type":"array","items":{"$ref":"#/components/schemas/ToolContract"}},"policy":{"$ref":"#/components/schemas/RunPolicyInput"},"context":{"type":"object","description":"RunContext v1 com scope_id, revision e layers"},"route_with_decision":{"type":"boolean","default":false}}},
        "ToolResult":{"type":"object","required":["contract_version","run_id","turn_id","call_id","tool_name","status","effect_state","parts"],"properties":{"contract_version":{"type":"integer","const":2},"run_id":{"type":"string","minLength":1},"turn_id":{"type":"string","minLength":1},"call_id":{"type":"string","minLength":1},"tool_name":{"type":"string","minLength":1},"status":{"type":"string","enum":["succeeded","failed","denied","cancelled","timed_out"]},"effect_state":{"type":"string","enum":["not_applicable","not_applied","applied","unknown"]},"code":{"type":["string","null"]},"parts":{"type":"array","items":{"oneOf":[{"type":"object","required":["type","text"],"properties":{"type":{"const":"text"},"text":{"type":"string"}}},{"type":"object","required":["type","media_ref"],"properties":{"type":{"const":"image"},"media_ref":{"type":"object"}}}]}}}},
        "ToolResultRequest":{"type":"object","additionalProperties":false,"required":["result"],"properties":{"result":{"$ref":"#/components/schemas/ToolResult"}}},
        "ApprovalGrant":{"type":"object","required":["contract_version","binding_digest","approved_by","issued_at_ms","expires_at_ms"],"properties":{"contract_version":{"type":"integer","const":1},"binding_digest":{"type":"string","minLength":1},"approved_by":{"type":"string","minLength":1},"issued_at_ms":{"type":"integer","minimum":0},"expires_at_ms":{"type":"integer","minimum":0}}},
        "ApprovalRequest":{"type":"object","additionalProperties":false,"required":["approval_id","approved"],"properties":{"approval_id":{"type":"string","minLength":1},"approved":{"type":"boolean"},"grant":{"oneOf":[{"$ref":"#/components/schemas/ApprovalGrant"},{"type":"null"}]}}},
        "RunSnapshot":{"type":"object","required":["run_id","thread_id","turn_id","status","sequence"],"properties":{"run_id":{"type":"string"},"thread_id":{"type":"string"},"turn_id":{"type":"string"},"status":{"$ref":"#/components/schemas/RunStatus"},"sequence":{"type":"integer","minimum":0},"provider":{"type":"string"},"model":{"type":"string"}}}
      }},
      "paths":{
        "/v1/decisions/evaluate":{"post":{"responses":{"200":{"description":"Avaliação tipada e auditoria"},"401":{"description":"Token inválido"},"400":{"description":"Finalidade não configurada"}}}},
        "/v1/runs/{run_id}/decisions":{"get":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"200":{"description":"Avaliações e consumo persistidos"},"404":{"description":"Run não encontrada"}}}},
        "/health/live":{"get":{"security":[],"responses":{"204":{"description":"Processo HTTP ativo"}}}},
        "/health/ready":{"get":{"security":[],"responses":{"204":{"description":"Dependências locais prontas"},"503":{"description":"Store local indisponível"}}}},
        "/openapi.json":{"get":{"security":[],"responses":{"200":{"description":"Contrato OpenAPI da API v1","content":{"application/json":{"schema":{"type":"object"}}}}}}},
        "/v1/runs":{"post":{"parameters":[{"name":"Idempotency-Key","in":"header","required":true,"schema":{"type":"string"}}],"requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/CreateRunRequest"}}}},"responses":{"202":{"description":"Run admitida","content":{"application/json":{"schema":{"$ref":"#/components/schemas/RunAccepted"}}}},"401":{"description":"Token ausente ou inválido"},"409":{"description":"Chave idempotente conflitante"},"413":{"description":"Corpo excede o limite configurado"},"422":{"description":"Request inválido"}}}},
        "/v1/runs/{run_id}/transcript":{"get":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"200":{"description":"Transcrição persistida da run","content":{"application/json":{"schema":{"type":"object","properties":{"messages":{"type":"array","items":{"type":"object"}}}}}}},"401":{"description":"Token ausente ou inválido"},"404":{"description":"Run não encontrada"}}}},
        "/v1/runs/{run_id}":{"get":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"200":{"description":"Snapshot de lifecycle","content":{"application/json":{"schema":{"$ref":"#/components/schemas/RunSnapshot"}}}},"401":{"description":"Token ausente ou inválido"},"404":{"description":"Run não encontrada"}}}},
        "/v1/runs/{run_id}/events":{"get":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}},{"name":"Last-Event-ID","in":"header","schema":{"type":"string"}}],"responses":{"200":{"description":"Eventos ordenados em SSE"},"409":{"description":"Cursor inválido ou gap"}}}},
        "/v1/runs/{run_id}/tool-results/{tool_call_id}":{"post":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}},{"name":"tool_call_id","in":"path","required":true,"schema":{"type":"string"}}],"requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/ToolResultRequest"}}}},"responses":{"202":{"description":"Resultado persistido","content":{"application/json":{"schema":{"$ref":"#/components/schemas/RunOperationResponse"}}}},"401":{"description":"Token ausente ou inválido"},"409":{"description":"Resultado incompatível"},"413":{"description":"Corpo excede o limite configurado"},"422":{"description":"Resultado inválido"}}}},
        "/v1/runs/{run_id}/reconcile/{tool_call_id}":{"post":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}},{"name":"tool_call_id","in":"path","required":true,"schema":{"type":"string"}}],"requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/ToolResultRequest"}}}},"responses":{"202":{"description":"Reconciliação externa registrada","content":{"application/json":{"schema":{"$ref":"#/components/schemas/RunOperationResponse"}}}},"401":{"description":"Token ausente ou inválido"},"409":{"description":"Resultado não reconciliável ou conflitante"},"413":{"description":"Corpo excede o limite configurado"},"422":{"description":"Resultado inválido"}}}},
        "/v1/runs/{run_id}/approvals/{approval_id}":{"post":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}},{"name":"approval_id","in":"path","required":true,"schema":{"type":"string"}}],"requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/ApprovalRequest"}}}},"responses":{"202":{"description":"Decisão registrada","content":{"application/json":{"schema":{"$ref":"#/components/schemas/RunOperationResponse"}}}},"401":{"description":"Token ausente ou inválido"},"409":{"description":"Aprovação fora de escopo"},"422":{"description":"Grant inválido"}}}},
        "/v1/runs/{run_id}/cancel":{"post":{"parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"202":{"description":"Cancelamento local persistido","content":{"application/json":{"schema":{"$ref":"#/components/schemas/RunOperationResponse"}}}},"401":{"description":"Token ausente ou inválido"},"409":{"description":"Run não pode ser cancelada"}}}}
      }
    });
    document["components"]["schemas"]["DecisionPurpose"] = json!({
        "type":"string", "enum":["tool_risk","task_routing","subagent_routing","goal_progress",
            "context_retention","evidence_support","retry_disposition"]
    });
    document["components"]["schemas"]["DecisionRequest"] = json!({
        "type":"object","additionalProperties":false,"required":["state","questions"],
        "properties":{
            "state":{},"model":{"type":["string","null"]},
            "questions":{"type":"object","minProperties":1,"additionalProperties":{
                "type":"object","additionalProperties":false,"required":["type"],
                "properties":{"type":{"type":"string","enum":["choice","score","noul"]},
                    "instructions":{},"criteria":{}}
            }}
        }
    });
    document["components"]["schemas"]["DecisionEvaluation"] = json!({
        "type":"object","required":["audit","answers","observed_answers"],
        "properties":{"audit":{"type":"object","required":["purpose","status","require_human"],
            "properties":{"purpose":{"$ref":"#/components/schemas/DecisionPurpose"},
                "status":{"type":"string"},"require_human":{"type":"boolean"}}},
            "answers":{"type":["object","null"]},"observed_answers":{"type":["object","null"]}}
    });
    document["paths"]["/v1/decisions/evaluate"]["post"]["requestBody"] = json!({
        "required":true,"content":{"application/json":{"schema":{
            "type":"object","additionalProperties":false,"required":["purpose","request"],
            "properties":{"purpose":{"$ref":"#/components/schemas/DecisionPurpose"},
                "request":{"$ref":"#/components/schemas/DecisionRequest"}}
        }}}
    });
    document["paths"]["/v1/decisions/evaluate"]["post"]["responses"]["200"]["content"] =
        json!({"application/json":{"schema":{"$ref":"#/components/schemas/DecisionEvaluation"}}});
    document["paths"]["/v1/operations/status"] = json!({"get":{"responses":{
        "200":{"description":"Métricas agregadas do processo"},"401":{"description":"Token inválido"}}}});
    document["paths"]["/v1/operations/dependencies"] = json!({"get":{"responses":{
        "200":{"description":"Resultado dos probes configurados"},"401":{"description":"Token inválido"}}}});
    document["paths"]["/v1/runs/{run_id}/operations"] = json!({"get":{
        "parameters":[{"name":"run_id","in":"path","required":true,"schema":{"type":"string"}}],
        "responses":{"200":{"description":"Identidade, política e modelos da run"},
            "401":{"description":"Token inválido"},"404":{"description":"Run fora do escopo ou ausente"}}}});
    if let Some(paths) = document["paths"].as_object_mut()
        && let Some(services) = services::openapi_paths().as_object()
    {
        paths.extend(services.clone());
    }
    document
}

async fn create_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut input): Json<CreateRunRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let idempotency_header = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(ApiError::bad_request)?;
    if idempotency_header != input.identity.idempotency_key {
        return Err(ApiError::bad_request());
    }
    validate_create_input(&state.config, &mut input)?;
    if input.route_with_decision {
        if input
            .identity
            .provider
            .as_deref()
            .is_some_and(|p| p != input.provider)
            || input
                .identity
                .model
                .as_deref()
                .is_some_and(|m| m != input.model)
            || !state
                .config
                .providers
                .get(&input.provider)
                .is_some_and(|p| p.models.contains(&input.model))
        {
            return Err(ApiError::bad_request());
        }
        let purpose = input
            .routing_purpose
            .unwrap_or(vectora_engine::decisions::DecisionPurpose::TaskRouting);
        let (provider, model) = decision_api::route(
            &state,
            &input.identity.run_id,
            purpose,
            &input.provider,
            &input.model,
            decision_api::task_text(&input.request),
        )
        .await?;
        input.provider = provider;
        input.model = model;
        input.request.model.clone_from(&input.model);
        input.identity.provider = Some(input.provider.clone());
        input.identity.model = Some(input.model.clone());
    }
    let create_lock = run_lock(&state, &input.identity.run_id).await;
    let _create_guard = create_lock.lock().await;
    let path = state.config.sqlite_path.clone();
    let sources = state.config.trusted_skill_sources.clone();
    let signers = state.config.trusted_skill_signers.clone();
    let scope = state.scope.clone();
    let run_id = input.identity.run_id.clone();
    let skill_snapshot = tokio::task::spawn_blocking(move || {
        vectora_engine::skill_store::SqliteSkillStore::open(&path, sources)?
            .with_trusted_signers(signers)
            .find_snapshot(&scope, &run_id)
    })
    .await
    .map_err(|_| ApiError::unavailable())?
    .map_err(|_| ApiError::unavailable())?;
    let definitions = tool_chat_definitions(&input.tools).map_err(|_| ApiError::bad_request())?;
    if !input.request.tools.is_empty() && input.request.tools != definitions {
        return Err(ApiError::bad_request());
    }
    input.request.tools = definitions;
    let context = input
        .context
        .as_ref()
        .map(|context| vectora_engine::harness::resolve_run_context(context, &state.scope))
        .transpose()
        .map_err(|_| ApiError::bad_request())?;
    if let Some(context) = &context {
        input.request.messages.splice(0..0, context.messages());
    }
    if let Some(snapshot) = &skill_snapshot {
        input.request.messages.splice(0..0, snapshot.messages());
    }
    let chat = PersistableChatRequest::new(input.request.clone())
        .map_err(|_| ApiError::bad_request())?
        .into_inner();
    let provider_config = state
        .config
        .providers
        .get(&input.provider)
        .cloned()
        .ok_or_else(ApiError::bad_request)?;
    if !provider_config
        .models
        .iter()
        .any(|model| model == &input.model)
    {
        return Err(ApiError::bad_request());
    }
    if chat.model != input.model {
        return Err(ApiError::bad_request());
    }
    if input
        .identity
        .provider
        .as_deref()
        .is_some_and(|name| name != input.provider)
        || input
            .identity
            .model
            .as_deref()
            .is_some_and(|name| name != input.model)
    {
        return Err(ApiError::bad_request());
    }
    input.identity.provider = Some(input.provider.clone());
    input.identity.model = Some(input.model.clone());
    let now = now_ms();
    let (trusted_policy, _) = trusted_tool_policy(&state.config);
    let policy_input = input.policy.clone().unwrap_or(RunPolicyInput {
        digest: trusted_policy.digest(),
        revision: trusted_policy.revision.clone(),
        disabled_tools: vec![],
        denied_capabilities: vec![],
        untrusted_content: false,
        approval_mode: None,
    });
    if trusted_policy.digest() != policy_input.digest
        || trusted_policy.revision != policy_input.revision
        || policy_input.approval_mode.is_some_and(|mode| {
            approval_strength(mode) < approval_strength(state.config.minimum_approval_mode)
        })
    {
        return Err(ApiError::bad_request());
    }
    let policy = PolicySnapshot {
        contract_version: TOOL_POLICY_CONTRACT_VERSION,
        run_id: input.identity.run_id.clone(),
        thread_id: input.identity.thread_id.clone(),
        turn_id: input.identity.turn_id.clone(),
        actor_id: input.identity.actor_id.clone(),
        scope_id: input.identity.scope_id.clone(),
        policy_digest: policy_input.digest.clone(),
        revision: policy_input.revision.clone(),
        disabled_tools: policy_input.disabled_tools.clone(),
        denied_capabilities: policy_input.denied_capabilities.clone(),
        untrusted_content: policy_input.untrusted_content,
        approval_mode: policy_input
            .approval_mode
            .unwrap_or(state.config.minimum_approval_mode),
        expires_at_ms: None,
    };
    let mut persisted_request = json!({
        "request": chat,
        "transcript": chat,
        "provider": input.provider,
        "model": input.model,
        "tools": input.tools,
        "policy": policy_input,
        "pending_completion": Value::Null
    });
    if let Some(binding) = &input.delegation {
        persisted_request["delegation"] = json!(binding);
    }
    if let Some(context) = context {
        persisted_request["context"] =
            serde_json::to_value(context).map_err(|_| ApiError::bad_request())?;
    }
    if let Some(snapshot) = skill_snapshot {
        persisted_request["skill_snapshot"] =
            serde_json::to_value(snapshot).map_err(|_| ApiError::bad_request())?;
    }
    let prior_reservation = state
        .database
        .lock()
        .await
        .find_run_reservation(
            &state.scope,
            &input.identity.idempotency_key,
            &input.identity.thread_id,
            &input.identity.turn_id,
            &input.identity.run_id,
        )
        .map_err(|_| ApiError::unavailable())?;
    if prior_reservation.is_some_and(|reservation| {
        reservation.thread_id != input.identity.thread_id
            || reservation.turn_id != input.identity.turn_id
            || reservation.run_id != input.identity.run_id
            || reservation.idempotency_key != input.identity.idempotency_key
            || reservation.request != persisted_request
    }) {
        return Err(ApiError::conflict());
    }
    if let Some(existing) = state
        .runs
        .lock()
        .await
        .load_latest(&input.identity.run_id)
        .map_err(|_| ApiError::unavailable())?
    {
        if existing.lifecycle.identity != input.identity {
            return Err(ApiError::conflict());
        }
        let metadata = state
            .database
            .lock()
            .await
            .read(
                &state.scope,
                &format!("server_run:{}", input.identity.run_id),
                0,
                RUN_METADATA_PAGE_SIZE,
            )
            .map_err(|_| ApiError::unavailable())?;
        let existing_payload = metadata.last().map(|event| event.payload.clone());
        if !existing_payload
            .as_ref()
            .is_some_and(|payload| same_run_input(payload, &persisted_request))
        {
            return Err(ApiError::conflict());
        }
        if existing.lifecycle.status != RunStatus::Planned {
            return Ok((
                StatusCode::ACCEPTED,
                Json(RunAccepted {
                    run_id: input.identity.run_id.clone(),
                    status: existing.lifecycle.status,
                    query_url: format!("/v1/runs/{}", input.identity.run_id),
                }),
            ));
        }
    }
    let admission_started = std::time::Instant::now();
    let permit = match state.gate.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            state
                .metrics
                .admission_rejections
                .fetch_add(1, Ordering::Relaxed);
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "capacity_exceeded",
                "run capacity is full",
            ));
        }
    };
    state.metrics.admission.observe(admission_started.elapsed());
    let lifecycle_admission = state
        .runs
        .lock()
        .await
        .admit(input.identity.clone(), persisted_request.clone())
        .map_err(map_run_error)?;
    if lifecycle_admission.state.lifecycle.status != RunStatus::Planned {
        return Ok((
            StatusCode::ACCEPTED,
            Json(RunAccepted {
                run_id: input.identity.run_id.clone(),
                status: lifecycle_admission.state.lifecycle.status,
                query_url: format!("/v1/runs/{}", input.identity.run_id),
            }),
        ));
    }
    let metadata_history = state
        .database
        .lock()
        .await
        .read(
            &state.scope,
            &format!("server_run:{}", input.identity.run_id),
            0,
            RUN_METADATA_PAGE_SIZE,
        )
        .map_err(|_| ApiError::unavailable())?;
    if let Some(existing) = metadata_history.first() {
        if existing.payload != persisted_request {
            return Err(ApiError::conflict());
        }
    } else {
        state
            .database
            .lock()
            .await
            .append(EventDraft {
                scope: state.scope.clone(),
                aggregate: format!("server_run:{}", input.identity.run_id),
                event_id: format!("run-metadata:{}", input.identity.run_id),
                idempotency_key: format!("run-metadata:{}", input.identity.run_id),
                event_type: "server_run_metadata.v1".into(),
                payload: persisted_request.clone(),
                expected_version: 0,
            })
            .map_err(|_| ApiError::conflict())?;
    }
    {
        let mut policies = state.policies.lock().await;
        policies
            .save_snapshot(
                &lifecycle_admission.state.lifecycle,
                policy,
                &format!("policy-start:{}", input.identity.run_id),
                now,
            )
            .map_err(|_| ApiError::conflict())?;
    }
    {
        let mut loops = state.loops.lock().await;
        if loops
            .load_latest(&input.identity.run_id, &input.identity.turn_id)
            .map_err(|_| ApiError::unavailable())?
            .is_none()
        {
            loops
                .start(
                    input.identity.run_id.clone(),
                    input.identity.turn_id.clone(),
                    ModelToolLoopSettings {
                        max_tool_calls: state.config.max_tool_calls_per_turn as u32,
                        ..Default::default()
                    },
                    &format!("loop-start:{}", input.identity.run_id),
                )
                .map_err(|_| ApiError::conflict())?;
        }
    }
    let mut run_state = state.runs.lock().await;
    let running = run_state
        .transition(
            &lifecycle_admission.state,
            RunStatus::Running,
            &format!("run-start:{}", input.identity.run_id),
        )
        .map_err(map_run_error)?;
    run_state
        .sync_conversation_events(&input.identity.thread_id, &input.identity.run_id, now)
        .map_err(|_| ApiError::unavailable())?;
    drop(run_state);
    let provider = state
        .provider_client(provider_config.client)
        .map_err(|_| ApiError::bad_request())?;
    let api_state = state.clone();
    let identity = input.identity.clone();
    let tools = input.tools.clone();
    let request = chat;
    state
        .run_permits
        .lock()
        .await
        .insert(input.identity.run_id.clone(), permit);
    spawn_model_turn(
        &api_state,
        identity,
        request,
        tools,
        provider,
        running.state,
    )
    .await;
    Ok((
        StatusCode::ACCEPTED,
        Json(RunAccepted {
            run_id: input.identity.run_id.clone(),
            status: RunStatus::Running,
            query_url: format!("/v1/runs/{}", input.identity.run_id),
        }),
    ))
}

fn validate_create_input(
    config: &ServerConfig,
    input: &mut CreateRunRequest,
) -> Result<(), ApiError> {
    vectora_engine::harness::ToolRegistry::new(config.trusted_tools.clone())
        .and_then(|registry| registry.validate_selection(&input.tools))
        .map_err(|_| ApiError::bad_request())?;
    if input.identity.contract_version != RUN_CONTRACT_VERSION
        || input.identity.idempotency_key.trim().is_empty()
        || input.provider.trim().is_empty()
        || input.model.trim().is_empty()
        || input.request.contract_version != CHAT_CONTRACT_VERSION
        || input.request.messages.is_empty()
        || input.policy.as_ref().is_some_and(|policy| {
            policy.digest.trim().is_empty()
                || policy.revision.trim().is_empty()
                || policy.disabled_tools.len() > 256
                || policy.denied_capabilities.len() > 256
                || policy
                    .disabled_tools
                    .iter()
                    .chain(policy.denied_capabilities.iter())
                    .any(|value| {
                        value.trim().is_empty()
                            || value.len() > 1024
                            || value.chars().any(char::is_control)
                    })
        })
    {
        return Err(ApiError::bad_request());
    }
    input.request.model.clone_from(&input.model);
    match input.identity.scope_id.as_deref() {
        Some(scope) if scope != config.scope_id => return Err(ApiError::bad_request()),
        Some(_) => {}
        None => input.identity.scope_id = Some(config.scope_id.clone()),
    }
    Ok(())
}

fn trusted_tool_policy(
    config: &ServerConfig,
) -> (
    vectora_engine::harness::ResourcePolicy,
    BTreeMap<String, String>,
) {
    let registry = vectora_engine::harness::ToolRegistry::new(config.trusted_tools.clone())
        .expect("server configuration is validated before serving requests");
    let revision = config
        .resource_policy
        .as_ref()
        .map_or("1", |policy| policy.revision.as_str());
    (
        registry.resource_policy(&config.scope_id, revision),
        registry.owners(),
    )
}

enum ProviderClient {
    OpenAi(vectora_engine::chat::OpenAiCompatibleClient),
    Native(vectora_engine::chat::NativeChatClient),
    #[cfg(feature = "candle")]
    Candle(vectora_engine::chat::CandleClient),
    #[cfg(test)]
    Mock(MockProvider),
}

impl ProviderClient {
    fn new(config: ProviderClientConfig) -> Result<Self, vectora_engine::chat::ChatError> {
        match config {
            ProviderClientConfig::Candle(_) => {
                Err(vectora_engine::chat::ChatError::InvalidConfiguration(
                    "Candle must be loaded at server startup",
                ))
            }
            ProviderClientConfig::OpenAiCompatible(settings) => {
                let settings: OpenAiCompatibleSettings =
                    serde_json::from_value(settings).map_err(|_| {
                        vectora_engine::chat::ChatError::InvalidConfiguration(
                            "provider settings are invalid",
                        )
                    })?;
                Ok(Self::OpenAi(
                    vectora_engine::chat::OpenAiCompatibleClient::new(settings.into_config())?,
                ))
            }
            ProviderClientConfig::Native(settings) => {
                let settings: NativeChatSettings =
                    serde_json::from_value(settings).map_err(|_| {
                        vectora_engine::chat::ChatError::InvalidConfiguration(
                            "provider settings are invalid",
                        )
                    })?;
                Ok(Self::Native(vectora_engine::chat::NativeChatClient::new(
                    settings,
                )?))
            }
        }
    }
    async fn complete_measured(
        &self,
        request: ChatRequest,
        state: &AppState,
        attempt: &ProviderAttemptRecord,
    ) -> Result<ChatCompletion, vectora_engine::chat::ChatError> {
        use futures_util::StreamExt;
        use vectora_engine::chat::{
            ChatError, ChatEventKind, TurnAccumulator, TurnAccumulatorSettings,
        };
        if !state.config.observe_provider_stream {
            return self.complete(request).await;
        }
        let started = std::time::Instant::now();
        let mut stream = match self {
            Self::OpenAi(client) => client.stream(request).await?,
            Self::Native(client) => client.stream(request).await?,
            #[cfg(feature = "candle")]
            Self::Candle(_) => return self.complete(request).await,
            #[cfg(test)]
            Self::Mock(_) => return self.complete(request).await,
        };
        let mut accumulator = TurnAccumulator::new(TurnAccumulatorSettings::new(&attempt.turn_id))
            .map_err(|_| ChatError::InvalidResponse)?;
        let mut observed = false;
        while let Some(event) = stream.next().await {
            let event = event.map_err(|error| {
                if observed {
                    ChatError::Protocol("provider stream failed after output")
                } else {
                    error
                }
            })?;
            if !observed
                && matches!(
                    &event.event,
                    ChatEventKind::TextDelta { .. }
                        | ChatEventKind::ReasoningDelta { .. }
                        | ChatEventKind::ToolCallDelta { .. }
                )
            {
                let first_output = started.elapsed();
                state
                    .loops
                    .lock()
                    .await
                    .record_provider_attempt(ProviderAttemptRecord {
                        phase: ProviderAttemptPhase::OutputObserved,
                        ..attempt.clone()
                    })
                    .map_err(|_| {
                        ChatError::Protocol("cannot persist provider output observation")
                    })?;
                state.metrics.provider_first_output.observe(first_output);
                observed = true;
            }
            accumulator
                .push(event)
                .map_err(|_| ChatError::InvalidResponse)?;
        }
        accumulator.finish().map_err(|_| ChatError::InvalidResponse)
    }

    async fn complete(
        &self,
        request: ChatRequest,
    ) -> Result<ChatCompletion, vectora_engine::chat::ChatError> {
        match self {
            Self::OpenAi(client) => client.complete(request).await,
            Self::Native(client) => client.complete(request).await,
            #[cfg(feature = "candle")]
            Self::Candle(client) => client.complete(request).await,
            #[cfg(test)]
            Self::Mock(completions) => completions.lock().await.pop_front().unwrap_or_else(|| {
                Err(vectora_engine::chat::ChatError::InvalidConfiguration(
                    "test provider has no queued completion",
                ))
            }),
        }
    }
}

async fn drive_model(
    state: AppState,
    identity: RunIdentity,
    mut request: ChatRequest,
    tools: Vec<ToolContract>,
    provider: ProviderClient,
    _run_state: DurableRunLifecycleState,
) -> Result<(), ApiError> {
    let metadata = load_run_request_value(&state, &identity).await?;
    let delegation: Option<delegation_api::DelegationBinding> =
        serde_json::from_value(metadata["delegation"].clone())
            .map_err(|_| ApiError::unavailable())?;
    let remaining = if let Some(binding) = &delegation {
        let store = state.delegations.lock().await;
        let checkpoint = store
            .load(&binding.root)
            .map_err(delegation_error)?
            .ok_or_else(ApiError::not_found)?;
        let node = checkpoint
            .tree
            .node(&binding.child)
            .ok_or_else(ApiError::not_found)?;
        if node.status != vectora_engine::delegation::DelegationStatus::Running {
            return Err(ApiError::conflict());
        }
        let remaining = checkpoint
            .tree
            .remaining(&binding.child)
            .map_err(|_| ApiError::conflict())?;
        if remaining == 0 {
            return Err(ApiError::conflict());
        }
        let cap = remaining.min(u32::MAX as u64) as u32;
        request.options.max_tokens = Some(request.options.max_tokens.unwrap_or(cap).min(cap));
        Some(remaining)
    } else {
        None
    };
    request.tools = tool_chat_definitions(&tools).map_err(|_| ApiError::bad_request())?;
    use vectora_engine::decisions::DecisionPurpose;
    if state.decisions.configured(DecisionPurpose::ContextRetention)
        && decision_api::predicate(&state, &identity, &format!("context:{}", vectora_engine::chat::sha256_hex(&serde_json::to_vec(&request.messages).map_err(|_| ApiError::bad_request())?)), DecisionPurpose::ContextRetention,
            json!({"task":decision_api::task_text(&request),"messages":decision_api::message_context(&request)}),
            "O contexto disponível é suficiente para continuar a tarefa?").await?
    {
        stop_for_decision(&state, &identity, "context_retention").await?;
        return Ok(());
    }
    if request.messages.last().is_some_and(|m| m.role == vectora_engine::chat::MessageRole::Tool)
        && state.decisions.configured(DecisionPurpose::EvidenceSupport)
        && decision_api::predicate(&state, &identity, &format!("evidence:{}", request.messages.len()), DecisionPurpose::EvidenceSupport,
            json!({"task":decision_api::task_text(&request),"evidence":request.messages.last().map(|m| &m.content)}),
            "A evidência fornecida sustenta a continuação da tarefa?").await?
    {
        stop_for_decision(&state, &identity, "evidence_support").await?;
        return Ok(());
    }
    if let Some(budget) = state.config.context_budgets.get(&request.model).copied() {
        let source = request.messages.clone();
        let projection =
            vectora_engine::context_window::project_byte_bounded_request(&mut request, budget)
                .map_err(|_| ApiError::bad_request())?;
        let aggregate = format!(
            "context_snapshot:{}:{}:{}:{}",
            identity.run_id,
            projection.source_digest,
            budget.window_tokens,
            budget.reserved_output_tokens
        );
        state
            .database
            .lock()
            .await
            .append(EventDraft {
                scope: state.scope.clone(),
                aggregate: aggregate.clone(),
                event_id: aggregate.clone(),
                idempotency_key: aggregate,
                event_type: "context_snapshot.v1".into(),
                payload: serde_json::to_value(vectora_engine::context_window::ContextSnapshot {
                    projection,
                    source,
                })
                .map_err(|_| ApiError::unavailable())?,
                expected_version: 0,
            })
            .map_err(|_| ApiError::unavailable())?;
    }
    let _ = state
        .runs
        .lock()
        .await
        .transition(
            &_run_state,
            RunStatus::WaitingProvider,
            &format!("provider-start:{}:{}", identity.run_id, now_ms()),
        )
        .map_err(map_run_error)?;
    state
        .metrics
        .provider_attempts
        .fetch_add(1, Ordering::Relaxed);
    let mut attempt = {
        let mut loops = state.loops.lock().await;
        let current = loops
            .load_latest(&identity.run_id, &identity.turn_id)
            .map_err(|_| ApiError::unavailable())?
            .ok_or_else(ApiError::not_found)?;
        let attempt = ProviderAttemptRecord {
            run_id: identity.run_id.clone(),
            turn_id: identity.turn_id.clone(),
            logical_step: current.loop_state.model_turns,
            attempt: 1,
            phase: ProviderAttemptPhase::Started,
        };
        loops
            .record_provider_attempt(attempt.clone())
            .map_err(|_| ApiError::conflict())?;
        attempt
    };
    let started = std::time::Instant::now();
    let response = tokio::time::timeout(
        Duration::from_secs(state.config.provider_timeout_secs),
        provider.complete_measured(request.clone(), &state, &attempt),
    )
    .await;
    state.metrics.provider_elapsed_ms.fetch_add(
        started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        Ordering::Relaxed,
    );
    // Retry only a connection failure before any output was observed. Delegated
    // calls retain their original reservation and require reconciliation.
    let response = if matches!(
        &response,
        Ok(Err(vectora_engine::chat::ChatError::Connection))
    ) && delegation.is_none()
        && state
            .decisions
            .configured(DecisionPurpose::RetryDisposition)
    {
        // A recommendation must explicitly permit the retry.
        let evaluation = decision_api::cached(
            &state,
            &identity.run_id,
            &format!("retry:{}", attempt.logical_step),
            DecisionPurpose::RetryDisposition,
            vectora_engine::decisions::noul_request(
                json!({"failure":"connection"}),
                "É seguro repetir a chamada de geração sem saída observada?",
            ),
        )
        .await?;
        let permitted = evaluation.audit.mode
            == Some(vectora_engine::decisions::DecisionMode::Enforced)
            && matches!(evaluation.answers.as_ref().and_then(|a| a.get("decision")),
                Some(vectora_engine::decisions::DecisionValue::Noul { probability }) if *probability >= state.decisions.positive_threshold(DecisionPurpose::RetryDisposition));
        decision_api::consume(
            &state,
            &identity.run_id,
            &format!("retry:{}", attempt.logical_step),
            if permitted { "retried" } else { "not_retried" },
        )
        .await?;
        if permitted {
            let mut loops = state.loops.lock().await;
            loops
                .record_provider_attempt(ProviderAttemptRecord {
                    phase: ProviderAttemptPhase::Failed,
                    ..attempt.clone()
                })
                .map_err(|_| ApiError::unavailable())?;
            attempt.attempt = 2;
            loops
                .record_provider_attempt(attempt.clone())
                .map_err(|_| ApiError::conflict())?;
            drop(loops);
            state
                .metrics
                .provider_attempts
                .fetch_add(1, Ordering::Relaxed);
            tokio::time::timeout(
                Duration::from_secs(state.config.provider_timeout_secs),
                provider.complete_measured(request, &state, &attempt),
            )
            .await
        } else {
            response
        }
    } else {
        response
    };
    let completion = match response {
        Ok(Ok(completion)) => {
            if let Some(usage) = &completion.usage {
                state.metrics.usage(usage);
            }
            let selected = completion
                .selected_model_id
                .as_deref()
                .filter(|model| model.len() <= 256 && !model.chars().any(char::is_control));
            let aggregate = format!("run-model:{}", identity.run_id);
            {
                let mut db = state.database.lock().await;
                let history = db
                    .read(&state.scope, &aggregate, 0, 1000)
                    .map_err(|_| ApiError::unavailable())?;
                if !history
                    .iter()
                    .any(|event| event.payload["logical_step"] == attempt.logical_step)
                {
                    if history.len() >= 1000 {
                        return Err(ApiError::conflict());
                    }
                    let event_id = format!("{aggregate}:{}", attempt.logical_step);
                    db.append(EventDraft {
                            scope: state.scope.clone(), aggregate,
                            event_id: event_id.clone(), idempotency_key: event_id,
                            event_type: "run_model_selection.v1".into(),
                            payload: json!({"provider":identity.provider,"configured_model":identity.model,
                                "reported_model":selected,"logical_step":attempt.logical_step}),
                            expected_version: history.len() as u64,
                        }).map_err(|_| ApiError::unavailable())?;
                }
            }
            state
                .loops
                .lock()
                .await
                .record_provider_attempt(ProviderAttemptRecord {
                    phase: ProviderAttemptPhase::Completed,
                    ..attempt.clone()
                })
                .map_err(|_| ApiError::unavailable())?;
            if let (Some(binding), Some(remaining)) = (&delegation, remaining) {
                // Missing usage is charged conservatively against the reservation.
                let cost = completion
                    .usage
                    .as_ref()
                    .map(|u| u.output_tokens)
                    .unwrap_or(remaining);
                let charged = {
                    let mut store = state.delegations.lock().await;
                    let checkpoint = store
                        .load(&binding.root)
                        .map_err(delegation_error)?
                        .ok_or_else(ApiError::not_found)?;
                    let key = vectora_engine::delegation::child_run_id(
                        &binding.child,
                        &attempt.logical_step.to_string(),
                    );
                    store.apply(
                        &binding.root,
                        &format!("system:charge:{key}"),
                        checkpoint.sequence,
                        DelegationOperation::Charge {
                            child: binding.child.clone(),
                            cost,
                        },
                    )
                };
                if let Err(error) = charged {
                    mark_recovery_required(&state, &identity).await;
                    return Err(delegation_error(error));
                }
            }
            completion
        }
        _ => {
            state
                .loops
                .lock()
                .await
                .record_provider_attempt(ProviderAttemptRecord {
                    phase: ProviderAttemptPhase::Failed,
                    ..attempt
                })
                .map_err(|_| ApiError::unavailable())?;
            state
                .metrics
                .provider_failures
                .fetch_add(1, Ordering::Relaxed);
            state.metrics.recoveries.fetch_add(1, Ordering::Relaxed);
            state.metrics.clear(&identity.run_id);
            let latest = state
                .runs
                .lock()
                .await
                .load_latest(&identity.run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            let mut runs = state.runs.lock().await;
            let _ = runs.transition(
                &latest,
                RunStatus::RecoveryRequired,
                &format!("provider-uncertain:{}:{}", identity.run_id, now_ms()),
            );
            let _ = runs.sync_conversation_events(&identity.thread_id, &identity.run_id, now_ms());
            return Err(ApiError::unavailable());
        }
    };
    save_pending_completion(&state, &identity, &completion).await?;
    process_completion(state, identity, completion, tools).await
}

async fn spawn_model_turn(
    state: &AppState,
    identity: RunIdentity,
    request: ChatRequest,
    tools: Vec<ToolContract>,
    provider: ProviderClient,
    running: DurableRunLifecycleState,
) {
    let mut run_tasks = state.run_tasks.lock().await;
    let task_state = state.clone();
    let task_identity = identity.clone();
    let task = tokio::spawn(async move {
        if drive_model(
            task_state.clone(),
            task_identity.clone(),
            request,
            tools,
            provider,
            running,
        )
        .await
        .is_err()
        {
            mark_recovery_required(&task_state, &task_identity).await;
        }
        task_state
            .run_tasks
            .lock()
            .await
            .remove(&task_identity.run_id);
    });
    run_tasks.insert(identity.run_id, task.abort_handle());
}

async fn mark_recovery_required(state: &AppState, identity: &RunIdentity) {
    state.metrics.clear(&identity.run_id);
    let latest = state.runs.lock().await.load_latest(&identity.run_id);
    if let Ok(Some(current)) = latest
        && !matches!(
            current.lifecycle.status,
            RunStatus::Completed
                | RunStatus::Degraded
                | RunStatus::Failed
                | RunStatus::Cancelled
                | RunStatus::RecoveryRequired
        )
    {
        let mut runs = state.runs.lock().await;
        if let Ok(recovered) = runs.transition(
            &current,
            RunStatus::RecoveryRequired,
            &format!("runtime-error:{}:{}", identity.run_id, now_ms()),
        ) {
            state.metrics.recoveries.fetch_add(1, Ordering::Relaxed);
            let _ = runs.sync_conversation_events(&identity.thread_id, &identity.run_id, now_ms());
            let _ = recovered;
        }
    }
    state.run_permits.lock().await.remove(&identity.run_id);
}

async fn process_completion(
    state: AppState,
    identity: RunIdentity,
    completion: ChatCompletion,
    tools: Vec<ToolContract>,
) -> Result<(), ApiError> {
    vectora_engine::harness::ToolRegistry::new(state.config.trusted_tools.clone())
        .and_then(|registry| registry.validate_selection(&tools))
        .map_err(|_| ApiError::conflict())?;
    let turn = identity.turn_id.clone();
    let current = state
        .runs
        .lock()
        .await
        .load_latest(&identity.run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if matches!(
        current.lifecycle.status,
        RunStatus::Cancelled
            | RunStatus::RecoveryRequired
            | RunStatus::Completed
            | RunStatus::Degraded
            | RunStatus::Failed
    ) {
        return Ok(());
    }
    let running = if current.lifecycle.status == RunStatus::Running {
        current
    } else {
        state
            .runs
            .lock()
            .await
            .transition(
                &current,
                RunStatus::Running,
                &format!("provider-returned:{}:{}", identity.run_id, now_ms()),
            )
            .map_err(map_run_error)?
            .state
    };
    if decision_api::tool_risk(&state, &identity, &completion, &tools).await? {
        stop_for_decision(&state, &identity, "tool_risk").await?;
        return Ok(());
    }
    if completion.tool_calls.is_empty()
        && state
            .decisions
            .configured(vectora_engine::decisions::DecisionPurpose::GoalProgress)
        && decision_api::predicate(
            &state,
            &identity,
            "goal:completion",
            vectora_engine::decisions::DecisionPurpose::GoalProgress,
            json!({"task":decision_api::task_text(&serde_json::from_value::<ChatRequest>(
                load_run_request_value(&state, &identity).await?["request"].clone()
            ).map_err(|_| ApiError::unavailable())?), "completion":completion.content}),
            "A resposta conclui o objetivo da execução?",
        )
        .await?
    {
        stop_for_decision(&state, &identity, "goal_progress").await?;
        return Ok(());
    }
    let policy = state
        .policies
        .lock()
        .await
        .load_latest(&identity.run_id, &turn)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let now = now_ms();
    let (resources, owners) = trusted_tool_policy(&state.config);
    let evaluated = state
        .policies
        .lock()
        .await
        .authorize_with_resources(
            &policy,
            &running.lifecycle,
            &completion,
            &tools,
            ToolDispatchSettings {
                max_calls_per_turn: state.config.max_tool_calls_per_turn,
            },
            &format!("authorize:{}:{}", identity.run_id, now),
            now,
            Some((&resources, &owners)),
        )
        .map_err(|_| ApiError::conflict())?;
    if evaluated.evaluation.status
        == vectora_engine::harness::PolicyEvaluationStatus::AwaitingApproval
    {
        let waiting = state
            .runs
            .lock()
            .await
            .transition(
                &running,
                RunStatus::WaitingApproval,
                &format!("approval-wait:{}:{}", identity.run_id, now),
            )
            .map_err(map_run_error)?;
        for decision in &evaluated.evaluation.decisions {
            if let vectora_engine::harness::ToolAuthorizationDecision::RequireApproval { request } =
                decision
            {
                state.metrics.start(
                    &identity.run_id,
                    &format!("approval:{}", request.binding_digest),
                );
                append_event(
                    &state,
                    &identity,
                    Some(&request.call_id),
                    ConversationEventKind::ApprovalRequested {
                        approval_id: request.binding_digest.clone(),
                    },
                    now,
                )
                .await?;
            }
        }
        append_event(
            &state,
            &identity,
            None,
            ConversationEventKind::Progress {
                code: "run.waiting_approval".into(),
            },
            now,
        )
        .await?;
        let _ = waiting;
        return Ok(());
    }
    let loop_state = state
        .loops
        .lock()
        .await
        .load_latest(&identity.run_id, &turn)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let dispatch = evaluated
        .evaluation
        .dispatch
        .ok_or_else(ApiError::conflict)?;
    let transition = state
        .loops
        .lock()
        .await
        .accept_model_turn(
            &loop_state,
            completion,
            dispatch,
            &format!("accept-model:{}:{}", identity.run_id, now_ms()),
        )
        .map_err(|_| ApiError::conflict())?;
    let action = transition.action;
    match action {
        ModelToolLoopAction::ExecuteTools { invocations, .. } => {
            let tool_running = state
                .runs
                .lock()
                .await
                .load_latest(&identity.run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            let running_tools = state
                .runs
                .lock()
                .await
                .transition(
                    &tool_running,
                    RunStatus::ToolRunning,
                    &format!("tools-pending:{}:{}", identity.run_id, now_ms()),
                )
                .map_err(map_run_error)?;
            let _ = invocations;
            for pending in &transition.state.loop_state.pending_results {
                let contract = tools
                    .iter()
                    .find(|tool| tool.name == pending.tool_name)
                    .ok_or_else(ApiError::conflict)?;
                let call = transition
                    .state
                    .loop_state
                    .pending_completion
                    .as_ref()
                    .and_then(|completion| {
                        completion
                            .tool_calls
                            .iter()
                            .find(|call| call.id == pending.call_id)
                    })
                    .ok_or_else(ApiError::conflict)?;
                let vectora_engine::chat::ToolArguments::Object { value } = &call.arguments else {
                    return Err(ApiError::bad_request());
                };
                let arguments = Value::Object(value.clone().into_iter().collect());
                let schema = jsonschema::validator_for(&contract.input_schema)
                    .map_err(|_| ApiError::bad_request())?;
                if !schema.is_valid(&arguments) {
                    return Err(ApiError::bad_request());
                }
                state
                    .metrics
                    .start(&identity.run_id, &format!("tool:{}", pending.call_id));
                append_event(
                    &state,
                    &identity,
                    Some(&format!("tool-{}", pending.call_id)),
                    ConversationEventKind::ToolCallRequested {
                        step_id: format!("tool-{}", pending.call_id),
                        tool_call_id: pending.call_id.clone(),
                        tool_name: pending.tool_name.clone(),
                        arguments,
                    },
                    now_ms(),
                )
                .await?;
            }
            let _ = running_tools;
        }
        ModelToolLoopAction::Complete {
            assistant_completion,
            ..
        } => finish_run(&state, &identity, assistant_completion, &running).await?,
        ModelToolLoopAction::Stopped { .. } => {
            let latest = state
                .runs
                .lock()
                .await
                .load_latest(&identity.run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            state
                .runs
                .lock()
                .await
                .transition(
                    &latest,
                    RunStatus::Failed,
                    &format!("loop-stopped:{}", identity.run_id),
                )
                .map_err(map_run_error)?;
            state
                .runs
                .lock()
                .await
                .sync_conversation_events(&identity.thread_id, &identity.run_id, now_ms())
                .map_err(|_| ApiError::unavailable())?;
            state.run_permits.lock().await.remove(&identity.run_id);
        }
        ModelToolLoopAction::RecoveryRequired { .. } => {
            state.metrics.recoveries.fetch_add(1, Ordering::Relaxed);
            state.metrics.clear(&identity.run_id);
            let latest = state
                .runs
                .lock()
                .await
                .load_latest(&identity.run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            state
                .runs
                .lock()
                .await
                .transition(
                    &latest,
                    RunStatus::RecoveryRequired,
                    &format!("loop-recovery:{}", identity.run_id),
                )
                .map_err(map_run_error)?;
            state
                .runs
                .lock()
                .await
                .sync_conversation_events(&identity.thread_id, &identity.run_id, now_ms())
                .map_err(|_| ApiError::unavailable())?;
            state.run_permits.lock().await.remove(&identity.run_id);
        }
        ModelToolLoopAction::ContinueWithToolResults { .. }
        | ModelToolLoopAction::AwaitingToolResults { .. }
        | ModelToolLoopAction::CancelPendingTools { .. }
        | ModelToolLoopAction::Cancelled { .. } => return Err(ApiError::conflict()),
    }
    Ok(())
}

async fn stop_for_decision(
    state: &AppState,
    identity: &RunIdentity,
    reason: &str,
) -> Result<(), ApiError> {
    append_event(
        state,
        identity,
        None,
        ConversationEventKind::Progress {
            code: format!("decision.{reason}.blocked"),
        },
        now_ms(),
    )
    .await?;
    let mut runs = state.runs.lock().await;
    let current = runs
        .load_latest(&identity.run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    runs.transition(
        &current,
        RunStatus::Failed,
        &format!("decision-blocked:{}:{reason}", identity.run_id),
    )
    .map_err(map_run_error)?;
    runs.sync_conversation_events(&identity.thread_id, &identity.run_id, now_ms())
        .map_err(|_| ApiError::unavailable())?;
    state.run_permits.lock().await.remove(&identity.run_id);
    Ok(())
}

async fn finish_run(
    state: &AppState,
    identity: &RunIdentity,
    completion: ChatCompletion,
    current: &vectora_engine::storage::sqlite_run::DurableRunLifecycleState,
) -> Result<(), ApiError> {
    let mut runs = state.runs.lock().await;
    let verifying = runs
        .transition(
            current,
            RunStatus::Verifying,
            &format!("verify-start:{}:{}", identity.run_id, now_ms()),
        )
        .map_err(map_run_error)?;
    let report = vectora_engine::harness::VerificationReport {
        contract_version: vectora_engine::harness::EVIDENCE_GATE_CONTRACT_VERSION,
        run_id: identity.run_id.clone(),
        evaluated_at_unix_ms: now_ms(),
        checks: vec![vectora_engine::harness::VerificationCheck {
            check_id: "provider_response_received".into(),
            outcome: vectora_engine::harness::VerificationOutcome::Passed,
            evidence: vec![],
        }],
    };
    let policy = EvidenceDispositionPolicy {
        contract_version: vectora_engine::harness::EVIDENCE_GATE_CONTRACT_VERSION,
        required_checks: vec!["provider_response_received".into()],
        require_evidence: false,
        failed_check: FailureDisposition::Blocked,
        inconclusive: EvidenceDisposition::Unverified,
    };
    runs.verify(
        &verifying.state,
        report,
        policy,
        &format!("verify-finish:{}", identity.run_id),
    )
    .map_err(map_run_error)?;
    let mut database = state.database.lock().await;
    let draft = ConversationEventDraft {
        contract_version: vectora_engine::harness::CONVERSATION_EVENT_CONTRACT_VERSION,
        event_id: format!("assistant-final:{}", identity.run_id),
        conversation_id: identity.thread_id.clone(),
        turn_id: Some(identity.turn_id.clone()),
        run_id: Some(identity.run_id.clone()),
        step_id: None,
        timestamp_ms: now_ms(),
        source: "engine.server".into(),
        kind: ConversationEventKind::MessageDelta {
            text: completion.content,
        },
    };
    database
        .append_conversation_event(&state.scope, draft)
        .map_err(|_| ApiError::unavailable())?;
    runs.sync_conversation_events(&identity.thread_id, &identity.run_id, now_ms())
        .map_err(|_| ApiError::unavailable())?;
    state.run_permits.lock().await.remove(&identity.run_id);
    state.metrics.clear(&identity.run_id);
    Ok(())
}

async fn append_event(
    state: &AppState,
    identity: &RunIdentity,
    step_id: Option<&str>,
    kind: ConversationEventKind,
    timestamp_ms: u64,
) -> Result<(), ApiError> {
    let event_id = format!(
        "server-event:{}:{}:{}:{}",
        identity.run_id,
        timestamp_ms,
        EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        event_slug(&kind)
    );
    append_event_with_id(state, identity, step_id, kind, timestamp_ms, event_id).await
}

async fn append_event_with_id(
    state: &AppState,
    identity: &RunIdentity,
    step_id: Option<&str>,
    kind: ConversationEventKind,
    timestamp_ms: u64,
    event_id: String,
) -> Result<(), ApiError> {
    state
        .database
        .lock()
        .await
        .append_conversation_event(
            &state.scope,
            ConversationEventDraft {
                contract_version: vectora_engine::harness::CONVERSATION_EVENT_CONTRACT_VERSION,
                event_id,
                conversation_id: identity.thread_id.clone(),
                turn_id: Some(identity.turn_id.clone()),
                run_id: Some(identity.run_id.clone()),
                step_id: step_id.map(str::to_owned),
                timestamp_ms,
                source: "engine.server".into(),
                kind,
            },
        )
        .map_err(|_| ApiError::unavailable())?;
    Ok(())
}

fn event_slug(kind: &ConversationEventKind) -> &'static str {
    match kind {
        ConversationEventKind::ToolCallRequested { .. } => "tool-requested",
        ConversationEventKind::ApprovalRequested { .. } => "approval-requested",
        ConversationEventKind::Progress { .. } => "progress",
        _ => "event",
    }
}

async fn get_run(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<RunSnapshot>, ApiError> {
    let latest = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(RunSnapshot {
        run_id,
        thread_id: latest.lifecycle.identity.thread_id,
        turn_id: latest.lifecycle.identity.turn_id,
        status: latest.lifecycle.status,
        sequence: latest.lifecycle.sequence,
        provider: latest.lifecycle.identity.provider,
        model: latest.lifecycle.identity.model,
    }))
}

async fn get_run_transcript(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let run = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(map_run_error)?
        .ok_or_else(ApiError::not_found)?;
    let metadata = load_run_request_value(&state, &run.lifecycle.identity).await?;
    Ok(Json(json!({"messages":metadata["transcript"]["messages"]})))
}

async fn load_run_request_value(
    state: &AppState,
    identity: &RunIdentity,
) -> Result<Value, ApiError> {
    let aggregate = format!("server_run:{}", identity.run_id);
    let mut cursor = 0;
    let mut latest = None;
    let database = state.database.lock().await;
    loop {
        let events = database
            .read(&state.scope, &aggregate, cursor, RUN_METADATA_PAGE_SIZE)
            .map_err(|_| ApiError::unavailable())?;
        if events.is_empty() {
            break;
        }
        for event in events {
            cursor = event.sequence;
            latest = Some(event.payload);
        }
    }
    latest.ok_or_else(ApiError::not_found)
}

async fn load_run_request(
    state: &AppState,
    identity: &RunIdentity,
) -> Result<ChatRequest, ApiError> {
    let value = load_run_request_value(state, identity).await?;
    let transcript = value.get("transcript").unwrap_or(&value["request"]);
    serde_json::from_value(transcript.clone()).map_err(|_| ApiError::unavailable())
}

fn same_run_input(existing: &Value, expected: &Value) -> bool {
    [
        "request",
        "provider",
        "model",
        "tools",
        "policy",
        "context",
        "delegation",
    ]
    .into_iter()
    .all(|field| existing.get(field) == expected.get(field))
}

async fn load_run_tools(
    state: &AppState,
    identity: &RunIdentity,
) -> Result<Vec<ToolContract>, ApiError> {
    serde_json::from_value(load_run_request_value(state, identity).await?["tools"].clone())
        .map_err(|_| ApiError::unavailable())
}

async fn save_pending_completion(
    state: &AppState,
    identity: &RunIdentity,
    completion: &ChatCompletion,
) -> Result<(), ApiError> {
    let mut value = load_run_request_value(state, identity).await?;
    value["pending_completion"] =
        serde_json::to_value(completion).map_err(|_| ApiError::unavailable())?;
    append_run_metadata(
        state,
        identity,
        value,
        "server_run_completion.v1",
        "completion",
    )
    .await?;
    let previous = load_run_request_value(state, identity).await?;
    if previous["pending_completion"].is_null() {
        return Err(ApiError::unavailable());
    }
    Ok(())
}

async fn append_run_metadata(
    state: &AppState,
    identity: &RunIdentity,
    payload: Value,
    event_type: &str,
    operation: &str,
) -> Result<(), ApiError> {
    let aggregate = format!("server_run:{}", identity.run_id);
    let events = state
        .database
        .lock()
        .await
        .read(&state.scope, &aggregate, 0, RUN_METADATA_PAGE_SIZE)
        .map_err(|_| ApiError::unavailable())?;
    let expected_version = events.last().map(|event| event.sequence).unwrap_or(0);
    let event_id = format!("run-{operation}:{}:{expected_version}", identity.run_id);
    state
        .database
        .lock()
        .await
        .append(EventDraft {
            scope: state.scope.clone(),
            aggregate,
            event_id: event_id.clone(),
            idempotency_key: event_id,
            event_type: event_type.into(),
            payload,
            expected_version,
        })
        .map_err(|_| ApiError::conflict())?;
    Ok(())
}

async fn append_tool_round_to_transcript(
    state: &AppState,
    identity: &RunIdentity,
    assistant_completion: &ChatCompletion,
    results: &[ToolResult],
) -> Result<ChatRequest, ApiError> {
    let mut metadata = load_run_request_value(state, identity).await?;
    let mut request = load_run_request(state, identity).await?;
    request.messages.push(vectora_engine::chat::Message {
        role: vectora_engine::chat::MessageRole::Assistant,
        content: vectora_engine::chat::MessageContent::Text(assistant_completion.content.clone()),
        tool_calls: assistant_completion.tool_calls.clone(),
        tool_call_id: None,
        name: None,
        is_error: false,
    });
    request
        .messages
        .extend(results.iter().map(ToolResult::to_chat_message));
    metadata["transcript"] = serde_json::to_value(&request).map_err(|_| ApiError::unavailable())?;
    metadata["pending_completion"] = Value::Null;
    append_run_metadata(
        state,
        identity,
        metadata,
        "server_run_transcript.v1",
        "transcript",
    )
    .await?;
    Ok(request)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateDelegation {
    limits: vectora_engine::delegation::DelegationLimits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyDelegation {
    operation_id: String,
    expected_sequence: u64,
    operation: DelegationOperation,
}

fn delegation_error(error: DelegationStoreError) -> ApiError {
    match error {
        DelegationStoreError::Ledger(_) => ApiError::unavailable(),
        DelegationStoreError::Invalid => ApiError::bad_request(),
        DelegationStoreError::Conflict | DelegationStoreError::Tree(_) => ApiError::conflict(),
    }
}

async fn get_delegation(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let checkpoint = state
        .delegations
        .lock()
        .await
        .load(&run_id)
        .map_err(delegation_error)?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(checkpoint))
}

async fn create_delegation(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
    Json(input): Json<CreateDelegation>,
) -> Result<impl IntoResponse, ApiError> {
    let limits = &input.limits;
    if limits.max_children_running == 0
        || limits.max_children_running > state.config.max_concurrent_runs
        || limits.max_depth > 8
        || limits.total_budget == 0
        || limits.total_budget > 1_000_000
    {
        return Err(ApiError::bad_request());
    }
    let operation_lock = run_lock(&state, &run_id).await;
    let _guard = operation_lock.lock().await;
    let lifecycle = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?
        .lifecycle;
    if !matches!(
        lifecycle.status,
        RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingProvider
            | RunStatus::ToolRunning
    ) {
        return Err(ApiError::conflict());
    }
    let tools = load_run_tools(&state, &lifecycle.identity).await?;
    let capabilities: std::collections::BTreeSet<_> =
        lifecycle.identity.capabilities.iter().collect();
    let allowed = tools
        .into_iter()
        .filter(|tool| capabilities.contains(&tool.required_capability))
        .map(|tool| tool.name)
        .collect();
    let checkpoint = state
        .delegations
        .lock()
        .await
        .create(&run_id, allowed, input.limits)
        .map_err(delegation_error)?;
    Ok(Json(checkpoint))
}

async fn apply_delegation(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
    Json(input): Json<ApplyDelegation>,
) -> Result<impl IntoResponse, ApiError> {
    let operation_lock = run_lock(&state, &run_id).await;
    let _guard = operation_lock.lock().await;
    let lifecycle = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?
        .lifecycle;
    if !matches!(
        lifecycle.status,
        RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingProvider
            | RunStatus::ToolRunning
    ) {
        return Err(ApiError::conflict());
    }
    if input.operation_id.starts_with("system:") {
        return Err(ApiError::bad_request());
    }
    // Executable child starts and finishes are owned by the server.
    if matches!(
        input.operation,
        DelegationOperation::Start { .. }
            | DelegationOperation::Finish { .. }
            | DelegationOperation::FinishWithCost { .. }
            | DelegationOperation::SettleCancelled { .. }
            | DelegationOperation::Charge { .. }
    ) || matches!(&input.operation, DelegationOperation::Cancel { child } if child == &run_id)
    {
        return Err(ApiError::bad_request());
    }
    let (checkpoint, output, fresh) = state
        .delegations
        .lock()
        .await
        .apply(
            &run_id,
            &input.operation_id,
            input.expected_sequence,
            input.operation,
        )
        .map_err(delegation_error)?;
    if fresh {
        append_event(
            &state,
            &lifecycle.identity,
            None,
            ConversationEventKind::Progress {
                code: "delegation.updated".into(),
            },
            now_ms(),
        )
        .await?;
    }
    Ok(Json(
        json!({"checkpoint":checkpoint,"output":output,"fresh":fresh}),
    ))
}

async fn run_events(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let latest = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let conversation = latest.lifecycle.identity.thread_id;
    let after_cursor =
        if let Some(event_id) = headers.get("last-event-id").and_then(|h| h.to_str().ok()) {
            Some(
                state
                    .database
                    .lock()
                    .await
                    .conversation_cursor_after_event(&state.scope, &conversation, event_id)
                    .map_err(|_| ApiError::conflict())?,
            )
        } else {
            None
        };
    let sse_state = state.clone();
    let run_id_for_stream = run_id.clone();
    let conversation_for_stream = conversation.clone();
    let event_stream = stream! {
        let mut cursor = after_cursor;
        loop {
            let page = match sse_state.database.lock().await.conversation_history_with_mode(&sse_state.scope, &conversation_for_stream, cursor.as_ref(), 1000, ConversationReadMode::Tolerant) {
                Ok(page) => page,
                Err(_) => { yield Ok::<Event, std::convert::Infallible>(Event::default().event("error").data("{\"code\":\"history_unavailable\"}")); break; }
            };
            for gap in &page.gaps { yield Ok(Event::default().event("gap").data(serde_json::to_string(gap).unwrap_or_else(|_| "{}".into()))); }
            let events = page.events;
            cursor = Some(page.next_cursor);
            for event in events.into_iter().filter(|event| event.run_id.as_deref() == Some(&run_id_for_stream)) {
                let payload = serde_json::to_string(&event).unwrap_or_default();
                yield Ok(Event::default().id(event.event_id.clone()).event(event_name(&event.kind)).data(payload));
            }
            let terminal = sse_state.runs.lock().await.load_latest(&run_id_for_stream).ok().flatten().is_some_and(|state| matches!(state.lifecycle.status, RunStatus::Completed | RunStatus::Degraded | RunStatus::Failed | RunStatus::Cancelled | RunStatus::RecoveryRequired));
            if terminal { break; }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    Ok(Sse::new(event_stream)
        .keep_alive(KeepAlive::default())
        .into_response())
}

fn event_name(kind: &ConversationEventKind) -> &'static str {
    match kind {
        ConversationEventKind::ToolCallRequested { .. } => "tool_call_requested",
        ConversationEventKind::RunStarted { .. } => "run_started",
        ConversationEventKind::Terminal { .. } => "terminal",
        ConversationEventKind::ApprovalRequested { .. } => "approval_requested",
        ConversationEventKind::MessageDelta { .. } => "message_delta",
        _ => "progress",
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolResultRequest {
    result: ToolResult,
}

async fn submit_tool_result(
    State(state): State<AppState>,
    AxumPath((run_id, call_id)): AxumPath<(String, String)>,
    Json(input): Json<ToolResultRequest>,
) -> Result<(StatusCode, Json<RunOperationResponse>), ApiError> {
    let operation_lock = run_lock(&state, &run_id).await;
    let _operation_guard = operation_lock.lock().await;
    let latest_run = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let identity = latest_run.lifecycle.identity.clone();
    if input.result.call_id != call_id
        || input.result.run_id != run_id
        || input.result.turn_id != identity.turn_id
    {
        return Err(ApiError::conflict());
    }
    let contract = load_run_tools(&state, &identity)
        .await?
        .into_iter()
        .find(|tool| tool.name == input.result.tool_name)
        .ok_or_else(ApiError::conflict)?;
    validate_tool_result_output(&contract, &input.result).map_err(|_| ApiError::bad_request())?;
    let saved_input = serde_json::to_value(&input.result).map_err(|_| ApiError::bad_request())?;
    let result_key = format!("tool-result:{}:{}", run_id, call_id);
    let database = state.database.lock().await;
    let previous = database
        .read(
            &state.scope,
            &format!("tool_result:{run_id}:{call_id}"),
            0,
            1,
        )
        .map_err(|_| ApiError::unavailable())?;
    let persisted = previous.first().cloned();
    if let Some(event) = &persisted
        && event.payload["result"] != saved_input
    {
        return Err(ApiError::conflict());
    }
    drop(database);
    let current = state
        .loops
        .lock()
        .await
        .load_latest(&run_id, &identity.turn_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let pending = current
        .loop_state
        .pending_results
        .iter()
        .find(|pending| pending.call_id == call_id)
        .cloned();
    let Some(pending) = pending else {
        if let Some(event) = persisted {
            let timestamp_ms = event.payload["timestamp_ms"]
                .as_u64()
                .ok_or_else(ApiError::unavailable)?;
            append_event_with_id(
                &state,
                &identity,
                Some(&format!("tool-{call_id}")),
                ConversationEventKind::ToolCallFinished {
                    step_id: format!("tool-{call_id}"),
                    tool_call_id: call_id.clone(),
                    succeeded: input.result.status
                        == vectora_engine::harness::ToolResultStatus::Succeeded,
                },
                timestamp_ms,
                format!("tool-result-finished:{run_id}:{call_id}"),
            )
            .await?;
            return Ok((
                StatusCode::ACCEPTED,
                Json(RunOperationResponse::accepted(run_id)),
            ));
        }
        return Err(ApiError::conflict());
    };
    if pending.tool_name != input.result.tool_name {
        return Err(ApiError::conflict());
    }
    if latest_run.lifecycle.status != RunStatus::ToolRunning {
        return Err(ApiError::conflict());
    }
    advance_tool_result(&current.loop_state, input.result.clone())
        .map_err(|_| ApiError::conflict())?;
    let mut database = state.database.lock().await;
    let result_timestamp = if let Some(event) = persisted {
        event.payload["timestamp_ms"]
            .as_u64()
            .ok_or_else(ApiError::unavailable)?
    } else {
        let timestamp_ms = now_ms();
        database
            .append(EventDraft {
                scope: state.scope.clone(),
                aggregate: format!("tool_result:{run_id}:{call_id}"),
                event_id: result_key.clone(),
                idempotency_key: result_key.clone(),
                event_type: "tool_result_submitted".into(),
                payload: json!({"result":saved_input,"timestamp_ms":timestamp_ms}),
                expected_version: 0,
            })
            .map_err(|_| ApiError::conflict())?;
        timestamp_ms
    };
    drop(database);
    let contract = load_run_tools(&state, &identity)
        .await?
        .into_iter()
        .find(|tool| tool.name == input.result.tool_name)
        .ok_or_else(ApiError::conflict)?;
    validate_tool_result_output(&contract, &input.result).map_err(|_| ApiError::bad_request())?;
    let operation = format!("tool-result-apply:{}:{}", run_id, call_id);
    let transition = state
        .loops
        .lock()
        .await
        .submit_tool_result(&current, input.result.clone(), &operation)
        .map_err(|_| ApiError::conflict())?;
    state
        .metrics
        .finish(&run_id, &format!("tool:{call_id}"), &state.metrics.tool);
    append_event_with_id(
        &state,
        &identity,
        Some(&format!("tool-{call_id}")),
        ConversationEventKind::ToolCallFinished {
            step_id: format!("tool-{call_id}"),
            tool_call_id: call_id.clone(),
            succeeded: input.result.status == vectora_engine::harness::ToolResultStatus::Succeeded,
        },
        result_timestamp,
        format!("tool-result-finished:{run_id}:{call_id}"),
    )
    .await?;
    match transition.action {
        ModelToolLoopAction::ContinueWithToolResults {
            assistant_completion,
            results,
            ..
        } => {
            let request =
                append_tool_round_to_transcript(&state, &identity, &assistant_completion, &results)
                    .await?;
            let provider_name = identity.provider.clone().ok_or_else(ApiError::conflict)?;
            let provider_cfg = state
                .config
                .providers
                .get(&provider_name)
                .ok_or_else(ApiError::conflict)?;
            let provider = state
                .provider_client(provider_cfg.client.clone())
                .map_err(|_| ApiError::unavailable())?;
            let tools = load_run_tools(&state, &identity).await?;
            let latest = state
                .runs
                .lock()
                .await
                .load_latest(&run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            let resumed = state
                .runs
                .lock()
                .await
                .transition(
                    &latest,
                    RunStatus::Running,
                    &format!("tool-results-ready:{}:{}", run_id, now_ms()),
                )
                .map_err(map_run_error)?;
            spawn_model_turn(
                &state,
                identity.clone(),
                request,
                tools,
                provider,
                resumed.state,
            )
            .await;
        }
        ModelToolLoopAction::RecoveryRequired { .. } => {
            let latest = state
                .runs
                .lock()
                .await
                .load_latest(&run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            let recovery = state
                .runs
                .lock()
                .await
                .transition(
                    &latest,
                    RunStatus::RecoveryRequired,
                    &format!("tool-effect-unknown:{run_id}:{call_id}"),
                )
                .map_err(map_run_error)?;
            state
                .runs
                .lock()
                .await
                .sync_conversation_events(&identity.thread_id, &run_id, now_ms())
                .map_err(|_| ApiError::unavailable())?;
            state.run_permits.lock().await.remove(&run_id);
            let _ = recovery;
        }
        ModelToolLoopAction::AwaitingToolResults { .. } => {}
        _ => return Err(ApiError::conflict()),
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(RunOperationResponse::accepted(run_id)),
    ))
}

async fn reconcile_tool_result(
    State(state): State<AppState>,
    AxumPath((run_id, call_id)): AxumPath<(String, String)>,
    Json(input): Json<ToolResultRequest>,
) -> Result<(StatusCode, Json<RunOperationResponse>), ApiError> {
    let operation_lock = run_lock(&state, &run_id).await;
    let _operation_guard = operation_lock.lock().await;
    let lifecycle = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if input.result.run_id != run_id
        || input.result.turn_id != lifecycle.lifecycle.identity.turn_id
        || input.result.call_id != call_id
        || input.result.effect_state == vectora_engine::harness::ToolEffectState::Unknown
    {
        return Err(ApiError::conflict());
    }
    let identity = lifecycle.lifecycle.identity.clone();
    let contract = load_run_tools(&state, &identity)
        .await?
        .into_iter()
        .find(|tool| tool.name == input.result.tool_name)
        .ok_or_else(ApiError::conflict)?;
    validate_tool_result_output(&contract, &input.result).map_err(|_| ApiError::bad_request())?;
    let reconciliation_key = format!("reconciliation:{run_id}:{call_id}");
    let result_value = serde_json::to_value(&input.result).map_err(|_| ApiError::bad_request())?;
    let previous = state
        .database
        .lock()
        .await
        .read(
            &state.scope,
            &format!("tool_reconciliation:{run_id}:{call_id}"),
            0,
            1,
        )
        .map_err(|_| ApiError::unavailable())?;
    if let Some(event) = previous.first()
        && event.payload["result"] != result_value
    {
        return Err(ApiError::conflict());
    }
    if lifecycle.lifecycle.status != RunStatus::RecoveryRequired {
        if !previous.is_empty() {
            return Ok((
                StatusCode::ACCEPTED,
                Json(RunOperationResponse::lifecycle(
                    run_id,
                    lifecycle.lifecycle.status,
                )),
            ));
        }
        return Err(ApiError::conflict());
    }
    let loop_state = state
        .loops
        .lock()
        .await
        .load_latest(&run_id, &identity.turn_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if loop_state.loop_state.phase != vectora_engine::harness::ModelToolLoopPhase::RecoveryRequired
    {
        if !previous.is_empty() {
            return Ok((
                StatusCode::ACCEPTED,
                Json(RunOperationResponse::lifecycle(
                    run_id,
                    lifecycle.lifecycle.status,
                )),
            ));
        }
        return Err(ApiError::conflict());
    }
    let preflight = vectora_engine::harness::reconcile_tool_result(
        &loop_state.loop_state,
        input.result.clone(),
    )
    .map_err(|_| ApiError::conflict())?;
    let permit = if matches!(
        preflight.action,
        ModelToolLoopAction::ContinueWithToolResults { .. }
    ) {
        Some(state.gate.clone().try_acquire_owned().map_err(|_| {
            ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "capacity_exceeded",
                "run capacity is full",
            )
        })?)
    } else {
        None
    };
    let timestamp_ms = if let Some(event) = previous.first() {
        event.payload["timestamp_ms"]
            .as_u64()
            .ok_or_else(ApiError::unavailable)?
    } else {
        let timestamp_ms = now_ms();
        state
            .database
            .lock()
            .await
            .append(EventDraft {
                scope: state.scope.clone(),
                aggregate: format!("tool_reconciliation:{run_id}:{call_id}"),
                event_id: reconciliation_key.clone(),
                idempotency_key: reconciliation_key.clone(),
                event_type: "tool_result_reconciled".into(),
                payload: json!({"result":result_value,"timestamp_ms":timestamp_ms}),
                expected_version: 0,
            })
            .map_err(|_| ApiError::conflict())?;
        timestamp_ms
    };
    let reconciled = state
        .loops
        .lock()
        .await
        .reconcile_tool_result(&loop_state, input.result.clone(), &reconciliation_key)
        .map_err(|_| ApiError::conflict())?;
    append_event_with_id(
        &state,
        &identity,
        Some(&format!("tool-{call_id}")),
        ConversationEventKind::ToolCallFinished {
            step_id: format!("tool-{call_id}"),
            tool_call_id: call_id.clone(),
            succeeded: input.result.status == vectora_engine::harness::ToolResultStatus::Succeeded,
        },
        timestamp_ms,
        format!("tool-reconciliation-finished:{run_id}:{call_id}"),
    )
    .await?;
    match reconciled.action {
        ModelToolLoopAction::ContinueWithToolResults {
            assistant_completion,
            results,
            ..
        } => {
            let request =
                append_tool_round_to_transcript(&state, &identity, &assistant_completion, &results)
                    .await?;
            let provider_name = identity.provider.clone().ok_or_else(ApiError::conflict)?;
            let provider_config = state
                .config
                .providers
                .get(&provider_name)
                .ok_or_else(ApiError::conflict)?;
            let provider = state
                .provider_client(provider_config.client.clone())
                .map_err(|_| ApiError::unavailable())?;
            let tools = load_run_tools(&state, &identity).await?;
            let running = state
                .runs
                .lock()
                .await
                .transition(
                    &lifecycle,
                    RunStatus::Running,
                    &format!("reconciled:{}:{}", run_id, call_id),
                )
                .map_err(map_run_error)?;
            if let Some(permit) = permit {
                state
                    .run_permits
                    .lock()
                    .await
                    .insert(run_id.clone(), permit);
            }
            spawn_model_turn(
                &state,
                identity.clone(),
                request,
                tools,
                provider,
                running.state,
            )
            .await;
        }
        ModelToolLoopAction::RecoveryRequired { .. } => {}
        ModelToolLoopAction::Cancelled { .. } => {
            let latest = state
                .runs
                .lock()
                .await
                .load_latest(&run_id)
                .map_err(|_| ApiError::unavailable())?
                .ok_or_else(ApiError::not_found)?;
            state
                .runs
                .lock()
                .await
                .transition(
                    &latest,
                    RunStatus::Cancelled,
                    &format!("reconciled-cancel:{}:{}", run_id, call_id),
                )
                .map_err(map_run_error)?;
            state.run_permits.lock().await.remove(&run_id);
        }
        _ => return Err(ApiError::conflict()),
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(RunOperationResponse::accepted(run_id)),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalInput {
    approval_id: String,
    approved: bool,
    grant: Option<ApprovalGrant>,
}

async fn resolve_approval(
    State(state): State<AppState>,
    AxumPath((run_id, approval_id)): AxumPath<(String, String)>,
    Json(input): Json<ApprovalInput>,
) -> Result<(StatusCode, Json<RunOperationResponse>), ApiError> {
    let operation_lock = run_lock(&state, &run_id).await;
    let operation_guard = operation_lock.lock().await;
    let identity = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?
        .lifecycle
        .identity;
    if input.approval_id != approval_id {
        return Err(ApiError::conflict());
    }
    let current_run = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let current_policy = state
        .policies
        .lock()
        .await
        .load_latest(&run_id, &identity.turn_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if current_run.lifecycle.status == RunStatus::Cancelled {
        let history = state
            .database
            .lock()
            .await
            .conversation_history(&state.scope, &identity.thread_id, None, 1000)
            .map_err(|_| ApiError::unavailable())?;
        let prior_denial = history.events.iter().any(|event| {
            event.run_id.as_deref() == Some(run_id.as_str())
                && matches!(
                    &event.kind,
                    ConversationEventKind::ApprovalResolved {
                        approval_id: prior_id,
                        approved: false
                    } if prior_id == &approval_id
                )
        });
        if prior_denial && !input.approved {
            return Ok((
                StatusCode::ACCEPTED,
                Json(RunOperationResponse::lifecycle(
                    run_id,
                    RunStatus::Cancelled,
                )),
            ));
        }
        return Err(ApiError::conflict());
    }
    if let Some(existing_grant) = current_policy
        .approval_grants
        .iter()
        .find(|grant| grant.binding_digest == approval_id)
    {
        if !input.approved || input.grant.as_ref() != Some(existing_grant) {
            return Err(ApiError::conflict());
        }
        if current_run.lifecycle.status != RunStatus::WaitingApproval {
            return Ok((
                StatusCode::ACCEPTED,
                Json(RunOperationResponse::lifecycle(
                    run_id,
                    current_run.lifecycle.status,
                )),
            ));
        }
    }
    if current_run.lifecycle.status != RunStatus::WaitingApproval {
        return Err(ApiError::conflict());
    }
    let request = current_policy
        .approval_requests
        .iter()
        .find(|request| request.binding_digest == approval_id)
        .cloned()
        .ok_or_else(ApiError::conflict)?;
    if !input.approved {
        state.metrics.finish(
            &run_id,
            &format!("approval:{approval_id}"),
            &state.metrics.approval,
        );
        let cancelled = state
            .runs
            .lock()
            .await
            .transition(
                &current_run,
                RunStatus::Cancelled,
                &format!("approval-denied:{}:{}", run_id, approval_id),
            )
            .map_err(map_run_error)?;
        append_event(
            &state,
            &identity,
            Some(&request.call_id),
            ConversationEventKind::ApprovalResolved {
                approval_id,
                approved: false,
            },
            now_ms(),
        )
        .await?;
        state
            .runs
            .lock()
            .await
            .sync_conversation_events(&identity.thread_id, &run_id, now_ms())
            .map_err(|_| ApiError::unavailable())?;
        state.run_permits.lock().await.remove(&run_id);
        return Ok((
            StatusCode::ACCEPTED,
            Json(RunOperationResponse::lifecycle(
                run_id,
                cancelled.state.lifecycle.status,
            )),
        ));
    }
    let grant = input.grant.ok_or_else(ApiError::bad_request)?;
    if grant.binding_digest != request.binding_digest
        || request.run_id != run_id
        || request.turn_id != identity.turn_id
        || request.scope_id != identity.scope_id
    {
        return Err(ApiError::conflict());
    }
    let saved = state
        .policies
        .lock()
        .await
        .record_approval(
            &current_policy,
            &request,
            grant,
            &format!("approval:{}:{}", run_id, approval_id),
            now_ms(),
        )
        .map_err(|_| ApiError::conflict())?;
    state.metrics.finish(
        &run_id,
        &format!("approval:{approval_id}"),
        &state.metrics.approval,
    );
    let request_doc = load_run_request_value(&state, &identity).await?;
    let completion: ChatCompletion =
        serde_json::from_value(request_doc["pending_completion"].clone())
            .map_err(|_| ApiError::conflict())?;
    let tools = load_run_tools(&state, &identity).await?;
    let _ = saved;
    append_event(
        &state,
        &identity,
        Some(&request.call_id),
        ConversationEventKind::ApprovalResolved {
            approval_id,
            approved: true,
        },
        now_ms(),
    )
    .await?;
    drop(operation_guard);
    if process_completion(state.clone(), identity.clone(), completion, tools)
        .await
        .is_err()
    {
        mark_recovery_required(&state, &identity).await;
        return Err(ApiError::unavailable());
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(RunOperationResponse::accepted(run_id)),
    ))
}

async fn cancel_run(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let operation_lock = run_lock(&state, &run_id).await;
    let _operation_guard = operation_lock.lock().await;
    let identity = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?
        .lifecycle
        .identity;
    let current = state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if matches!(
        current.lifecycle.status,
        RunStatus::Cancelled | RunStatus::RecoveryRequired
    ) {
        return Ok((
            StatusCode::ACCEPTED,
            Json(RunOperationResponse::cancellation(
                run_id,
                current.lifecycle.status,
            )),
        ));
    }
    {
        let mut store = state.delegations.lock().await;
        if let Some(checkpoint) = store.load(&run_id).map_err(delegation_error)? {
            store
                .apply(
                    &run_id,
                    "system:cancel",
                    checkpoint.sequence,
                    DelegationOperation::Cancel {
                        child: run_id.clone(),
                    },
                )
                .map_err(delegation_error)?;
        }
    }
    let loop_state = state
        .loops
        .lock()
        .await
        .load_latest(&run_id, &identity.turn_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let _ = state
        .loops
        .lock()
        .await
        .cancel(&loop_state, &format!("cancel-loop:{}:{}", run_id, now_ms()))
        .map_err(|_| ApiError::conflict())?;
    let task = state.run_tasks.lock().await.remove(&run_id);
    if let Some(task) = task {
        task.abort();
    }
    let next_status = if matches!(
        current.lifecycle.status,
        RunStatus::Planned | RunStatus::WaitingApproval
    ) {
        RunStatus::Cancelled
    } else {
        RunStatus::RecoveryRequired
    };
    let transitioned = state
        .runs
        .lock()
        .await
        .transition(
            &current,
            next_status,
            &format!("cancel:{}:{}", run_id, now_ms()),
        )
        .map_err(map_run_error)?;
    state
        .runs
        .lock()
        .await
        .sync_conversation_events(&identity.thread_id, &run_id, now_ms())
        .map_err(|_| ApiError::unavailable())?;
    if next_status == RunStatus::RecoveryRequired {
        state.metrics.recoveries.fetch_add(1, Ordering::Relaxed);
    }
    state.run_permits.lock().await.remove(&run_id);
    state.metrics.clear(&run_id);
    Ok((
        StatusCode::ACCEPTED,
        Json(RunOperationResponse::cancellation(
            run_id,
            transitioned.state.lifecycle.status,
        )),
    ))
}

async fn run_lock(state: &AppState, run_id: &str) -> Arc<Mutex<()>> {
    let mut locks = state.run_locks.lock().await;
    locks
        .entry(run_id.to_owned())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn map_run_error(error: vectora_engine::storage::sqlite_run::SqliteRunStoreError) -> ApiError {
    if matches!(
        error,
        vectora_engine::storage::sqlite_run::SqliteRunStoreError::Ledger(
            LedgerError::IdempotencyConflict | LedgerError::VersionConflict
        )
    ) {
        ApiError::conflict()
    } else {
        ApiError::bad_request()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn request_id() -> String {
    format!(
        "req-{}-{}",
        now_ms(),
        REQUEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, http::Request};
    use tower::ServiceExt;

    fn config(label: &str) -> ServerConfig {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        ServerConfig {
            version: CONFIG_VERSION,
            scope_id: SERVICE_SCOPE.into(),
            bind: "127.0.0.1:0".parse().unwrap(),
            sqlite_path: std::env::temp_dir().join(format!(
                "engine-server-{label}-{}-{nonce}.sqlite3",
                std::process::id()
            )),
            service_token: Some("test-service-token".into()),
            services: None,
            decisions: None,
            workspace_root: None,
            workspace_writes: false,
            workspace_executables: BTreeSet::new(),
            service_token_file: None,
            trusted_skill_sources: BTreeSet::new(),
            trusted_skill_signers: BTreeMap::new(),
            context_budgets: BTreeMap::new(),
            resource_policy: None,
            tool_owners: BTreeMap::new(),
            trusted_tools: vec![vectora_engine::harness::RegisteredTool {
                owner: "test.echo".into(),
                contract: serde_json::from_value(tool_contract("read_only")).unwrap(),
                resource: vectora_engine::harness::ResourceRule::Unrestricted,
            }],
            minimum_approval_mode: ApprovalMode::RequireAllEffects,
            providers: BTreeMap::from([(
                "local".into(),
                ProviderConfig {
                    models: vec!["test-model".into()],
                    client: ProviderClientConfig::Native(
                        json!({"provider":"ollama","base_url":"http://127.0.0.1:11434/api"}),
                    ),
                },
            )]),
            max_body_bytes: 4096,
            max_concurrent_runs: 2,
            max_tool_calls_per_turn: 4,
            provider_timeout_secs: 2,
            observe_provider_stream: false,
            readiness_probes: BTreeMap::new(),
        }
    }

    async fn protected_json(app: &Router, path: &str) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 65536).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    #[test]
    fn operational_probes_reject_unsafe_urls_and_limits() {
        for (url, timeout_ms) in [
            ("file:///etc/passwd", 500),
            ("http://user:pass@localhost/health", 500),
            ("http://localhost/health?token=value", 500),
            ("http://localhost/health", 0),
        ] {
            let mut cfg = config("invalid-probe");
            cfg.readiness_probes.insert(
                "probe".into(),
                ReadinessProbe {
                    url: url.into(),
                    timeout_ms,
                    required: true,
                },
            );
            assert!(cfg.validate().is_err());
        }
    }

    #[tokio::test]
    async fn operational_readiness_distinguishes_required_and_optional_dependencies() {
        let mock =
            Router::new().route("/health", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/health", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        for required in [false, true] {
            let mut cfg = config("readiness-probe");
            let path = cfg.sqlite_path.clone();
            cfg.readiness_probes.insert(
                "dependency".into(),
                ReadinessProbe {
                    url: url.clone(),
                    timeout_ms: 500,
                    required,
                },
            );
            let app = build_router(cfg).unwrap();
            let live = app
                .clone()
                .oneshot(Request::get("/health/live").body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(live.status(), StatusCode::NO_CONTENT);
            let ready = app
                .clone()
                .oneshot(Request::get("/health/ready").body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(
                ready.status(),
                if required {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::NO_CONTENT
                }
            );
            let (status, body) = protected_json(&app, "/v1/operations/dependencies").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["dependencies"]["dependency"]["ready"], false);
            assert_eq!(body["required_dependencies_ready"], !required);
            assert!(!body.to_string().contains(&url));
            drop(app);
            let _ = std::fs::remove_file(path);
        }
        task.abort();
    }

    #[tokio::test]
    async fn operational_stream_measures_first_output_and_records_model_without_content() {
        let mock = Router::new().route("/v1/chat/completions", post(|| async {
            ([(header::CONTENT_TYPE, "text/event-stream")],
            format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices":[{"delta":{"content":"hello"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1,"total_tokens":3}})))        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let mut cfg = config("operations-stream");
        let path = cfg.sqlite_path.clone();
        cfg.observe_provider_stream = true;
        cfg.providers.get_mut("local").unwrap().client =
            ProviderClientConfig::OpenAiCompatible(json!({"base_url":url}));
        let app = build_router(cfg).unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body("operations-stream", "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, "operations-stream", RunStatus::Completed).await;
        let (_, metrics) = protected_json(&app, "/v1/operations/status").await;
        assert_eq!(metrics["provider_first_output"]["count"], 1);
        assert_eq!(metrics["input_tokens"], 2);
        assert_eq!(metrics["output_tokens"], 1);
        let (_, details) = protected_json(&app, "/v1/runs/operations-stream/operations").await;
        assert_eq!(details["configured_model"], "test-model");
        assert_eq!(details["model_selections"].as_array().unwrap().len(), 1);
        assert!(!details.to_string().contains("run this"));
        assert!(!details.to_string().contains("hello"));
        task.abort();
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn operational_scope_cannot_read_another_tenants_run() {
        let mut a = config("scope-a");
        let path = a.sqlite_path.clone();
        a.scope_id = "tenant-a".into();
        let mut b = config("scope-b");
        b.sqlite_path = path.clone();
        b.scope_id = "tenant-b".into();
        let app_a = build_router_with_completions(a, vec![test_completion(None)]).unwrap();
        let app_b = build_router_with_completions(b, vec![]).unwrap();
        let mut body = create_body("tenant-run", "read_only");
        body["identity"]["scope_id"] = json!("tenant-a");
        let response = app_a
            .clone()
            .oneshot(authorized_json_request("POST", "/v1/runs", body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app_a, "tenant-run", RunStatus::Completed).await;
        let (status, _) = protected_json(&app_b, "/v1/runs/tenant-run/operations").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        drop((app_a, app_b));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn services_sync_routes_enforce_auth_and_conditional_writes() {
        let mut config = config("services-sync");
        let path = config.sqlite_path.clone();
        config.services = Some(ServicesConfig {
            base_url: "http://127.0.0.1:1".into(),
            token_file: PathBuf::from("unused-test-token"),
            account_id: "account".into(),
            library_directory: PathBuf::from("unused-test-library"),
            timeout_secs: 1,
        });
        let app = build_router(config).unwrap();
        let unauthorized = app
            .clone()
            .oneshot(
                Request::get("/v1/services/sync")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let write = |expected: Option<&str>, payload: Option<&str>| {
            authorized_json_request(
                "PUT",
                "/v1/services/sync/skills/test",
                json!({"expected_digest": expected, "payload_base64": payload}),
            )
        };
        assert_eq!(
            app.clone()
                .oneshot(write(None, Some("aGVsbG8=")))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.clone()
                .oneshot(write(None, Some("d29ybGQ=")))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "GET",
                "/v1/services/sync",
                json!(null),
            ))
            .await
            .unwrap();
        let rows: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        let digest = rows[0]["digest"].as_str().unwrap();
        assert_eq!(
            app.clone()
                .oneshot(write(Some(digest), None))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.clone()
                .oneshot(write(None, Some("!")))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn skill_routes_validate_origin_and_capture_before_run() {
        use vectora_engine::skill_store::{InstalledSkill, SkillOrigin};
        use vectora_engine::skills::{PackageKind, SKILL_CONTRACT_VERSION, SkillPackage};
        let mut config = config("skills");
        config.trusted_skill_sources.insert("local".into());
        let app = build_router_with_completions(config, vec![]).unwrap();
        let mut package = SkillPackage {
            contract_version: SKILL_CONTRACT_VERSION,
            name: "review".into(),
            description: None,
            version: "1.0.0".into(),
            kind: PackageKind::Skill,
            instructions: "Review changes".into(),
            dependencies: BTreeMap::new(),
            integrity: String::new(),
        };
        package.integrity = package.content_digest();
        let mut entry = InstalledSkill {
            package,
            origin: SkillOrigin {
                source: "unknown".into(),
                revision: "r1".into(),
                signature: None,
            },
        };
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/skills",
                json!([entry]),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        entry.origin.source = "local".into();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/skills",
                json!([entry]),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/skill-snapshots/run-skill",
                json!({"selected":["review"]}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body("run-skill", "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn session_turns_survive_server_restart_and_reject_competing_writers() {
        let config = config("session-restart");
        let app = build_router_with_completions(config.clone(), vec![]).unwrap();
        let create = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/sessions",
                json!({"session_id":"shared","title":""}),
            ))
            .await
            .unwrap();
        assert_eq!(create.status(), StatusCode::OK);
        let start = json!({"expected_version":1,"idempotency_key":"start-r",
            "entry":{"type":"turn_started","run_id":"r","message":{"role":"user","content":"hello"}}});
        for _ in 0..2 {
            let response = app
                .clone()
                .oneshot(authorized_json_request(
                    "POST",
                    "/v1/sessions/shared/entries",
                    start.clone(),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
        let competing = json!({"expected_version":2,"idempotency_key":"start-other",
            "entry":{"type":"turn_started","run_id":"other","message":{"role":"user","content":"interrupt"}}});
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/sessions/shared/entries",
                competing,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        drop(app);
        let app = build_router_with_completions(config.clone(), vec![]).unwrap();
        let finish = json!({"expected_version":2,"idempotency_key":"finish-r",
            "entry":{"type":"turn_finished","run_id":"r","messages":[{"role":"assistant","content":"done"}],"outcome":"completed"}});
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/sessions/shared/entries",
                finish,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app
            .oneshot(authorized_json_request(
                "GET",
                "/v1/sessions/shared/entries",
                Value::Null,
            ))
            .await
            .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 16384).await.unwrap()).unwrap();
        assert_eq!(body.as_array().unwrap().len(), 3);
        assert_eq!(body[1]["entry"]["run_id"], "r");
        assert_eq!(body[2]["entry"]["messages"][0]["content"], "done");
        let _ = std::fs::remove_file(config.sqlite_path);
    }

    #[tokio::test]
    async fn session_routes_reject_stale_versions_and_replay_idempotently() {
        let app = build_router_with_completions(config("sessions"), vec![]).unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/sessions",
                json!({"session_id":"s","title":"Session"}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let input = json!({"expected_version":1,"idempotency_key":"m",
            "entry":{"type":"messages","run_id":null,"messages":[{"role":"user","content":"hello"}]}});
        for _ in 0..2 {
            let response = app
                .clone()
                .oneshot(authorized_json_request(
                    "POST",
                    "/v1/sessions/s/entries",
                    input.clone(),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
        let mut conflicting = input;
        conflicting["idempotency_key"] = json!("other");
        let response = app
            .oneshot(authorized_json_request(
                "POST",
                "/v1/sessions/s/entries",
                conflicting,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[cfg(unix)]
    #[test]
    fn token_file_rejects_special_files_and_oversized_content() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("engine-token-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("token");
        std::fs::write(&path, "valid\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_service_token(&path).as_deref(), Some("valid"));
        let link = dir.join("link");
        symlink("token", &link).unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(read_service_token(&link).as_deref(), Some("valid"));
        #[cfg(not(target_os = "linux"))]
        assert!(read_service_token(&link).is_none());
        let escape = dir.join("escape");
        symlink("../outside", &escape).unwrap();
        assert!(read_service_token(&escape).is_none());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_service_token(&path).is_none());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&path, "x".repeat(MAX_TOKEN_BYTES + 3)).unwrap();
        assert!(read_service_token(&path).is_none());
        // rustix does not expose mkfifoat on Apple platforms.
        #[cfg(not(target_vendor = "apple"))]
        {
            let fifo = dir.join("fifo");
            rustix::fs::mkfifoat(
                rustix::fs::CWD,
                &fifo,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            )
            .unwrap();
            assert!(read_service_token(&fifo).is_none());
        }
        assert!(read_service_token(&dir).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn service_token_file_rotates_without_restart() {
        let mut config = config("rotation");
        let token_file = config.sqlite_path.with_extension("token");
        std::fs::write(&token_file, "test-service-token\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        config.service_token = None;
        config.service_token_file = Some(token_file.clone());
        let app = build_router_with_completions(config, vec![]).unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "GET",
                "/v1/operations/status",
                Value::Null,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        std::fs::write(&token_file, "new-token").unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "GET",
                "/v1/operations/status",
                Value::Null,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = app
            .oneshot(
                Request::get("/v1/operations/status")
                    .header(header::AUTHORIZATION, "Bearer new-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        std::fs::remove_file(token_file).unwrap();
    }

    fn test_completion(tool_call: Option<(&str, &str, &str)>) -> ChatCompletion {
        let tool_calls = tool_call
            .map(|(call_id, name, arguments)| {
                vec![vectora_engine::chat::ToolCall {
                    id: call_id.into(),
                    name: name.into(),
                    arguments: vectora_engine::chat::ToolArguments::from_json(arguments),
                }]
            })
            .unwrap_or_default();
        ChatCompletion {
            contract_version: CHAT_CONTRACT_VERSION,
            id: Some("mock-completion".into()),
            selected_model_id: None,
            content: "test answer".into(),
            reasoning: None,
            finish_reason: Some(if tool_calls.is_empty() {
                vectora_engine::chat::FinishReason::Stop
            } else {
                vectora_engine::chat::FinishReason::ToolCalls
            }),
            tool_calls,
            usage: None,
            media_decisions: vec![],
        }
    }

    fn tool_contract(effect: &str) -> Value {
        json!({
            "contract_version": vectora_engine::harness::TOOL_CONTRACT_VERSION,
            "schema_version": "test.v1",
            "name": "echo",
            "description": "Returns its input",
            "input_schema": {
                "type":"object",
                "properties":{"value":{"type":"string"}},
                "required":["value"],
                "additionalProperties":false
            },
            "output_schema": {
                "type":"array",
                "minItems":1,
                "items":{
                    "type":"object",
                    "required":["type","text"],
                    "properties":{"type":{"const":"text"},"text":{"type":"string"}},
                    "additionalProperties":false
                }
            },
            "required_capability":"test.echo",
            "timeout_ms":1000,
            "effect":effect,
            "idempotency":"idempotent"
        })
    }

    fn config_with_effect(label: &str, effect: &str) -> ServerConfig {
        let mut config = config(label);
        config.trusted_tools[0].contract = serde_json::from_value(tool_contract(effect)).unwrap();
        if effect == "external_effect" {
            config.minimum_approval_mode = ApprovalMode::CapabilityOnly;
        }
        config
    }

    #[tokio::test]
    async fn rejects_unregistered_contracts_and_weaker_approval_modes() {
        let config = config("trusted-tools");
        let (policy, _) = trusted_tool_policy(&config);
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(config, vec![]).unwrap();
        let mut changed = create_body("changed", "read_only");
        changed["tools"][0]["timeout_ms"] = json!(9999);
        let mut unknown = create_body("unknown", "read_only");
        unknown["tools"][0]["name"] = json!("unknown");
        let mut weak = create_body("weak", "read_only");
        weak["policy"] = json!({"digest":policy.digest(),"revision":policy.revision,"approval_mode":"capability_only"});
        for body in [changed, unknown, weak] {
            let response = app
                .clone()
                .oneshot(authorized_json_request("POST", "/v1/runs", body))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    fn create_body(run_id: &str, effect: &str) -> Value {
        let turn_id = format!("turn-{run_id}");
        json!({
            "identity": {
                "contract_version": RUN_CONTRACT_VERSION,
                "run_id": run_id,
                "idempotency_key": turn_id,
                "thread_id": format!("thread-{run_id}"),
                "turn_id": turn_id,
                "actor_id": "test-actor",
                "scope_id": SERVICE_SCOPE,
                "capabilities": ["test.echo"]
            },
            "request": {
                "contract_version": CHAT_CONTRACT_VERSION,
                "model": "test-model",
                "messages": [{"role":"user","content":"run this"}]
            },
            "provider": "local",
            "model": "test-model",
            "tools": [tool_contract(effect)]
        })
    }

    fn authorized_json_request(method: &str, path: &str, body: Value) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, "Bearer test-service-token")
            .header(header::CONTENT_TYPE, "application/json");
        if path == "/v1/runs"
            && let Some(key) = body["identity"]["idempotency_key"].as_str()
        {
            builder = builder.header("idempotency-key", key);
        }
        builder.body(Body::from(body.to_string())).unwrap()
    }

    async fn wait_for_status(app: &Router, run_id: &str, expected: RunStatus) {
        let expected = serde_json::to_value(expected).unwrap();
        for _ in 0..200 {
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/v1/runs/{run_id}"))
                        .header(header::AUTHORIZATION, "Bearer test-service-token")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            if response.status() == StatusCode::OK {
                let snapshot: Value =
                    serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
                        .unwrap();
                if snapshot["status"] == expected {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("run {run_id} did not reach {expected}");
    }

    fn tool_result_body(run_id: &str, turn_id: &str, text: Option<&str>) -> Value {
        let parts = text
            .map(|text| json!([{"type":"text","text":text}]))
            .unwrap_or_else(|| json!([]));
        json!({
            "result": {
                "contract_version": vectora_engine::harness::TOOL_RESULT_CONTRACT_VERSION,
                "run_id": run_id,
                "turn_id": turn_id,
                "call_id": "call-1",
                "tool_name": "echo",
                "status": "succeeded",
                "effect_state": "not_applicable",
                "parts": parts
            }
        })
    }

    fn read_approval_id(path: &Path, run_id: &str, thread_id: &str) -> String {
        let ledger = SqliteLedger::open_persistent(path).unwrap();
        ledger
            .conversation_history(SERVICE_SCOPE, thread_id, None, 1000)
            .unwrap()
            .events
            .into_iter()
            .find_map(|event| {
                (event.run_id.as_deref() == Some(run_id))
                    .then_some(event.kind)
                    .and_then(|kind| match kind {
                        ConversationEventKind::ApprovalRequested { approval_id } => {
                            Some(approval_id)
                        }
                        _ => None,
                    })
            })
            .expect("approval request event should be persisted")
    }

    #[tokio::test]
    async fn decision_runtime_enforces_risk_and_persists_consumption() {
        use std::sync::atomic::AtomicUsize;
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let mock = Router::new().route("/v1/systemone", post(move |Json(body): Json<Value>| {
            let count = count.clone();
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                assert_eq!(body["questions"]["decision"]["type"], "score");
                Json(json!({"answers":{"decision":{"score":3,"confidence":0.95,
                    "probabilities":[0.0,0.0,0.05,0.95],"legend":["low","medium","high","critical"]}}}))
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let mut cfg = config("decision-risk");
        let path = cfg.sqlite_path.clone();
        cfg.decisions = Some(json!({
            "providers":{"local":{"remote":false,"client":{"protocol":"laya","settings":{"base_url":url}}}},
            "rules":{"tool_risk":{"provider":"local","mode":"enforced","min_confidence":0.7,
                "timeout_ms":2000,"allow_remote":false,"on_failure":"require_human"}}
        }));
        let app = build_router_with_completions(
            cfg,
            vec![test_completion(Some((
                "call-risk",
                "echo",
                r#"{"value":"hello"}"#,
            )))],
        )
        .unwrap();
        let unauth = app
            .clone()
            .oneshot(
                Request::post("/v1/decisions/evaluate")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body("decision-risk", "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, "decision-risk", RunStatus::Failed).await;
        let response = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/decision-risk/decisions")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let history: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(
            history["evaluations"][0]["evaluation"]["audit"]["status"],
            "enforced_recommendation"
        );
        assert_eq!(history["consumption"][0]["disposition"], "blocked");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        task.abort();
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn decision_retry_requires_enforced_permission_and_retries_once() {
        use vectora_engine::chat::ChatError;
        let mock = Router::new().route(
            "/v1/systemone",
            post(|| async { Json(json!({"answers":{"decision":{"noul":0.95}}})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        for (mode, expected) in [
            ("enforced", RunStatus::Completed),
            ("advisory", RunStatus::RecoveryRequired),
        ] {
            let mut cfg = config(mode);
            let path = cfg.sqlite_path.clone();
            cfg.decisions = Some(json!({
                "providers":{"local":{"remote":false,"client":{"protocol":"laya","settings":{"base_url":url}}}},
                "rules":{"retry_disposition":{"provider":"local","mode":mode,"min_confidence":0.7,
                    "timeout_ms":2000,"on_failure":"require_human"}}
            }));
            let replies = VecDeque::from([Err(ChatError::Connection), Ok(test_completion(None))]);
            let app = build_router_inner(cfg, Some(Arc::new(Mutex::new(replies)))).unwrap();
            let run = format!("retry-{mode}");
            let response = app
                .clone()
                .oneshot(authorized_json_request(
                    "POST",
                    "/v1/runs",
                    create_body(&run, "read_only"),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            wait_for_status(&app, &run, expected).await;
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/v1/runs/{run}/decisions"))
                        .header(header::AUTHORIZATION, "Bearer test-service-token")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let history: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
            assert_eq!(
                history["consumption"][0]["disposition"],
                if mode == "enforced" {
                    "retried"
                } else {
                    "not_retried"
                }
            );
            drop(app);
            let _ = std::fs::remove_file(path);
        }
        task.abort();
    }

    #[tokio::test]
    async fn decision_routing_is_allowlisted_and_replayed() {
        use std::sync::atomic::AtomicUsize;
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let mock = Router::new().route(
            "/v1/systemone",
            post(move |Json(body): Json<Value>| {
                let count = count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    let choices = body["questions"]["decision"]["criteria"]
                        .as_object()
                        .unwrap();
                    assert_eq!(choices.len(), 1);
                    Json(
                        json!({"answers":{"decision":{"choice":"candidate_0","confidence":0.95,
                    "probabilities":{"candidate_0":1.0}}}}),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let mut cfg = config("decision-route");
        let path = cfg.sqlite_path.clone();
        cfg.decisions = Some(json!({
            "providers":{"local":{"remote":false,"client":{"protocol":"laya","settings":{"base_url":url}}}},
            "rules":{"task_routing":{"provider":"local","mode":"enforced","min_confidence":0.7,
                "timeout_ms":2000,"on_failure":"require_human"}}
        }));
        let app = build_router_with_completions(cfg, vec![test_completion(None)]).unwrap();
        let mut body = create_body("decision-route", "read_only");
        body["route_with_decision"] = json!(true);
        for _ in 0..2 {
            let response = app
                .clone()
                .oneshot(authorized_json_request("POST", "/v1/runs", body.clone()))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::ACCEPTED);
        }
        wait_for_status(&app, "decision-route", RunStatus::Completed).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        task.abort();
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn decision_goal_rejects_unsupported_completion() {
        let mock = Router::new().route(
            "/v1/systemone",
            post(|| async { Json(json!({"answers":{"decision":{"noul":0.05}}})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let mut cfg = config("decision-goal");
        let path = cfg.sqlite_path.clone();
        cfg.decisions = Some(json!({
            "providers":{"local":{"remote":false,"client":{"protocol":"laya","settings":{"base_url":url}}}},
            "rules":{"goal_progress":{"provider":"local","mode":"enforced","min_confidence":0.7,
                "timeout_ms":2000,"on_failure":"require_human"}}
        }));
        let app = build_router_with_completions(cfg, vec![test_completion(None)]).unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body("decision-goal", "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, "decision-goal", RunStatus::Failed).await;
        task.abort();
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn decision_shadow_never_blocks_tool_authorization() {
        let mock = Router::new().route(
            "/v1/systemone",
            post(|| async {
                Json(json!({"answers":{"decision":{"score":3,"confidence":0.95,
                "probabilities":[0.0,0.0,0.05,0.95],"legend":["low","medium","high","critical"]}}}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let mut cfg = config("decision-shadow");
        let path = cfg.sqlite_path.clone();
        cfg.decisions = Some(json!({
            "providers":{"local":{"remote":false,"client":{"protocol":"laya","settings":{"base_url":url}}}},
            "rules":{"tool_risk":{"provider":"local","mode":"shadow","min_confidence":0.7,
                "timeout_ms":2000,"on_failure":"require_human"}}
        }));
        let app = build_router_with_completions(
            cfg,
            vec![test_completion(Some((
                "call-risk",
                "echo",
                r#"{"value":"hello"}"#,
            )))],
        )
        .unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body("decision-shadow", "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, "decision-shadow", RunStatus::ToolRunning).await;
        task.abort();
        drop(app);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn tool_result_route_rejects_bad_correlation_and_schema_then_is_idempotent() {
        let config = config("tool-results-route");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(
            config,
            vec![
                test_completion(Some(("call-1", "echo", r#"{"value":"hello"}"#))),
                test_completion(None),
            ],
        )
        .unwrap();
        let run_id = "run-tool-result-route";
        let turn_id = format!("turn-{run_id}");
        let created = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body(run_id, "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::ToolRunning).await;

        let mut wrong_correlation = tool_result_body(run_id, &turn_id, Some("ok"));
        wrong_correlation["result"]["turn_id"] = json!("another-turn");
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                wrong_correlation,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                tool_result_body(run_id, &turn_id, None),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let valid_result = tool_result_body(run_id, &turn_id, Some("ok"));
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                valid_result.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::Completed).await;

        let duplicate = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                valid_result,
            ))
            .await
            .unwrap();
        assert_eq!(duplicate.status(), StatusCode::ACCEPTED);

        let conflicting = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                tool_result_body(run_id, &turn_id, Some("different")),
            ))
            .await
            .unwrap();
        assert_eq!(conflicting.status(), StatusCode::CONFLICT);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn approval_route_rejects_expired_grants_and_accepts_matching_grants() {
        let config = config_with_effect("approval-route", "destructive");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(
            config,
            vec![
                test_completion(Some(("call-1", "echo", r#"{"value":"hello"}"#))),
                test_completion(Some(("call-1", "echo", r#"{"value":"hello"}"#))),
            ],
        )
        .unwrap();
        let run_id = "run-approval-route";
        let thread_id = format!("thread-{run_id}");
        let created = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body(run_id, "destructive"),
            ))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::WaitingApproval).await;
        let approval_id = read_approval_id(&path, run_id, &thread_id);
        let now = now_ms();

        let expired = json!({
            "approval_id":approval_id,
            "approved":true,
            "grant":{
                "contract_version":TOOL_POLICY_CONTRACT_VERSION,
                "binding_digest":approval_id,
                "approved_by":"test-approver",
                "issued_at_ms":now.saturating_sub(2000),
                "expires_at_ms":now.saturating_sub(1000)
            }
        });
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/approvals/{approval_id}"),
                expired,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        wait_for_status(&app, run_id, RunStatus::WaitingApproval).await;

        let grant = json!({
            "approval_id":approval_id,
            "approved":true,
            "grant":{
                "contract_version":TOOL_POLICY_CONTRACT_VERSION,
                "binding_digest":approval_id,
                "approved_by":"test-approver",
                "issued_at_ms":now,
                "expires_at_ms":now + 60_000
            }
        });
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/approvals/{approval_id}"),
                grant.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::ToolRunning).await;

        let repeated = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/approvals/{approval_id}"),
                grant,
            ))
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::ACCEPTED);
        let mut changed = json!({"approval_id":approval_id,"approved":false});
        changed["approval_id"] = json!(approval_id);
        let conflicting = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/approvals/{approval_id}"),
                changed,
            ))
            .await
            .unwrap();
        assert_eq!(conflicting.status(), StatusCode::CONFLICT);

        let denied_run_id = "run-approval-denied";
        let denied_thread_id = format!("thread-{denied_run_id}");
        let created = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body(denied_run_id, "destructive"),
            ))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, denied_run_id, RunStatus::WaitingApproval).await;
        let denied_approval_id = read_approval_id(&path, denied_run_id, &denied_thread_id);
        let denial = json!({"approval_id":denied_approval_id,"approved":false});
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{denied_run_id}/approvals/{denied_approval_id}"),
                denial.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, denied_run_id, RunStatus::Cancelled).await;
        let duplicate_denial = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{denied_run_id}/approvals/{denied_approval_id}"),
                denial,
            ))
            .await
            .unwrap();
        assert_eq!(duplicate_denial.status(), StatusCode::ACCEPTED);
        let conflicting_approval = app
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{denied_run_id}/approvals/{denied_approval_id}"),
                json!({"approval_id":denied_approval_id,"approved":true}),
            ))
            .await
            .unwrap();
        assert_eq!(conflicting_approval.status(), StatusCode::CONFLICT);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn cancellation_marks_uncertain_tool_effect_and_blocks_late_result() {
        let config = config("cancel-uncertain-tool");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(
            config,
            vec![test_completion(Some((
                "call-1",
                "echo",
                r#"{"value":"hello"}"#,
            )))],
        )
        .unwrap();
        let run_id = "run-cancel-tool";
        let turn_id = format!("turn-{run_id}");
        let created = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body(run_id, "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::ToolRunning).await;

        let cancel = || {
            Request::post(format!("/v1/runs/{run_id}/cancel"))
                .header(header::AUTHORIZATION, "Bearer test-service-token")
                .body(Body::empty())
                .unwrap()
        };
        let response = app.clone().oneshot(cancel()).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(body["status"], "recovery_required");
        assert_eq!(body["remote_provider_stopped"], false);

        let late_result = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                tool_result_body(run_id, &turn_id, Some("late")),
            ))
            .await
            .unwrap();
        assert_eq!(late_result.status(), StatusCode::CONFLICT);

        let repeated = app.clone().oneshot(cancel()).await.unwrap();
        assert_eq!(repeated.status(), StatusCode::ACCEPTED);
        let repeated: Value =
            serde_json::from_slice(&to_bytes(repeated.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(repeated["status"], "recovery_required");

        let events = app
            .oneshot(
                Request::get(format!("/v1/runs/{run_id}/events"))
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let events = String::from_utf8(
            to_bytes(events.into_body(), 64 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(events.contains("run.recovery_required"));
        let ledger = SqliteLedger::open_persistent(path.clone()).unwrap();
        assert!(
            ledger
                .read(SERVICE_SCOPE, &format!("tool_result:{run_id}:call-1"), 0, 1)
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn reconciliation_route_requires_known_effect_and_resumes_the_run() {
        let config = config_with_effect("reconcile-tool-result", "external_effect");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(
            config,
            vec![
                test_completion(Some(("call-1", "echo", r#"{"value":"hello"}"#))),
                test_completion(None),
            ],
        )
        .unwrap();
        let run_id = "run-reconciliation";
        let turn_id = format!("turn-{run_id}");
        let mut body = create_body(run_id, "external_effect");
        let (resource_policy, _) =
            trusted_tool_policy(&config_with_effect("digest", "external_effect"));
        body["policy"] = json!({
            "digest":resource_policy.digest(),
            "revision":"1",
            "approval_mode":"capability_only"
        });
        let created = app
            .clone()
            .oneshot(authorized_json_request("POST", "/v1/runs", body))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::ToolRunning).await;

        let mut uncertain_result = tool_result_body(run_id, &turn_id, Some("effect unknown"));
        uncertain_result["result"]["status"] = json!("timed_out");
        uncertain_result["result"]["effect_state"] = json!("unknown");
        uncertain_result["result"]["code"] = json!("adapter_timeout");
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                uncertain_result,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::RecoveryRequired).await;

        let mut reconciled = tool_result_body(run_id, &turn_id, Some("effect not applied"));
        reconciled["result"]["status"] = json!("failed");
        reconciled["result"]["effect_state"] = json!("not_applied");
        reconciled["result"]["code"] = json!("confirmed_not_applied");
        let mut unknown_reconciliation = reconciled.clone();
        unknown_reconciliation["result"]["effect_state"] = json!("unknown");
        let unknown = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/reconcile/call-1"),
                unknown_reconciliation,
            ))
            .await
            .unwrap();
        assert_eq!(unknown.status(), StatusCode::CONFLICT);

        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/reconcile/call-1"),
                reconciled.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::Completed).await;

        let repeated = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/reconcile/call-1"),
                reconciled,
            ))
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::ACCEPTED);
        let mut conflicting_reconciliation =
            tool_result_body(run_id, &turn_id, Some("effect applied instead"));
        conflicting_reconciliation["result"]["status"] = json!("succeeded");
        conflicting_reconciliation["result"]["effect_state"] = json!("applied");
        let conflict = app
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/reconcile/call-1"),
                conflicting_reconciliation,
            ))
            .await
            .unwrap();
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn successive_tool_rounds_keep_the_full_provider_transcript() {
        let config = config("successive-tool-rounds-transcript");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(
            config,
            vec![
                test_completion(Some(("call-1", "echo", r#"{"value":"first"}"#))),
                test_completion(Some(("call-2", "echo", r#"{"value":"second"}"#))),
                test_completion(None),
            ],
        )
        .unwrap();
        let run_id = "run-successive-tool-rounds";
        let turn_id = format!("turn-{run_id}");
        let body = create_body(run_id, "read_only");
        let created = app
            .clone()
            .oneshot(authorized_json_request("POST", "/v1/runs", body.clone()))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::ToolRunning).await;

        let mut first_result = tool_result_body(run_id, &turn_id, Some("first result"));
        first_result["result"]["call_id"] = json!("call-1");
        let first = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-1"),
                first_result,
            ))
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::ToolRunning).await;

        let mut second_result = tool_result_body(run_id, &turn_id, Some("second result"));
        second_result["result"]["call_id"] = json!("call-2");
        let second = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &format!("/v1/runs/{run_id}/tool-results/call-2"),
                second_result,
            ))
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::Completed).await;

        let ledger = SqliteLedger::open_persistent(path.clone()).unwrap();
        let run_events = ledger
            .read(SERVICE_SCOPE, &format!("server_run:{run_id}"), 0, 256)
            .unwrap();
        let transcript = &run_events.last().unwrap().payload["transcript"]["messages"];
        assert_eq!(transcript.as_array().unwrap().len(), 5);
        assert_eq!(transcript[0]["content"], "run this");
        assert_eq!(transcript[1]["tool_calls"][0]["id"], "call-1");
        assert_eq!(transcript[2]["tool_call_id"], "call-1");
        assert_eq!(transcript[3]["tool_calls"][0]["id"], "call-2");
        assert_eq!(transcript[4]["tool_call_id"], "call-2");

        let repeated_create = app
            .oneshot(authorized_json_request("POST", "/v1/runs", body))
            .await
            .unwrap();
        assert_eq!(repeated_create.status(), StatusCode::ACCEPTED);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn admission_rejects_unconfigured_provider_model_and_idempotency_header_mismatch() {
        let config = config("admission-negative");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(config, vec![]).unwrap();
        let run_id = "run-admission-negative";

        let mut invalid_provider = create_body(run_id, "read_only");
        invalid_provider["provider"] = json!("not-allowlisted");
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                invalid_provider,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let mut invalid_model = create_body(run_id, "read_only");
        invalid_model["model"] = json!("not-allowlisted");
        invalid_model["request"]["model"] = json!("not-allowlisted");
        let response = app
            .clone()
            .oneshot(authorized_json_request("POST", "/v1/runs", invalid_model))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let body = create_body(run_id, "read_only");
        let response = app
            .oneshot(
                Request::post("/v1/runs")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .header("idempotency-key", "another-key")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let ledger = SqliteLedger::open_persistent(path.clone()).unwrap();
        assert!(
            ledger
                .run_reservations(SERVICE_SCOPE, 10)
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn request_body_limit_returns_safe_json_without_admitting_a_run() {
        let config = config("request-limit");
        let path = config.sqlite_path.clone();
        let app = build_router(config).unwrap();
        let body = format!("{{\"oversized\":\"{}\"}}", "x".repeat(8192));
        let response = app
            .oneshot(
                Request::post("/v1/runs")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let error: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(error["code"], "payload_too_large");
        assert!(
            error["request_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("req-"))
        );
        let ledger = SqliteLedger::open_persistent(path.clone()).unwrap();
        assert!(
            ledger
                .run_reservations(SERVICE_SCOPE, 10)
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_unsafe_bind_and_invalid_server_limits_before_listener_creation() {
        let mut invalid_config = config("validation");
        invalid_config.service_token = None;
        invalid_config.bind = "0.0.0.0:8787".parse().unwrap();
        assert!(matches!(
            invalid_config.validate(),
            Err(ServerError::InvalidConfiguration)
        ));

        let mut invalid_config = config("limits");
        invalid_config.max_body_bytes = 0;
        assert!(matches!(
            invalid_config.validate(),
            Err(ServerError::InvalidConfiguration)
        ));

        let mut invalid_config = config("models");
        invalid_config
            .providers
            .get_mut("local")
            .unwrap()
            .models
            .clear();
        assert!(matches!(
            invalid_config.validate(),
            Err(ServerError::InvalidConfiguration)
        ));
    }

    #[test]
    fn configuration_file_loads_and_debug_output_redacts_private_values() {
        let config = config("config-load");
        let path = std::env::temp_dir().join(format!(
            "engine-server-config-{}-{}.toml",
            std::process::id(),
            now_ms()
        ));
        let source = format!(
            "version = 1\nscope_id = \"test-scope\"\nbind = \"127.0.0.1:8787\"\nsqlite_path = {:?}\nservice_token = \"service-secret-marker\"\n\n[providers.local]\nmodels = [\"test-model\"]\n\n[providers.local.client]\nprotocol = \"native\"\n\n[providers.local.client.settings]\nprovider = \"ollama\"\nbase_url = \"http://127.0.0.1:11434/api\"\napi_key = \"provider-secret-marker\"\n",
            config.sqlite_path.display().to_string()
        );
        std::fs::write(&path, &source).unwrap();
        let loaded = ServerConfig::load(Some(&path)).unwrap();
        assert_eq!(loaded.scope_id, "test-scope");
        let debug = format!("{loaded:?}");
        assert!(!debug.contains("service-secret-marker"));
        assert!(!debug.contains("provider-secret-marker"));
        assert!(!debug.contains(&config.sqlite_path.display().to_string()));
        assert!(debug.contains("[REDACTED]"));

        std::fs::write(&path, format!("{source}\nunknown_setting = true\n")).unwrap();
        assert!(matches!(
            ServerConfig::load(Some(&path)),
            Err(ServerError::InvalidConfiguration)
        ));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn provider_failure_requires_recovery_and_is_not_retried() {
        let config = config("provider-failure");
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(config, vec![]).unwrap();
        let run_id = "run-provider-failure";
        let created = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body(run_id, "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, run_id, RunStatus::RecoveryRequired).await;

        let snapshot = app
            .oneshot(
                Request::get(format!("/v1/runs/{run_id}"))
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let snapshot: Value =
            serde_json::from_slice(&to_bytes(snapshot.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(snapshot["status"], "recovery_required");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn health_is_minimal_and_control_routes_require_the_bearer() {
        let config = config("auth");
        let path = config.sqlite_path.clone();
        let app = build_router(config).unwrap();

        let live = app
            .clone()
            .oneshot(Request::get("/health/live").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(live.status(), StatusCode::NO_CONTENT);

        let unauthorized = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/unknown")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let body = to_bytes(unauthorized.into_body(), 4096).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "unauthorized");
        assert!(body.get("run_id").is_none());

        let invalid_token = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/unknown")
                    .header(header::AUTHORIZATION, "Bearer incorrect-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid_token.status(), StatusCode::UNAUTHORIZED);

        let missing = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/unknown")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn openapi_endpoint_lists_versioned_control_routes_without_private_config() {
        let config = config("openapi");
        let path = config.sqlite_path.clone();
        let app = build_router(config).unwrap();
        let response = app
            .oneshot(Request::get("/openapi.json").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(body["openapi"], "3.1.0");
        assert!(body["paths"].get("/v1/runs/{run_id}/events").is_some());
        assert!(body["paths"]["/v1/services/sync/{kind}/{id}"]["put"]["requestBody"].is_object());
        assert!(body["paths"]["/v1/services/library/{kind}/install"]["post"].is_object());
        assert!(body["paths"]["/v1/runs"]["post"]["requestBody"].is_object());
        assert!(body["components"]["schemas"]["ToolResultRequest"].is_object());
        assert!(body["components"]["schemas"]["RunIdentity"]["required"].is_array());
        assert!(
            body["components"]["schemas"]["ToolContract"]["properties"]["input_schema"].is_object()
        );
        assert!(
            body["components"]["schemas"]["RunOperationResponse"]["properties"]["status"]["$ref"]
                .is_string()
        );
        assert!(body["components"]["schemas"]["RunOperationStatus"]["oneOf"].is_array());
        assert_eq!(
            body["paths"]["/v1/runs/{run_id}/tool-results/{tool_call_id}"]["post"]["responses"]["202"]
                ["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/RunOperationResponse"
        );
        assert_eq!(body["paths"]["/openapi.json"]["get"]["security"], json!([]));
        assert!(
            body["paths"]
                .get("/v1/runs/{run_id}/tool-results/{tool_call_id}")
                .is_some()
        );
        assert!(body.to_string().find("test-service-token").is_none());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn automation_routes_preserve_claim_and_cancel_conflicts() {
        let app = build_router_with_completions(config("automation-api"), vec![]).unwrap();
        let job = json!({
            "id":"job", "recipe":{"revision":"v1","actions":[{"tool":"echo","arguments":{},"budget":1}]},
            "dependencies":[], "due_ms":0, "max_attempts":2, "attempts":0, "budget":1,
            "status":"scheduled", "claim":null, "lease_until_ms":null, "result":null
        });
        let response = app
            .clone()
            .oneshot(authorized_json_request("POST", "/v1/automations", job))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/automations/job/claim",
                json!({"expected":1,"claim":"worker","lease_ms":1000}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let revision: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(revision["job"]["status"], "running");
        let version = revision["version"].as_u64().unwrap();
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/automations/job/cancel",
                json!({"expected":version}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let revision: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(revision["job"]["status"], "recovery_required");
        let response = app.oneshot(authorized_json_request("POST", "/v1/automations/job/finish",
            json!({"expected":version,"claim":"worker","outcome":{"status":"completed","result":{}}}))).await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn delegated_run_executes_with_reserved_tools_and_reconciles() {
        let config = config("delegated-execution");
        let app = build_router_with_completions(
            config,
            vec![
                test_completion(Some(("call-1", "echo", r#"{"value":"hello"}"#))),
                test_completion(None),
            ],
        )
        .unwrap();
        let root = "root-delegation";
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                "/v1/runs",
                create_body(root, "read_only"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        wait_for_status(&app, root, RunStatus::ToolRunning).await;
        let base = format!("/v1/runs/{root}/delegation");
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &base,
                json!({"limits":{"max_children_running":1,"max_depth":2,"total_budget":100}}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let response = app.clone().oneshot(authorized_json_request("POST", &format!("{base}/operations"),
            json!({"operation_id":"reserve","expected_sequence":1,
                "operation":{"Delegate":{"parent":root,"child":"child","budget":50,"tools":["echo"]}}}))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let execute = format!("{base}/child/execute");
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &execute,
                json!({"prompt":"Review"}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let id = vectora_engine::delegation::child_run_id(root, "child");
        wait_for_status(&app, &id, RunStatus::Completed).await;
        let response = app
            .clone()
            .oneshot(authorized_json_request(
                "POST",
                &execute,
                json!({"prompt":"Changed"}),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        for _ in 0..200 {
            let response = app
                .clone()
                .oneshot(authorized_json_request("GET", &base, Value::Null))
                .await
                .unwrap();
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
            if body["tree"]["nodes"]["child"]["status"] == "completed" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("child was not reconciled");
    }

    #[tokio::test]
    async fn create_run_is_idempotent_and_rejects_reused_key_with_different_content() {
        let mut config = config("idempotency");
        config.max_concurrent_runs = 1;
        let path = config.sqlite_path.clone();
        let app = build_router_with_completions(
            config,
            vec![test_completion(Some((
                "call-1",
                "echo",
                r#"{"value":"hello"}"#,
            )))],
        )
        .unwrap();
        let mut request_body = json!({
            "identity": {
                "contract_version": RUN_CONTRACT_VERSION,
                "run_id": "run-idempotency",
                "idempotency_key": "turn-idempotency",
                "thread_id": "thread-idempotency",
                "turn_id": "turn-idempotency",
                "actor_id": "test-actor",
                "scope_id": SERVICE_SCOPE,
                "capabilities": ["test.echo"]
            },
            "request": {
                "contract_version": CHAT_CONTRACT_VERSION,
                "model": "test-model",
                "messages": [{"role":"user","content":"first prompt"}]
            },
            "provider": "local",
            "model": "test-model",
            "tools": [tool_contract("read_only")]
        });
        let make_request = |body: Value| {
            let idempotency_key = body["identity"]["idempotency_key"]
                .as_str()
                .unwrap()
                .to_owned();
            Request::post("/v1/runs")
                .header(header::AUTHORIZATION, "Bearer test-service-token")
                .header("idempotency-key", idempotency_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };

        let first = app
            .clone()
            .oneshot(make_request(request_body.clone()))
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::ACCEPTED);
        let first_body: Value =
            serde_json::from_slice(&to_bytes(first.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(first_body["run_id"], "run-idempotency");
        wait_for_status(&app, "run-idempotency", RunStatus::ToolRunning).await;

        let repeated = app
            .clone()
            .oneshot(make_request(request_body.clone()))
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::ACCEPTED);

        let mut reused_key = request_body.clone();
        reused_key["identity"]["run_id"] = json!("different-run");
        reused_key["identity"]["thread_id"] = json!("different-thread");
        reused_key["identity"]["turn_id"] = json!("different-turn");
        reused_key["request"]["messages"][0]["content"] = json!("different request");
        let reused = app.clone().oneshot(make_request(reused_key)).await.unwrap();
        assert_eq!(reused.status(), StatusCode::CONFLICT);

        let mut saturated_body = request_body.clone();
        saturated_body["identity"]["run_id"] = json!("run-capacity");
        saturated_body["identity"]["thread_id"] = json!("thread-capacity");
        saturated_body["identity"]["turn_id"] = json!("turn-capacity");
        saturated_body["identity"]["idempotency_key"] = json!("turn-capacity");
        let saturated = app
            .clone()
            .oneshot(make_request(saturated_body))
            .await
            .unwrap();
        assert_eq!(saturated.status(), StatusCode::TOO_MANY_REQUESTS);

        request_body["request"]["messages"][0]["content"] = json!("different prompt");
        let conflicting = app.oneshot(make_request(request_body)).await.unwrap();
        assert_eq!(conflicting.status(), StatusCode::CONFLICT);

        let ledger = SqliteLedger::open_persistent(path.clone()).unwrap();
        let reservations = ledger.run_reservations(SERVICE_SCOPE, 10).unwrap();
        assert_eq!(reservations.len(), 1);
        assert_eq!(reservations[0].run_id, "run-idempotency");
        drop(ledger);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn durable_events_resume_from_last_event_id_and_survive_server_restart() {
        let config = config("sse-restart");
        let path = config.sqlite_path.clone();
        let identity = RunIdentity {
            contract_version: RUN_CONTRACT_VERSION,
            run_id: "run-sse".into(),
            idempotency_key: "turn-sse".into(),
            thread_id: "thread-sse".into(),
            turn_id: "turn-sse".into(),
            actor_id: Some("test-actor".into()),
            scope_id: Some(SERVICE_SCOPE.into()),
            provider: Some("local".into()),
            model: Some("test-model".into()),
            capabilities: vec![],
        };
        let mut runs = SqliteRunLifecycleStore::open(&path, SERVICE_SCOPE).unwrap();
        let admitted = runs
            .admit(identity.clone(), json!({"fixture":true}))
            .unwrap();
        let running = runs
            .transition(&admitted.state, RunStatus::Running, "fixture-running")
            .unwrap();
        runs.sync_conversation_events(&identity.thread_id, &identity.run_id, 100)
            .unwrap();
        let failed = runs
            .transition(&running.state, RunStatus::Failed, "fixture-failed")
            .unwrap();
        runs.sync_conversation_events(&identity.thread_id, &identity.run_id, 200)
            .unwrap();

        let mut interrupted_identity = identity.clone();
        interrupted_identity.run_id = "run-sse-interrupted".into();
        interrupted_identity.idempotency_key = "turn-sse-interrupted".into();
        interrupted_identity.thread_id = "thread-sse-interrupted".into();
        interrupted_identity.turn_id = "turn-sse-interrupted".into();
        let interrupted = runs
            .admit(interrupted_identity.clone(), json!({"fixture":true}))
            .unwrap();
        let _interrupted = runs
            .transition(
                &interrupted.state,
                RunStatus::Running,
                "fixture-interrupted",
            )
            .unwrap();
        runs.sync_conversation_events(
            &interrupted_identity.thread_id,
            &interrupted_identity.run_id,
            300,
        )
        .unwrap();
        drop(runs);

        recover_startup(&config).await.unwrap();
        let app = build_router(config).unwrap();
        let events = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/run-sse/events")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(events.status(), StatusCode::OK);
        let events = String::from_utf8(
            to_bytes(events.into_body(), 64 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(events.contains("run_started"));
        assert!(events.contains("terminal"));
        let terminal_id = format!("run-event:{}:run-sse:3", "run-sse".len());

        let resumed = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/run-sse/events")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .header("last-event-id", terminal_id)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let resumed = String::from_utf8(
            to_bytes(resumed.into_body(), 64 * 1024)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(resumed.is_empty());

        let invalid_cursor = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/run-sse/events")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .header("last-event-id", "event-does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid_cursor.status(), StatusCode::CONFLICT);
        let invalid_cursor_body: Value =
            serde_json::from_slice(&to_bytes(invalid_cursor.into_body(), 4096).await.unwrap())
                .unwrap();
        assert_eq!(invalid_cursor_body["code"], "conflict");

        let snapshot = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/run-sse")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let snapshot: Value =
            serde_json::from_slice(&to_bytes(snapshot.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(snapshot["status"], json!(failed.state.lifecycle.status));

        let interrupted_snapshot = app
            .clone()
            .oneshot(
                Request::get("/v1/runs/run-sse-interrupted")
                    .header(header::AUTHORIZATION, "Bearer test-service-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let interrupted_snapshot: Value = serde_json::from_slice(
            &to_bytes(interrupted_snapshot.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(interrupted_snapshot["status"], "recovery_required");
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod immutable_run_input_tests {
    use super::same_run_input;
    use serde_json::json;

    #[test]
    fn context_revision_is_part_of_idempotent_run_input() {
        let first =
            json!({"request": {}, "context": {"revision": "1"}, "pending_completion": null});
        let mut resumed = first.clone();
        resumed["pending_completion"] = json!({"id": "completion"});
        assert!(same_run_input(&resumed, &first));
        resumed["context"]["revision"] = json!("2");
        assert!(!same_run_input(&resumed, &first));
    }
}
