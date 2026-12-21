use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use napi::{Error, Result};
use napi_derive::napi;
use tokio::{sync::mpsc, task::AbortHandle};
use vectora_engine::chat::{
    CHAT_CONTRACT_VERSION, CapabilityResolver, ChatCompletion, ChatError, ChatEvent, ChatRequest,
    ChatStream, ContentPart, ContentSite, DEFAULT_MAX_MEDIA_BYTES, DecisionRequest,
    EphemeralChatRequest, EphemeralDecisionRequest, EphemeralLlamaServerEmbeddingRequest,
    EphemeralLlamaServerRerankRequest, EphemeralNativeSpeechRequest, FallbackChatClient,
    FallbackChatSettings, LayaClient, LayaSettings, LlamaServerClient, LlamaServerModel,
    LlamaServerModelCapabilities, LlamaServerSettings, MediaError, MediaExecutionContext, MediaRef,
    MediaStore, NativeChatClient, NativeChatSettings, NativeSpeechRequest, OpenAiCompatibleClient,
    OpenAiCompatibleSettings, PersistableChatRequest, ProviderMediaLimits, RealtimeSession,
    RealtimeSessionRequest, SpeechRequest, SpeechStream, TurnAccumulatorSettings, assemble_turn,
};
use vectora_engine::harness::{
    ApprovalGrant, ApprovalRequest, CONVERSATION_EVENT_CONTRACT_VERSION, ConversationEvent,
    EVIDENCE_GATE_CONTRACT_VERSION, EvidenceDispositionPolicy, HOST_IDENTITY_CONTRACT_VERSION,
    HostIdentityContext, MODEL_TOOL_LOOP_CONTRACT_VERSION, ModelToolLoopSettings,
    ModelToolLoopState, PolicySnapshot, RUN_CONTRACT_VERSION, RunIdentity, RunLifecycle, RunStatus,
    TOOL_CONTRACT_VERSION, TOOL_DISPATCH_CONTRACT_VERSION, TOOL_POLICY_CONTRACT_VERSION,
    TOOL_RESULT_CONTRACT_VERSION, ToolContract, ToolDispatch, ToolDispatchSettings, ToolResult,
    VerificationReport, advance_model_turn, advance_tool_result, authorize_tool_dispatch,
    authorize_tool_dispatch_with_identity, cancel_model_tool_loop, evaluate_verification,
    prepare_tool_dispatch, reconcile_tool_result, recover_model_tool_loop, tool_chat_definitions,
    validate_tool_result_output,
};
use vectora_engine::llm::{
    embeddings::{
        EmbeddingClient, EmbeddingClientSettings, EmbeddingRequest, FallbackEmbeddingClient,
        FallbackEmbeddingSettings,
    },
    image_generation::{
        ImageGenerationClient, ImageGenerationClientSettings, ImageGenerationRequest,
    },
    rerank::{
        FallbackRerankClient, FallbackRerankSettings, RerankClient, RerankClientSettings,
        RerankRequest,
    },
    transcription::{TranscriptionClient, TranscriptionClientSettings, TranscriptionRequest},
};
use vectora_engine::storage::sqlite_loop::{DurableModelToolLoopState, SqliteModelToolLoopStore};
use vectora_engine::storage::sqlite_policy::{DurableToolPolicyState, SqliteToolPolicyStore};
use vectora_engine::storage::{messaging::KvStore, vector::VectorStore};

// The N-API boundary carries the Rust error category without parsing messages.
fn chat_failure(error: ChatError) -> String {
    let code = match &error {
        ChatError::InvalidConfiguration(_) | ChatError::InvalidRequest(_) => "invalid_request",
        ChatError::UnsupportedContractVersion(_) => "contract_version",
        ChatError::Authentication => "authentication",
        ChatError::Quota => "quota",
        ChatError::RateLimited { .. } => "rate_limited",
        ChatError::Provider { .. } => "provider",
        ChatError::Server { .. } => "server",
        ChatError::Overloaded => "overloaded",
        ChatError::ProviderIncompatible
        | ChatError::MultimodalIncompatible
        | ChatError::ModelCapabilityUnsupported => "capability",
        ChatError::FallbackExhausted { .. } => "fallback_exhausted",
        ChatError::Connection => "connection",
        ChatError::Timeout => "timeout",
        ChatError::ResponseTooLarge => "response_too_large",
        ChatError::InvalidResponse | ChatError::Protocol(_) => "protocol",
        ChatError::Cancelled => "cancelled",
        _ => "provider",
    };
    serde_json::json!({"__vectora_error": {"code": code, "message": error.to_string()}}).to_string()
}

fn serialize_chat_event(event: std::result::Result<ChatEvent, ChatError>) -> Result<String> {
    match event {
        Ok(event) => serde_json::to_string(&event)
            .map_err(|_| Error::from_reason("could not encode stream event")),
        Err(error) => Ok(chat_failure(error)),
    }
}

type EventReceiver = Arc<tokio::sync::Mutex<mpsc::Receiver<Result<String>>>>;

struct StreamState {
    receiver: EventReceiver,
    abort: AbortHandle,
}

static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);
static STREAMS: OnceLock<Mutex<HashMap<String, StreamState>>> = OnceLock::new();
static REALTIME_SENDERS: OnceLock<Mutex<HashMap<String, mpsc::Sender<String>>>> = OnceLock::new();

fn realtime_senders() -> &'static Mutex<HashMap<String, mpsc::Sender<String>>> {
    REALTIME_SENDERS.get_or_init(|| Mutex::new(HashMap::new()))
}
static STORAGE_HANDLE_ID: AtomicU64 = AtomicU64::new(1);
static QUEUE_DELIVERIES: OnceLock<
    Mutex<HashMap<String, vectora_engine::storage::messaging::QueueDelivery>>,
> = OnceLock::new();
type KvWatchMap = Mutex<HashMap<String, vectora_engine::storage::messaging::KvWatch>>;
static KV_WATCHES: OnceLock<KvWatchMap> = OnceLock::new();

fn kv_watches() -> &'static KvWatchMap {
    KV_WATCHES.get_or_init(|| Mutex::new(HashMap::new()))
}

static PUBSUB_SUBSCRIPTIONS: OnceLock<
    Mutex<
        HashMap<
            String,
            Arc<tokio::sync::Mutex<vectora_engine::storage::messaging::PubSubSubscription>>,
        >,
    >,
> = OnceLock::new();

fn streams() -> &'static Mutex<HashMap<String, StreamState>> {
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn queue_deliveries()
-> &'static Mutex<HashMap<String, vectora_engine::storage::messaging::QueueDelivery>> {
    QUEUE_DELIVERIES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pubsub_subscriptions() -> &'static Mutex<
    HashMap<
        String,
        Arc<tokio::sync::Mutex<vectora_engine::storage::messaging::PubSubSubscription>>,
    >,
> {
    PUBSUB_SUBSCRIPTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BindingMediaContext {
    #[serde(default)]
    assets: HashMap<String, String>,
    #[serde(default)]
    max_media_bytes: Option<u64>,
    #[serde(default)]
    max_total_media_bytes: Option<u64>,
    #[serde(default)]
    max_media_parts: Option<usize>,
    #[serde(default)]
    provider_limits: Vec<ProviderMediaLimits>,
    #[serde(default)]
    gateway_metadata: Vec<LlamaServerModelCapabilities>,
}

#[derive(Default)]
struct BindingMediaStore {
    assets: Mutex<HashMap<String, Vec<u8>>>,
    generated: Mutex<Vec<(String, Vec<u8>)>>,
}

#[async_trait::async_trait]
impl MediaStore for BindingMediaStore {
    async fn read(&self, media_ref: &MediaRef) -> std::result::Result<Vec<u8>, MediaError> {
        self.assets
            .lock()
            .map_err(|_| MediaError::Unavailable)?
            .get(&media_ref.asset_id)
            .cloned()
            .ok_or(MediaError::Unavailable)
    }

    async fn write_generated(
        &self,
        bytes: Vec<u8>,
        mime_type: &str,
        name: &str,
    ) -> std::result::Result<MediaRef, MediaError> {
        let sha256 = vectora_engine::chat::sha256_hex(&bytes);
        let asset_id = format!("generated-{sha256}");
        self.assets
            .lock()
            .map_err(|_| MediaError::Unavailable)?
            .insert(asset_id.clone(), bytes.clone());
        self.generated
            .lock()
            .map_err(|_| MediaError::Unavailable)?
            .push((asset_id.clone(), bytes.clone()));
        Ok(MediaRef {
            asset_id,
            sha256,
            mime_type: mime_type.to_owned(),
            size_bytes: bytes.len() as u64,
            name: name.to_owned(),
        })
    }
}

fn binding_media_context(value: serde_json::Value) -> Result<MediaExecutionContext> {
    binding_media_context_with_store(value).map(|(context, _)| context)
}

fn binding_media_context_with_store(
    value: serde_json::Value,
) -> Result<(MediaExecutionContext, Arc<BindingMediaStore>)> {
    let settings: BindingMediaContext =
        serde_json::from_value(value).map_err(|_| Error::from_reason("invalid media context"))?;
    let assets = settings
        .assets
        .into_iter()
        .map(|(id, encoded)| {
            STANDARD
                .decode(encoded)
                .map(|bytes| (id, bytes))
                .map_err(|_| Error::from_reason("invalid base64 media asset"))
        })
        .collect::<Result<HashMap<_, _>>>()?;
    let resolver =
        settings
            .gateway_metadata
            .iter()
            .fold(CapabilityResolver::new(), |resolver, metadata| {
                resolver.with_gateway_metadata(
                    &metadata.provider,
                    &metadata.model,
                    metadata.capabilities,
                )
            });
    let resolver = settings
        .provider_limits
        .iter()
        .fold(resolver, |resolver, entry| {
            resolver.with_media_limits(&entry.provider, &entry.model, entry.limits)
        });
    let store = Arc::new(BindingMediaStore {
        assets: Mutex::new(assets),
        generated: Mutex::new(Vec::new()),
    });
    let mut context = MediaExecutionContext::new(resolver, store.clone());
    if let Some(limit) = settings.max_media_bytes {
        context = context.with_max_media_bytes(limit);
    }
    if let Some(limit) = settings.max_total_media_bytes {
        context = context.with_max_total_media_bytes(limit);
    }
    if let Some(limit) = settings.max_media_parts {
        context = context.with_max_media_parts(limit);
    }
    Ok((context, store))
}

fn split_media_context(
    settings_json: &str,
) -> Result<(serde_json::Value, Option<MediaExecutionContext>)> {
    let mut settings: serde_json::Value = serde_json::from_str(settings_json)
        .map_err(|_| Error::from_reason("invalid client settings"))?;
    let context = settings
        .as_object_mut()
        .and_then(|settings| settings.remove("media_context"))
        .map(binding_media_context)
        .transpose()?;
    Ok((settings, context))
}

fn request_media_limits(settings_json: &str) -> Result<(u64, Option<u64>, Option<usize>)> {
    let value: serde_json::Value = serde_json::from_str(settings_json)
        .map_err(|_| Error::from_reason("invalid client settings"))?;
    let context = value
        .get("media_context")
        .unwrap_or(&serde_json::Value::Null);
    let optional_u64 = |key| -> Result<Option<u64>> {
        context
            .get(key)
            .map(|value| {
                value.as_u64().ok_or_else(|| {
                    Error::from_reason(format!("invalid media context field: {key}"))
                })
            })
            .transpose()
    };
    let max_bytes = optional_u64("max_media_bytes")?.unwrap_or(DEFAULT_MAX_MEDIA_BYTES);
    let max_total_bytes = optional_u64("max_total_media_bytes")?;
    let max_parts = optional_u64("max_media_parts")?
        .map(|value| {
            usize::try_from(value).map_err(|_| Error::from_reason("invalid media part limit"))
        })
        .transpose()?;
    Ok((max_bytes, max_total_bytes, max_parts))
}

fn parse_chat_request(
    request_json: &str,
    ephemeral: bool,
    max_bytes: u64,
    max_total_bytes: Option<u64>,
    max_media_parts: Option<usize>,
) -> Result<ChatRequest> {
    if ephemeral {
        let mut request: EphemeralChatRequest = serde_json::from_str(request_json)
            .map_err(|_| Error::from_reason("invalid ephemeral chat request"))?;
        request
            .validate_with_limits(max_bytes, max_total_bytes, max_media_parts)
            .map_err(Error::from_reason)?;
        Ok(request.into_inner())
    } else {
        let request: PersistableChatRequest = serde_json::from_str(request_json)
            .map_err(|_| Error::from_reason("invalid persistable chat request"))?;
        Ok(request.into_inner())
    }
}

#[napi]
pub async fn chat_prepare_content(
    provider: String,
    model: String,
    parts_json: String,
    media_context_json: String,
) -> Result<String> {
    let parts: Vec<ContentPart> = serde_json::from_str(&parts_json)
        .map_err(|_| Error::from_reason("invalid chat content parts"))?;
    let context = binding_media_context(
        serde_json::from_str(&media_context_json)
            .map_err(|_| Error::from_reason("invalid media context"))?,
    )?;
    let prepared = context
        .prepare_content(&provider, &model, parts, ContentSite::UserMessage)
        .await;
    serde_json::to_string(&serde_json::json!({
        "parts": prepared.parts,
        "decisions": prepared.decisions,
    }))
    .map_err(|_| Error::from_reason("could not encode prepared content"))
}

fn parse_inputs(
    settings_json: &str,
    request_json: &str,
    ephemeral: bool,
) -> Result<(OpenAiCompatibleClient, ChatRequest)> {
    let limits = request_media_limits(settings_json)?;
    let (settings_json, media_context) = split_media_context(settings_json)?;
    let settings: OpenAiCompatibleSettings = serde_json::from_value(settings_json)
        .map_err(|_| Error::from_reason("invalid client settings"))?;
    let media_provider = settings.media_provider();
    let request = parse_chat_request(request_json, ephemeral, limits.0, limits.1, limits.2)?;
    let mut config = settings.into_config();
    if let Some(context) = media_context {
        config = config.media_context(media_provider, context);
    }
    let client = OpenAiCompatibleClient::new(config)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    Ok((client, request))
}

fn parse_llama_server_inputs(
    settings_json: &str,
    request_json: Option<&str>,
    ephemeral: bool,
) -> Result<(
    LlamaServerClient,
    Option<ChatRequest>,
    Option<MediaExecutionContext>,
)> {
    let limits = request_media_limits(settings_json)?;
    let (settings_json, media_context) = split_media_context(settings_json)?;
    let settings: LlamaServerSettings = serde_json::from_value(settings_json)
        .map_err(|_| Error::from_reason("invalid llama-server settings"))?;
    let client =
        LlamaServerClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    let request = request_json
        .map(|json| parse_chat_request(json, ephemeral, limits.0, limits.1, limits.2))
        .transpose()?;
    Ok((client, request, media_context))
}

fn parse_native_inputs(
    settings_json: &str,
    request_json: &str,
    ephemeral: bool,
) -> Result<(NativeChatClient, ChatRequest)> {
    let limits = request_media_limits(settings_json)?;
    let (settings_json, media_context) = split_media_context(settings_json)?;
    let settings: NativeChatSettings = serde_json::from_value(settings_json)
        .map_err(|_| Error::from_reason("invalid native provider settings"))?;
    let request = parse_chat_request(request_json, ephemeral, limits.0, limits.1, limits.2)?;
    let mut client =
        NativeChatClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    if let Some(context) = media_context {
        client = client.with_media_context(context);
    }
    Ok((client, request))
}

fn parse_fallback_inputs(
    settings_json: &str,
    request_json: &str,
    ephemeral: bool,
) -> Result<(FallbackChatClient, ChatRequest)> {
    let limits = request_media_limits(settings_json)?;
    let (settings_json, media_context) = split_media_context(settings_json)?;
    let settings: FallbackChatSettings = serde_json::from_value(settings_json)
        .map_err(|_| Error::from_reason("invalid fallback settings"))?;
    let request = parse_chat_request(request_json, ephemeral, limits.0, limits.1, limits.2)?;
    let mut client =
        FallbackChatClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    if let Some(context) = media_context {
        client = client.with_media_context(context);
    }
    Ok((client, request))
}

fn parse_embedding_inputs(
    settings_json: &str,
    request_json: &str,
) -> Result<(EmbeddingClient, EmbeddingRequest)> {
    let settings: EmbeddingClientSettings = serde_json::from_str(settings_json)
        .map_err(|_| Error::from_reason("invalid embedding settings"))?;
    let request: EmbeddingRequest = serde_json::from_str(request_json)
        .map_err(|_| Error::from_reason("invalid embedding request"))?;
    let client =
        EmbeddingClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    Ok((client, request))
}

fn parse_fallback_embedding_inputs(
    settings_json: &str,
    request_json: &str,
) -> Result<(FallbackEmbeddingClient, EmbeddingRequest)> {
    let settings: FallbackEmbeddingSettings = serde_json::from_str(settings_json)
        .map_err(|_| Error::from_reason("invalid fallback settings"))?;
    let request: EmbeddingRequest = serde_json::from_str(request_json)
        .map_err(|_| Error::from_reason("invalid embedding request"))?;
    let client = FallbackEmbeddingClient::new(settings)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    Ok((client, request))
}

fn parse_rerank_inputs(
    settings_json: &str,
    request_json: &str,
) -> Result<(RerankClient, RerankRequest)> {
    let settings: RerankClientSettings = serde_json::from_str(settings_json)
        .map_err(|_| Error::from_reason("invalid rerank settings"))?;
    let request: RerankRequest = serde_json::from_str(request_json)
        .map_err(|_| Error::from_reason("invalid rerank request"))?;
    let client =
        RerankClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    Ok((client, request))
}

fn parse_fallback_rerank_inputs(
    settings_json: &str,
    request_json: &str,
) -> Result<(FallbackRerankClient, RerankRequest)> {
    let settings: FallbackRerankSettings = serde_json::from_str(settings_json)
        .map_err(|_| Error::from_reason("invalid fallback settings"))?;
    let request: RerankRequest = serde_json::from_str(request_json)
        .map_err(|_| Error::from_reason("invalid rerank request"))?;
    let client = FallbackRerankClient::new(settings)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    Ok((client, request))
}

fn encode_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub fn chat_contract_version() -> u32 {
    u32::from(CHAT_CONTRACT_VERSION)
}

#[napi]
pub fn chat_assemble_turn(settings_json: String, events_json: String) -> Result<String> {
    let settings: TurnAccumulatorSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid turn settings"))?;
    let events: Vec<ChatEvent> = serde_json::from_str(&events_json)
        .map_err(|_| Error::from_reason("invalid chat events"))?;
    let completion =
        assemble_turn(settings, events).map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&completion)
}

#[napi]
pub fn embedding_contract_version() -> u32 {
    u32::from(vectora_engine::llm::embeddings::EMBEDDING_CONTRACT_VERSION)
}

#[napi]
pub fn rerank_contract_version() -> u32 {
    u32::from(vectora_engine::llm::rerank::RERANK_CONTRACT_VERSION)
}

#[napi]
pub fn transcription_contract_version() -> u32 {
    u32::from(vectora_engine::llm::transcription::TRANSCRIPTION_CONTRACT_VERSION)
}

#[napi]
pub fn import_skill_markdown_json(document: String, kind: String) -> Result<String> {
    let kind = serde_json::from_value(serde_json::json!(kind))
        .map_err(|_| Error::from_reason("invalid skill kind"))?;
    let package = vectora_engine::skills::SkillPackage::from_markdown(&document, kind)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&package)
}

#[napi]
pub fn import_vectora_oauth_variables_json(
    token_variable: String,
    variables_json: String,
) -> Result<String> {
    let variables = serde_json::from_str(&variables_json)
        .map_err(|_| Error::from_reason("invalid OAuth variables"))?;
    let token = vectora_engine::oauth::import_vectora_oauth_variables(&token_variable, &variables)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&token)
}

#[napi]
pub fn validate_installed_skills_json(candidates_json: String) -> Result<String> {
    let candidates = serde_json::from_str(&candidates_json)
        .map_err(|_| Error::from_reason("invalid skill candidates"))?;
    let order = vectora_engine::skills::validate_installed_skills(&candidates)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&order)
}

#[napi]
pub fn run_contract_version() -> u32 {
    u32::from(RUN_CONTRACT_VERSION)
}

#[napi]
pub fn evidence_gate_contract_version() -> u32 {
    u32::from(EVIDENCE_GATE_CONTRACT_VERSION)
}

#[napi]
pub fn evaluate_verification_json(report_json: String, policy_json: String) -> Result<String> {
    let report: VerificationReport = serde_json::from_str(&report_json)
        .map_err(|_| Error::from_reason("invalid verification report"))?;
    let policy: EvidenceDispositionPolicy = serde_json::from_str(&policy_json)
        .map_err(|_| Error::from_reason("invalid evidence gate policy"))?;
    let evaluation = evaluate_verification(&report, &policy)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&evaluation)
}

#[napi]
pub fn storage_validate_selection(selection_json: String) -> Result<String> {
    let selection: vectora_engine::storage::StorageSelection =
        serde_json::from_str(&selection_json)
            .map_err(|_| Error::from_reason("invalid storage selection"))?;
    selection
        .validate()
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&selection)
}

#[napi]
pub fn storage_capabilities(selection_json: String) -> Result<String> {
    let selection: vectora_engine::storage::StorageSelection =
        serde_json::from_str(&selection_json)
            .map_err(|_| Error::from_reason("invalid storage selection"))?;
    selection
        .validate()
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&selection.capabilities())
}

#[napi]
pub async fn sqlite_ledger_append(path: String, draft_json: String) -> Result<String> {
    let draft = serde_json::from_str(&draft_json)
        .map_err(|_| Error::from_reason("invalid ledger event"))?;
    let event = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?.append(draft)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&event)
}

#[napi]
pub async fn sqlite_ledger_append_checkpointed(
    path: String,
    draft_json: String,
    checkpoint_id: String,
    state_json: String,
) -> Result<String> {
    let draft = serde_json::from_str(&draft_json)
        .map_err(|_| Error::from_reason("invalid ledger event"))?;
    let state = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid checkpoint state"))?;
    let saved =
        tokio::task::spawn_blocking(move || {
            vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?
                .append_checkpointed(draft, checkpoint_id, state)
        })
        .await
        .map_err(|_| Error::from_reason("ledger worker failed"))?
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&saved)
}

#[napi]
pub async fn sqlite_model_tool_loop_start(
    path: String,
    scope: String,
    run_id: String,
    turn_id: String,
    settings_json: String,
    operation_id: String,
) -> Result<String> {
    let settings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid loop settings"))?;
    let state = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .start(run_id, turn_id, settings, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&state)
}

#[napi]
pub async fn sqlite_model_tool_loop_load(
    path: String,
    scope: String,
    run_id: String,
    turn_id: String,
) -> Result<Option<String>> {
    let state = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .load_latest(&run_id, &turn_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    state.as_ref().map(encode_json).transpose()
}

#[napi]
pub async fn sqlite_model_tool_loop_accept_model_turn(
    path: String,
    scope: String,
    state_json: String,
    completion_json: String,
    dispatch_json: String,
    operation_id: String,
) -> Result<String> {
    let state: DurableModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable loop state"))?;
    let completion: ChatCompletion = serde_json::from_str(&completion_json)
        .map_err(|_| Error::from_reason("invalid chat completion"))?;
    let dispatch: ToolDispatch = serde_json::from_str(&dispatch_json)
        .map_err(|_| Error::from_reason("invalid tool dispatch"))?;
    let transition = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .accept_model_turn(&state, completion, dispatch, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&transition)
}

#[napi]
pub async fn sqlite_model_tool_loop_submit_tool_result(
    path: String,
    scope: String,
    state_json: String,
    result_json: String,
    operation_id: String,
) -> Result<String> {
    let state: DurableModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable loop state"))?;
    let result: ToolResult = serde_json::from_str(&result_json)
        .map_err(|_| Error::from_reason("invalid tool result"))?;
    let transition = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .submit_tool_result(&state, result, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&transition)
}

#[napi]
pub async fn sqlite_model_tool_loop_recover(
    path: String,
    scope: String,
    state_json: String,
    operation_id: String,
) -> Result<String> {
    let state: DurableModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable loop state"))?;
    let transition = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .recover(&state, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&transition)
}

#[napi]
pub async fn sqlite_model_tool_loop_cancel(
    path: String,
    scope: String,
    state_json: String,
    operation_id: String,
) -> Result<String> {
    let state: DurableModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable loop state"))?;
    let transition = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .cancel(&state, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&transition)
}

#[napi]
pub async fn sqlite_model_tool_loop_reconcile_tool_result(
    path: String,
    scope: String,
    state_json: String,
    result_json: String,
    operation_id: String,
) -> Result<String> {
    let state: DurableModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable loop state"))?;
    let result: ToolResult = serde_json::from_str(&result_json)
        .map_err(|_| Error::from_reason("invalid tool result"))?;
    let transition = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .reconcile_tool_result(&state, result, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&transition)
}

#[napi]
pub async fn sqlite_model_tool_loop_verify(
    path: String,
    scope: String,
    state_json: String,
    report_json: String,
    policy_json: String,
    operation_id: String,
) -> Result<String> {
    let state: DurableModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable loop state"))?;
    let report: VerificationReport = serde_json::from_str(&report_json)
        .map_err(|_| Error::from_reason("invalid verification report"))?;
    let policy: EvidenceDispositionPolicy = serde_json::from_str(&policy_json)
        .map_err(|_| Error::from_reason("invalid verification policy"))?;
    let verified = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            SqliteModelToolLoopStore::open(path, scope).map_err(|error| error.to_string())?;
        store
            .verify(&state, report, policy, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("loop store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&verified)
}

#[napi]
pub async fn sqlite_tool_policy_save(
    path: String,
    scope: String,
    run_json: String,
    snapshot_json: String,
    operation_id: String,
    now_ms: i64,
) -> Result<String> {
    let run: RunLifecycle =
        serde_json::from_str(&run_json).map_err(|_| Error::from_reason("invalid run lifecycle"))?;
    let snapshot: PolicySnapshot = serde_json::from_str(&snapshot_json)
        .map_err(|_| Error::from_reason("invalid policy snapshot"))?;
    let now_ms =
        u64::try_from(now_ms).map_err(|_| Error::from_reason("now_ms must be non-negative"))?;
    let state = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store = SqliteToolPolicyStore::open(path, scope).map_err(|e| e.to_string())?;
        store
            .save_snapshot(&run, snapshot, &operation_id, now_ms)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("policy store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&state)
}

#[napi]
pub async fn sqlite_tool_policy_load(
    path: String,
    scope: String,
    run_id: String,
    turn_id: String,
) -> Result<Option<String>> {
    let state = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let store = SqliteToolPolicyStore::open(path, scope).map_err(|e| e.to_string())?;
        store
            .load_latest(&run_id, &turn_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("policy store worker failed"))?
    .map_err(Error::from_reason)?;
    state.as_ref().map(encode_json).transpose()
}

#[napi]
// N-API exports each field as a direct JavaScript argument for a stable,
// explicit binding contract.
#[allow(clippy::too_many_arguments)]
pub async fn sqlite_tool_policy_authorize(
    path: String,
    scope: String,
    state_json: String,
    run_json: String,
    completion_json: String,
    contracts_json: String,
    settings_json: String,
    operation_id: String,
    now_ms: i64,
) -> Result<String> {
    let state: DurableToolPolicyState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable policy state"))?;
    let run: RunLifecycle =
        serde_json::from_str(&run_json).map_err(|_| Error::from_reason("invalid run lifecycle"))?;
    let completion: ChatCompletion = serde_json::from_str(&completion_json)
        .map_err(|_| Error::from_reason("invalid chat completion"))?;
    let contracts: Vec<ToolContract> = serde_json::from_str(&contracts_json)
        .map_err(|_| Error::from_reason("invalid tool contracts"))?;
    let settings: ToolDispatchSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid dispatch settings"))?;
    let now_ms =
        u64::try_from(now_ms).map_err(|_| Error::from_reason("now_ms must be non-negative"))?;
    let result = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store = SqliteToolPolicyStore::open(path, scope).map_err(|e| e.to_string())?;
        store
            .authorize(
                &state,
                &run,
                &completion,
                &contracts,
                settings,
                &operation_id,
                now_ms,
            )
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("policy store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&result)
}

#[napi]
#[allow(clippy::too_many_arguments)]
pub async fn sqlite_tool_policy_record_approval(
    path: String,
    scope: String,
    state_json: String,
    request_json: String,
    grant_json: String,
    operation_id: String,
    now_ms: i64,
) -> Result<String> {
    let state: DurableToolPolicyState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable policy state"))?;
    let request: ApprovalRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid approval request"))?;
    let grant: ApprovalGrant = serde_json::from_str(&grant_json)
        .map_err(|_| Error::from_reason("invalid approval grant"))?;
    let now_ms =
        u64::try_from(now_ms).map_err(|_| Error::from_reason("now_ms must be non-negative"))?;
    let result = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store = SqliteToolPolicyStore::open(path, scope).map_err(|e| e.to_string())?;
        store
            .record_approval(&state, &request, grant, &operation_id, now_ms)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("policy store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&result)
}

#[napi]
pub async fn resilient_ledger_append(
    path: String,
    draft_json: String,
    postgres_url: Option<String>,
) -> Result<String> {
    let draft = serde_json::from_str(&draft_json)
        .map_err(|_| Error::from_reason("invalid ledger event"))?;
    let runtime = tokio::runtime::Handle::current();
    let result = tokio::task::spawn_blocking(move || {
        let mut ledger =
            vectora_engine::storage::resilient_ledger::ResilientLedger::open(path, postgres_url)?;
        runtime.block_on(ledger.append(draft))
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&result)
}

#[napi]
pub async fn resilient_ledger_flush_outbox(
    path: String,
    limit: u32,
    postgres_url: Option<String>,
) -> Result<u32> {
    let runtime = tokio::runtime::Handle::current();
    let flushed = tokio::task::spawn_blocking(move || {
        let mut ledger =
            vectora_engine::storage::resilient_ledger::ResilientLedger::open(path, postgres_url)?;
        runtime.block_on(ledger.flush_outbox(limit))
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    u32::try_from(flushed).map_err(|_| Error::from_reason("flushed count exceeds u32"))
}

#[napi]
pub async fn resilient_ledger_rebuild_projection(
    path: String,
    postgres_url: Option<String>,
) -> Result<String> {
    let runtime = tokio::runtime::Handle::current();
    let report = tokio::task::spawn_blocking(move || {
        let mut ledger =
            vectora_engine::storage::resilient_ledger::ResilientLedger::open(path, postgres_url)?;
        runtime.block_on(ledger.rebuild_projection())
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    serde_json::to_string(&report).map_err(|_| Error::from_reason("ledger report encoding failed"))
}

#[napi]
pub async fn resilient_ledger_pending_count(path: String) -> Result<String> {
    let count = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::resilient_ledger::ResilientLedger::open(path, None)?
            .pending_count()
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    Ok(count.to_string())
}

#[napi]
pub async fn sqlite_ledger_read(
    path: String,
    scope: String,
    aggregate: String,
    after: u32,
    limit: u32,
) -> Result<String> {
    let events = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?.read(
            &scope,
            &aggregate,
            u64::from(after),
            limit,
        )
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&events)
}

#[napi]
pub async fn sqlite_ledger_backup_online(path: String, destination: String) -> Result<String> {
    let report = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?
            .backup_online(destination)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&report)
}

#[napi]
pub async fn sqlite_ledger_backup_offline(path: String, destination: String) -> Result<String> {
    let report = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::backup_offline(path, destination)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&report)
}

#[napi]
pub async fn sqlite_ledger_verify_backup(path: String) -> Result<String> {
    let report =
        tokio::task::spawn_blocking(move || vectora_engine::storage::sqlite::verify_backup(path))
            .await
            .map_err(|_| Error::from_reason("ledger worker failed"))?
            .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&report)
}

#[napi]
pub async fn sqlite_ledger_restore(
    backup: String,
    destination: String,
    replace: bool,
) -> Result<String> {
    let report = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::restore(backup, destination, replace)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&report)
}

#[napi]
pub async fn services_catalog(config_json: String, operation_json: String) -> Result<String> {
    let config: vectora_engine::services::CatalogConfig = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid Services configuration"))?;
    let operation = serde_json::from_str(&operation_json)
        .map_err(|_| Error::from_reason("invalid Services catalog operation"))?;
    encode_json(
        &config
            .execute(operation)
            .await
            .map_err(|e| Error::from_reason(e.to_string()))?,
    )
}

#[napi]
pub async fn graph_store_operation(config_json: String, operation_json: String) -> Result<String> {
    let config: vectora_engine::storage::graph::GraphStoreSettings =
        serde_json::from_str(&config_json)
            .map_err(|_| Error::from_reason("invalid graph-store config"))?;
    let store = vectora_engine::storage::graph::FalkorDbStore::connect(config.into_config())
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let mut operation: serde_json::Value = serde_json::from_str(&operation_json)
        .map_err(|_| Error::from_reason("invalid graph operation"))?;
    let name = operation
        .get("operation")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::from_reason("invalid graph operation"))?;
    use vectora_engine::storage::graph::{FalkorCypher, GraphDirection, GraphStore};
    let result = match name {
        "upsert_node" => {
            let node = serde_json::from_value(operation["node"].take())
                .map_err(|_| Error::from_reason("invalid graph node"))?;
            store
                .upsert_node(node)
                .await
                .map_err(|error| Error::from_reason(error.to_string()))?;
            serde_json::Value::Null
        }
        "get_node" => {
            let id = operation["id"]
                .as_str()
                .ok_or_else(|| Error::from_reason("invalid graph node id"))?;
            serde_json::to_value(
                store
                    .get_node(id)
                    .await
                    .map_err(|error| Error::from_reason(error.to_string()))?,
            )
            .map_err(|_| Error::from_reason("could not encode graph node"))?
        }
        "delete_node" => {
            let id = operation["id"]
                .as_str()
                .ok_or_else(|| Error::from_reason("invalid graph node id"))?;
            store
                .delete_node(id)
                .await
                .map_err(|error| Error::from_reason(error.to_string()))?;
            serde_json::Value::Null
        }
        "upsert_relationship" => {
            let edge = serde_json::from_value(operation["relationship"].take())
                .map_err(|_| Error::from_reason("invalid graph relationship"))?;
            store
                .upsert_relationship(edge)
                .await
                .map_err(|error| Error::from_reason(error.to_string()))?;
            serde_json::Value::Null
        }
        "neighbors" => {
            let id = operation["id"]
                .as_str()
                .ok_or_else(|| Error::from_reason("invalid graph node id"))?;
            let direction: GraphDirection = serde_json::from_value(
                operation
                    .get("direction")
                    .cloned()
                    .unwrap_or(serde_json::Value::String("outgoing".into())),
            )
            .map_err(|_| Error::from_reason("invalid graph direction"))?;
            let kind = match operation.get("kind") {
                None | Some(serde_json::Value::Null) => None,
                Some(serde_json::Value::String(kind)) => Some(kind.as_str()),
                _ => return Err(Error::from_reason("invalid relationship kind")),
            };
            let limit = match operation.get("limit") {
                None => 100,
                Some(value) => value
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| Error::from_reason("invalid graph result limit"))?,
            };
            serde_json::to_value(
                store
                    .neighbors(id, direction, kind, limit)
                    .await
                    .map_err(|error| Error::from_reason(error.to_string()))?,
            )
            .map_err(|_| Error::from_reason("could not encode graph neighbors"))?
        }
        "cypher" => {
            let query = operation
                .get("query")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| Error::from_reason("invalid Cypher query"))?
                .to_owned();
            let params = match operation.get("params") {
                None => serde_json::Map::new(),
                Some(serde_json::Value::Object(params)) => params.clone(),
                _ => return Err(Error::from_reason("invalid Cypher parameters")),
            };
            serde_json::to_value(
                store
                    .query(&query, params)
                    .await
                    .map_err(|error| Error::from_reason(error.to_string()))?,
            )
            .map_err(|_| Error::from_reason("could not encode Cypher result"))?
        }
        _ => return Err(Error::from_reason("unsupported graph operation")),
    };
    serde_json::to_string(&result)
        .map_err(|_| Error::from_reason("could not encode graph response"))
}

#[napi]
pub async fn vector_store_upsert(
    config_json: String,
    collection: String,
    record_json: String,
) -> Result<()> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid vector-store config"))?;
    let record = serde_json::from_str(&record_json)
        .map_err(|_| Error::from_reason("invalid vector record"))?;
    let store = vectora_engine::storage::vector::VectorStoreAdapter::connect(config)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    store
        .upsert(&collection, record)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))
}

#[napi]
pub async fn vector_store_search(
    config_json: String,
    collection: String,
    scope: String,
    vector: Vec<f64>,
    limit: u32,
) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid vector-store config"))?;
    let store = vectora_engine::storage::vector::VectorStoreAdapter::connect(config)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let hits = store
        .search(
            &collection,
            &scope,
            vector.into_iter().map(|value| value as f32).collect(),
            limit,
        )
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    encode_json(&hits)
}

#[napi]
pub async fn vector_store_search_filtered(
    config_json: String,
    collection: String,
    scope: String,
    vector: Vec<f64>,
    limit: u32,
    filter_json: Option<String>,
) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid vector-store config"))?;
    let filter = filter_json
        .map(|json| {
            serde_json::from_str(&json).map_err(|_| Error::from_reason("invalid metadata filter"))
        })
        .transpose()?;
    let store = vectora_engine::storage::vector::VectorStoreAdapter::connect(config)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let hits = store
        .search_filtered(
            &collection,
            &scope,
            vector.into_iter().map(|value| value as f32).collect(),
            limit,
            filter,
        )
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    encode_json(&hits)
}

#[napi]
pub async fn vector_store_delete(
    config_json: String,
    collection: String,
    scope: String,
    record_id: i64,
) -> Result<()> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid vector-store config"))?;
    let store = vectora_engine::storage::vector::VectorStoreAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let record_id =
        u64::try_from(record_id).map_err(|_| Error::from_reason("invalid vector record id"))?;
    store
        .delete(&collection, &scope, record_id)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn kv_store_put(
    config_json: String,
    key: String,
    value_json: String,
    ttl_seconds: Option<u32>,
) -> Result<()> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let value: serde_json::Value =
        serde_json::from_str(&value_json).map_err(|_| Error::from_reason("invalid KV value"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let bytes = serde_json::to_vec(&value).map_err(|_| Error::from_reason("invalid KV value"))?;
    store
        .put(
            &key,
            bytes,
            ttl_seconds.map(|value| std::time::Duration::from_secs(u64::from(value))),
        )
        .await
        .map_err(|e| Error::from_reason(e.to_string()))
}

#[napi]
pub async fn kv_store_get(config_json: String, key: String) -> Result<String> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    match store
        .get(&key)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?
    {
        Some(value) => {
            let parsed: serde_json::Value = serde_json::from_slice(&value)
                .map_err(|_| Error::from_reason("stored KV value is invalid"))?;
            encode_json(&parsed)
        }
        None => Ok("null".into()),
    }
}

#[napi]
pub async fn kv_store_get_with_revision(config_json: String, key: String) -> Result<String> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let Some(entry) = store
        .get_with_revision(&key)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?
    else {
        return Ok("null".to_owned());
    };
    let value: serde_json::Value = serde_json::from_slice(&entry.value)
        .map_err(|_| Error::from_reason("stored KV value is invalid"))?;
    encode_json(&serde_json::json!({"value": value, "revision": entry.revision}))
}

#[napi]
pub async fn kv_store_compare_and_set(
    config_json: String,
    key: String,
    revision: String,
    value_json: String,
    ttl_seconds: Option<u32>,
) -> Result<bool> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let value: serde_json::Value =
        serde_json::from_str(&value_json).map_err(|_| Error::from_reason("invalid KV value"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    store
        .compare_and_set(
            &key,
            &revision,
            serde_json::to_vec(&value).map_err(|_| Error::from_reason("invalid KV value"))?,
            ttl_seconds.map(|seconds| std::time::Duration::from_secs(seconds.into())),
        )
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn kv_watch_open(config_json: String, prefix: String) -> Result<String> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let watch = store
        .watch(&prefix)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let id = format!(
        "kv-watch-{}",
        STORAGE_HANDLE_ID.fetch_add(1, Ordering::Relaxed)
    );
    kv_watches()
        .lock()
        .map_err(|_| Error::from_reason("KV watch handle lock failed"))?
        .insert(id.clone(), watch);
    Ok(id)
}

#[napi]
pub async fn kv_watch_receive(watch_id: String, timeout_ms: u32) -> Result<String> {
    let watch = kv_watches()
        .lock()
        .map_err(|_| Error::from_reason("KV watch handle lock failed"))?
        .get(&watch_id)
        .cloned()
        .ok_or_else(|| Error::from_reason("unknown KV watch"))?;
    let change = watch
        .receive(std::time::Duration::from_millis(timeout_ms.into()))
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&change)
}

#[napi]
pub async fn kv_watch_close(watch_id: String) -> Result<()> {
    let watch = kv_watches()
        .lock()
        .map_err(|_| Error::from_reason("KV watch handle lock failed"))?
        .remove(&watch_id)
        .ok_or_else(|| Error::from_reason("unknown KV watch"))?;
    watch.close().await;
    Ok(())
}

#[napi]
pub async fn kv_store_increment(
    config_json: String,
    key: String,
    delta: f64,
    ttl_seconds: Option<u32>,
) -> Result<f64> {
    if delta.fract() != 0.0 || delta.abs() > 9_007_199_254_740_991.0 {
        return Err(Error::from_reason("invalid messaging request"));
    }
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    store
        .increment(
            &key,
            delta as i64,
            ttl_seconds.map(|seconds| std::time::Duration::from_secs(seconds.into())),
        )
        .await
        .map(|value| value as f64)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn kv_store_delete(config_json: String, key: String) -> Result<()> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    store
        .delete(&key)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn kv_store_list_keys(
    config_json: String,
    prefix: String,
    limit: u32,
) -> Result<Vec<String>> {
    let config =
        serde_json::from_str(&config_json).map_err(|_| Error::from_reason("invalid KV config"))?;
    let store = vectora_engine::storage::messaging::KvStoreAdapter::connect(config)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    store
        .list_keys(&prefix, limit)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))
}

#[napi]
pub async fn queue_enqueue(config_json: String, payload_json: String) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid queue config"))?;
    let payload: Vec<u8> = serde_json::from_str(&payload_json)
        .map_err(|_| Error::from_reason("invalid queue payload"))?;
    let queue = vectora_engine::storage::messaging::QueueAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    queue
        .enqueue(payload)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn queue_enqueue_idempotent(
    config_json: String,
    payload_json: String,
    idempotency_key: String,
) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid queue config"))?;
    let payload: Vec<u8> = serde_json::from_str(&payload_json)
        .map_err(|_| Error::from_reason("invalid queue payload"))?;
    let queue = vectora_engine::storage::messaging::QueueAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    queue
        .enqueue_idempotent(payload, &idempotency_key)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn queue_replay_after(
    config_json: String,
    cursor_json: String,
    limit: u32,
) -> Result<String> {
    use vectora_engine::storage::messaging::{QueueAdapter, QueueCursor};
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid queue config"))?;
    let cursor: Option<QueueCursor> = serde_json::from_str(&cursor_json)
        .map_err(|_| Error::from_reason("invalid queue cursor"))?;
    let queue = QueueAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let page = queue
        .replay_after(cursor.as_ref(), limit)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    serde_json::to_string(&page)
        .map_err(|_| Error::from_reason("failed to encode queue replay page"))
}

#[napi]
pub async fn queue_receive(
    config_json: String,
    consumer: String,
    group: String,
    timeout_ms: u32,
) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid queue config"))?;
    let queue = vectora_engine::storage::messaging::QueueAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let Some(delivery) = queue
        .receive(
            &consumer,
            &group,
            std::time::Duration::from_millis(u64::from(timeout_ms)),
        )
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?
    else {
        return Ok("null".to_owned());
    };
    let payload = delivery.payload().to_vec();
    let attempts = delivery.attempts();
    let handle = format!(
        "queue-{}",
        STORAGE_HANDLE_ID.fetch_add(1, Ordering::Relaxed)
    );
    queue_deliveries()
        .lock()
        .map_err(|_| Error::from_reason("queue handle lock failed"))?
        .insert(handle.clone(), delivery);
    encode_json(
        &serde_json::json!({"delivery_id": handle, "payload": payload, "attempts": attempts}),
    )
}

#[napi]
pub async fn queue_receive_dead_letter(
    config_json: String,
    consumer: String,
    group: String,
    timeout_ms: u32,
) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid queue config"))?;
    let queue = vectora_engine::storage::messaging::QueueAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let Some(delivery) = queue
        .receive_dead_letter(
            &consumer,
            &group,
            std::time::Duration::from_millis(u64::from(timeout_ms)),
        )
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?
    else {
        return Ok("null".to_owned());
    };
    let payload = delivery.payload().to_vec();
    let attempts = delivery.attempts();
    let handle = format!(
        "queue-{}",
        STORAGE_HANDLE_ID.fetch_add(1, Ordering::Relaxed)
    );
    queue_deliveries()
        .lock()
        .map_err(|_| Error::from_reason("queue handle lock failed"))?
        .insert(handle.clone(), delivery);
    encode_json(
        &serde_json::json!({"delivery_id": handle, "payload": payload, "attempts": attempts}),
    )
}

#[napi]
pub async fn queue_ack(delivery_id: String) -> Result<()> {
    let delivery = queue_deliveries()
        .lock()
        .map_err(|_| Error::from_reason("queue handle lock failed"))?
        .remove(&delivery_id)
        .ok_or_else(|| Error::from_reason("unknown queue delivery"))?;
    delivery
        .ack()
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn queue_nack(delivery_id: String, delay_ms: u32) -> Result<()> {
    let delivery = queue_deliveries()
        .lock()
        .map_err(|_| Error::from_reason("queue handle lock failed"))?
        .remove(&delivery_id)
        .ok_or_else(|| Error::from_reason("unknown queue delivery"))?;
    delivery
        .nack(std::time::Duration::from_millis(u64::from(delay_ms)))
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn queue_release(delivery_id: String) -> Result<()> {
    queue_deliveries()
        .lock()
        .map_err(|_| Error::from_reason("queue handle lock failed"))?
        .remove(&delivery_id)
        .ok_or_else(|| Error::from_reason("unknown queue delivery"))?;
    Ok(())
}

#[napi]
pub async fn pubsub_publish(
    config_json: String,
    topic: String,
    payload_json: String,
) -> Result<()> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid pub/sub config"))?;
    let payload: Vec<u8> = serde_json::from_str(&payload_json)
        .map_err(|_| Error::from_reason("invalid pub/sub payload"))?;
    let pubsub = vectora_engine::storage::messaging::PubSubAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    pubsub
        .publish(&topic, payload)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub async fn pubsub_subscribe(config_json: String, topic: String) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid pub/sub config"))?;
    let pubsub = vectora_engine::storage::messaging::PubSubAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let subscription = Arc::new(tokio::sync::Mutex::new(
        pubsub
            .subscribe(&topic)
            .await
            .map_err(|error| Error::from_reason(error.to_string()))?,
    ));
    let handle = format!(
        "pubsub-{}",
        STORAGE_HANDLE_ID.fetch_add(1, Ordering::Relaxed)
    );
    pubsub_subscriptions()
        .lock()
        .map_err(|_| Error::from_reason("pub/sub handle lock failed"))?
        .insert(handle.clone(), subscription);
    Ok(handle)
}

#[napi]
pub async fn pubsub_subscribe_pattern(config_json: String, pattern: String) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid pub/sub config"))?;
    let pubsub = vectora_engine::storage::messaging::PubSubAdapter::connect(config)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let subscription = Arc::new(tokio::sync::Mutex::new(
        pubsub
            .subscribe_pattern(&pattern)
            .await
            .map_err(|error| Error::from_reason(error.to_string()))?,
    ));
    let handle = format!(
        "pubsub-{}",
        STORAGE_HANDLE_ID.fetch_add(1, Ordering::Relaxed)
    );
    pubsub_subscriptions()
        .lock()
        .map_err(|_| Error::from_reason("pub/sub handle lock failed"))?
        .insert(handle.clone(), subscription);
    Ok(handle)
}

#[napi]
pub async fn pubsub_receive(subscription_id: String, timeout_ms: u32) -> Result<String> {
    let subscription = pubsub_subscriptions()
        .lock()
        .map_err(|_| Error::from_reason("pub/sub handle lock failed"))?
        .get(&subscription_id)
        .cloned()
        .ok_or_else(|| Error::from_reason("unknown pub/sub subscription"))?;
    match subscription
        .lock()
        .await
        .receive(std::time::Duration::from_millis(u64::from(timeout_ms)))
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?
    {
        Some(payload) => encode_json(&payload),
        None => Ok("null".to_owned()),
    }
}

#[napi]
pub fn pubsub_unsubscribe(subscription_id: String) -> Result<()> {
    pubsub_subscriptions()
        .lock()
        .map_err(|_| Error::from_reason("pub/sub handle lock failed"))?
        .remove(&subscription_id)
        .ok_or_else(|| Error::from_reason("unknown pub/sub subscription"))?;
    Ok(())
}

#[napi]
pub async fn sqlite_admit_run(
    path: String,
    reservation_json: String,
    event_json: String,
) -> Result<String> {
    let reservation = serde_json::from_str(&reservation_json)
        .map_err(|_| Error::from_reason("invalid run reservation"))?;
    let event = serde_json::from_str(&event_json)
        .map_err(|_| Error::from_reason("invalid ledger event"))?;
    let result = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?
            .admit_run(reservation, event)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|e| Error::from_reason(e.to_string()))?;
    encode_json(&result)
}

#[napi]
pub async fn sqlite_reserve_run(path: String, input_json: String) -> Result<String> {
    let input = serde_json::from_str(&input_json)
        .map_err(|_| Error::from_reason("invalid run reservation"))?;
    let result = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?.reserve_run(input)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|e| Error::from_reason(e.to_string()))?;
    encode_json(&result)
}

#[napi]
pub async fn sqlite_save_checkpoint(path: String, input_json: String) -> Result<String> {
    let input =
        serde_json::from_str(&input_json).map_err(|_| Error::from_reason("invalid checkpoint"))?;
    let result = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?.save_checkpoint(input)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|e| Error::from_reason(e.to_string()))?;
    encode_json(&result)
}

#[napi]
pub async fn sqlite_latest_checkpoint(
    path: String,
    scope: String,
    aggregate: String,
) -> Result<String> {
    let result = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)?
            .latest_checkpoint(&scope, &aggregate)
    })
    .await
    .map_err(|_| Error::from_reason("ledger worker failed"))?
    .map_err(|e| Error::from_reason(e.to_string()))?;
    encode_json(&result)
}

#[napi]
pub fn run_create(identity_json: String) -> Result<String> {
    let identity: RunIdentity = serde_json::from_str(&identity_json)
        .map_err(|_| Error::from_reason("invalid run identity"))?;
    let run = RunLifecycle::new(identity).map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&run)
}

#[napi]
pub fn host_identity_contract_version() -> u32 {
    u32::from(HOST_IDENTITY_CONTRACT_VERSION)
}

#[napi]
pub fn validate_host_identity_context(context_json: String, now_ms: f64) -> Result<String> {
    let context: HostIdentityContext = serde_json::from_str(&context_json)
        .map_err(|_| Error::from_reason("invalid host identity context"))?;
    if !now_ms.is_finite() || now_ms < 0.0 || now_ms > u64::MAX as f64 {
        return Err(Error::from_reason("invalid validation timestamp"));
    }
    vectora_engine::harness::validate_host_identity_context(&context, now_ms as u64)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&context)
}

#[napi]
pub fn conversation_event_contract_version() -> u32 {
    u32::from(CONVERSATION_EVENT_CONTRACT_VERSION)
}

#[napi]
pub fn validate_conversation_event(event_json: String) -> Result<String> {
    let event: ConversationEvent = serde_json::from_str(&event_json)
        .map_err(|_| Error::from_reason("invalid conversation event"))?;
    event
        .validate()
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&event)
}

#[napi]
pub fn conversation_store_contract_version() -> u32 {
    u32::from(vectora_engine::storage::sqlite::CONVERSATION_STORE_CONTRACT_VERSION)
}

#[napi]
pub async fn sqlite_conversation_append_event(
    path: String,
    scope: String,
    draft_json: String,
) -> Result<String> {
    let draft: vectora_engine::storage::sqlite::ConversationEventDraft =
        serde_json::from_str(&draft_json)
            .map_err(|_| Error::from_reason("invalid conversation event draft"))?;
    let event = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)
            .map_err(vectora_engine::storage::sqlite::ConversationStoreError::from)?
            .append_conversation_event(&scope, draft)
    })
    .await
    .map_err(|_| Error::from_reason("conversation worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&event)
}

#[napi]
pub async fn sqlite_conversation_history(
    path: String,
    scope: String,
    conversation_id: String,
    cursor_json: Option<String>,
    limit: u32,
    tolerant: bool,
) -> Result<String> {
    let mode = if tolerant {
        vectora_engine::storage::sqlite::ConversationReadMode::Tolerant
    } else {
        vectora_engine::storage::sqlite::ConversationReadMode::Strict
    };
    let cursor: Option<vectora_engine::storage::sqlite::ConversationCursor> = cursor_json
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|_| Error::from_reason("invalid conversation cursor"))?;
    let page = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)
            .map_err(vectora_engine::storage::sqlite::ConversationStoreError::from)?
            .conversation_history_with_mode(&scope, &conversation_id, cursor.as_ref(), limit, mode)
    })
    .await
    .map_err(|_| Error::from_reason("conversation worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&page)
}

#[napi]
pub async fn sqlite_conversation_cursor_after_event(
    path: String,
    scope: String,
    conversation_id: String,
    event_id: String,
) -> Result<String> {
    let cursor = tokio::task::spawn_blocking(move || {
        vectora_engine::storage::sqlite::SqliteLedger::open_persistent(path)
            .map_err(vectora_engine::storage::sqlite::ConversationStoreError::from)?
            .conversation_cursor_after_event(&scope, &conversation_id, &event_id)
    })
    .await
    .map_err(|_| Error::from_reason("conversation worker failed"))?
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&cursor)
}

#[napi]
pub fn run_transition(lifecycle_json: String, next_status: String) -> Result<String> {
    let mut run: RunLifecycle = serde_json::from_str(&lifecycle_json)
        .map_err(|_| Error::from_reason("invalid run lifecycle snapshot"))?;
    let next_status: RunStatus = serde_json::from_value(serde_json::Value::String(next_status))
        .map_err(|_| Error::from_reason("unknown run status"))?;
    run.transition(next_status)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&run)
}

#[napi]
pub async fn sqlite_run_admit(
    path: String,
    scope: String,
    identity_json: String,
    request_json: String,
) -> Result<String> {
    let identity: RunIdentity = serde_json::from_str(&identity_json)
        .map_err(|_| Error::from_reason("invalid run identity"))?;
    let request = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid run admission request"))?;
    let admitted = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            vectora_engine::storage::sqlite_run::SqliteRunLifecycleStore::open(path, scope)
                .map_err(|error| error.to_string())?;
        store
            .admit(identity, request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("run store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&admitted)
}

#[napi]
pub async fn sqlite_run_sync_conversation_events(
    path: String,
    scope: String,
    conversation_id: String,
    run_id: String,
    timestamp_ms: i64,
) -> Result<String> {
    let timestamp_ms = u64::try_from(timestamp_ms)
        .map_err(|_| Error::from_reason("timestamp_ms must not be negative"))?;
    let events = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            vectora_engine::storage::sqlite_run::SqliteRunLifecycleStore::open(path, scope)
                .map_err(|error| error.to_string())?;
        store
            .sync_conversation_events(&conversation_id, &run_id, timestamp_ms)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("run store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&events)
}

#[napi]
pub async fn sqlite_run_load_latest(
    path: String,
    scope: String,
    run_id: String,
) -> Result<Option<String>> {
    let state = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let store = vectora_engine::storage::sqlite_run::SqliteRunLifecycleStore::open(path, scope)
            .map_err(|error| error.to_string())?;
        store
            .load_latest(&run_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("run store worker failed"))?
    .map_err(Error::from_reason)?;
    state.as_ref().map(encode_json).transpose()
}

#[napi]
pub async fn sqlite_run_transition(
    path: String,
    scope: String,
    state_json: String,
    next_status: String,
    operation_id: String,
) -> Result<String> {
    let state = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable run state"))?;
    let next_status: RunStatus = serde_json::from_value(serde_json::Value::String(next_status))
        .map_err(|_| Error::from_reason("unknown run status"))?;
    let transition = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            vectora_engine::storage::sqlite_run::SqliteRunLifecycleStore::open(path, scope)
                .map_err(|error| error.to_string())?;
        store
            .transition(&state, next_status, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("run store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&transition)
}

#[napi]
pub async fn sqlite_run_verify(
    path: String,
    scope: String,
    state_json: String,
    report_json: String,
    policy_json: String,
    operation_id: String,
) -> Result<String> {
    let state = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid durable run state"))?;
    let report = serde_json::from_str(&report_json)
        .map_err(|_| Error::from_reason("invalid verification report"))?;
    let policy = serde_json::from_str(&policy_json)
        .map_err(|_| Error::from_reason("invalid verification policy"))?;
    let verification = tokio::task::spawn_blocking(move || -> std::result::Result<_, String> {
        let mut store =
            vectora_engine::storage::sqlite_run::SqliteRunLifecycleStore::open(path, scope)
                .map_err(|error| error.to_string())?;
        store
            .verify(&state, report, policy, &operation_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| Error::from_reason("run store worker failed"))?
    .map_err(Error::from_reason)?;
    encode_json(&verification)
}

#[napi]
pub fn tool_contract_version() -> u32 {
    u32::from(TOOL_CONTRACT_VERSION)
}

#[napi]
pub fn tool_dispatch_contract_version() -> u32 {
    u32::from(TOOL_DISPATCH_CONTRACT_VERSION)
}

#[napi]
pub fn tool_policy_contract_version() -> u32 {
    u32::from(TOOL_POLICY_CONTRACT_VERSION)
}

#[napi]
pub fn authorize_tool_dispatch_json(
    lifecycle_json: String,
    completion_json: String,
    contracts_json: String,
    settings_json: String,
    snapshot_json: String,
    grants_json: String,
    now_ms: i64,
) -> Result<String> {
    let lifecycle: RunLifecycle = serde_json::from_str(&lifecycle_json)
        .map_err(|_| Error::from_reason("invalid run lifecycle"))?;
    let completion = serde_json::from_str(&completion_json)
        .map_err(|_| Error::from_reason("invalid chat completion"))?;
    let contracts: Vec<ToolContract> = serde_json::from_str(&contracts_json)
        .map_err(|_| Error::from_reason("invalid tool contracts"))?;
    let settings: ToolDispatchSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid dispatch settings"))?;
    let snapshot: PolicySnapshot = serde_json::from_str(&snapshot_json)
        .map_err(|_| Error::from_reason("invalid policy snapshot"))?;
    let grants: Vec<ApprovalGrant> = serde_json::from_str(&grants_json)
        .map_err(|_| Error::from_reason("invalid approval grants"))?;
    let now_ms =
        u64::try_from(now_ms).map_err(|_| Error::from_reason("now_ms must be non-negative"))?;
    let evaluation = authorize_tool_dispatch(
        &lifecycle,
        &completion,
        &contracts,
        settings,
        &snapshot,
        &grants,
        now_ms,
    )
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&evaluation)
}

#[napi]
#[allow(clippy::too_many_arguments)]
pub fn authorize_tool_dispatch_with_identity_json(
    lifecycle_json: String,
    completion_json: String,
    contracts_json: String,
    settings_json: String,
    snapshot_json: String,
    approvals_json: String,
    identity_json: String,
    now_ms: i64,
) -> Result<String> {
    let lifecycle: RunLifecycle = serde_json::from_str(&lifecycle_json)
        .map_err(|_| Error::from_reason("invalid run lifecycle"))?;
    let completion = serde_json::from_str(&completion_json)
        .map_err(|_| Error::from_reason("invalid chat completion"))?;
    let contracts: Vec<ToolContract> = serde_json::from_str(&contracts_json)
        .map_err(|_| Error::from_reason("invalid tool contracts"))?;
    let settings: ToolDispatchSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid dispatch settings"))?;
    let snapshot: PolicySnapshot = serde_json::from_str(&snapshot_json)
        .map_err(|_| Error::from_reason("invalid policy snapshot"))?;
    let approvals: Vec<ApprovalGrant> = serde_json::from_str(&approvals_json)
        .map_err(|_| Error::from_reason("invalid approval grants"))?;
    let identity: HostIdentityContext = serde_json::from_str(&identity_json)
        .map_err(|_| Error::from_reason("invalid host identity context"))?;
    let now_ms =
        u64::try_from(now_ms).map_err(|_| Error::from_reason("now_ms must be non-negative"))?;
    let evaluation = authorize_tool_dispatch_with_identity(
        &lifecycle,
        &completion,
        &contracts,
        settings,
        &snapshot,
        &approvals,
        &identity,
        now_ms,
    )
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&evaluation)
}

#[napi]
pub fn prepare_tool_dispatch_json(
    lifecycle_json: String,
    completion_json: String,
    contracts_json: String,
    settings_json: String,
) -> Result<String> {
    let lifecycle: RunLifecycle = serde_json::from_str(&lifecycle_json)
        .map_err(|_| Error::from_reason("invalid run lifecycle"))?;
    let completion = serde_json::from_str(&completion_json)
        .map_err(|_| Error::from_reason("invalid chat completion"))?;
    let contracts: Vec<ToolContract> = serde_json::from_str(&contracts_json)
        .map_err(|_| Error::from_reason("invalid tool contracts"))?;
    let settings: ToolDispatchSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid dispatch settings"))?;
    let dispatch = prepare_tool_dispatch(&lifecycle, &completion, &contracts, settings)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&dispatch)
}

#[napi]
pub fn tool_chat_definitions_json(contracts_json: String) -> Result<String> {
    let contracts: Vec<ToolContract> = serde_json::from_str(&contracts_json)
        .map_err(|_| Error::from_reason("invalid tool contracts"))?;
    let definitions =
        tool_chat_definitions(&contracts).map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&definitions)
}

#[napi]
pub fn validate_tool_result_output_json(contract_json: String, result_json: String) -> Result<()> {
    let contract: ToolContract = serde_json::from_str(&contract_json)
        .map_err(|_| Error::from_reason("invalid tool contract"))?;
    let result: ToolResult = serde_json::from_str(&result_json)
        .map_err(|_| Error::from_reason("invalid tool result"))?;
    validate_tool_result_output(&contract, &result)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn model_tool_loop_contract_version() -> u32 {
    u32::from(MODEL_TOOL_LOOP_CONTRACT_VERSION)
}

#[napi]
pub fn tool_result_contract_version() -> u32 {
    u32::from(TOOL_RESULT_CONTRACT_VERSION)
}

#[napi]
pub fn tool_result_to_chat_message(result_json: String) -> Result<String> {
    let result: ToolResult = serde_json::from_str(&result_json)
        .map_err(|_| Error::from_reason("invalid tool result"))?;
    encode_json(&result.to_chat_message())
}

#[napi]
pub fn model_tool_loop_start(
    run_id: String,
    turn_id: String,
    settings_json: String,
) -> Result<String> {
    let settings: ModelToolLoopSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid model-tool loop settings"))?;
    let state = ModelToolLoopState::new(run_id, turn_id, settings)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&state)
}

#[napi]
pub fn model_tool_loop_accept_model_turn(
    state_json: String,
    completion_json: String,
    dispatch_json: String,
) -> Result<String> {
    let state: ModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid model-tool loop state"))?;
    let completion = serde_json::from_str(&completion_json)
        .map_err(|_| Error::from_reason("invalid chat completion"))?;
    let dispatch: ToolDispatch = serde_json::from_str(&dispatch_json)
        .map_err(|_| Error::from_reason("invalid tool dispatch"))?;
    let transition = advance_model_turn(&state, completion, dispatch)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&transition)
}

#[napi]
pub fn model_tool_loop_submit_tool_result(
    state_json: String,
    result_json: String,
) -> Result<String> {
    let state: ModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid model-tool loop state"))?;
    let result: ToolResult = serde_json::from_str(&result_json)
        .map_err(|_| Error::from_reason("invalid tool result"))?;
    let transition = advance_tool_result(&state, result)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&transition)
}

#[napi]
pub fn model_tool_loop_recover(state_json: String) -> Result<String> {
    let state: ModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid model/tool loop state"))?;
    let transition =
        recover_model_tool_loop(&state).map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&transition)
}

#[napi]
pub fn model_tool_loop_cancel(state_json: String) -> Result<String> {
    let state: ModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid model/tool loop state"))?;
    let transition =
        cancel_model_tool_loop(&state).map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&transition)
}

#[napi]
pub fn model_tool_loop_reconcile_tool_result(
    state_json: String,
    result_json: String,
) -> Result<String> {
    let state: ModelToolLoopState = serde_json::from_str(&state_json)
        .map_err(|_| Error::from_reason("invalid model/tool loop state"))?;
    let result: ToolResult = serde_json::from_str(&result_json)
        .map_err(|_| Error::from_reason("invalid tool result"))?;
    let transition = reconcile_tool_result(&state, result)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&transition)
}

#[napi]
pub async fn embed(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_embedding_inputs(&settings_json, &request_json)?;
    let response = client
        .embed(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn fallback_embed(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_fallback_embedding_inputs(&settings_json, &request_json)?;
    let response = client
        .embed(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn rerank(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_rerank_inputs(&settings_json, &request_json)?;
    let response = client
        .rerank(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn fallback_rerank(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_fallback_rerank_inputs(&settings_json, &request_json)?;
    let response = client
        .rerank(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn transcribe_ephemeral(settings_json: String, request_json: String) -> Result<String> {
    let (settings, context) = split_media_context(&settings_json)?;
    let context = context.ok_or_else(|| {
        Error::from_reason("batch transcription requires a consumer media context")
    })?;
    let settings: TranscriptionClientSettings = serde_json::from_value(settings)
        .map_err(|_| Error::from_reason("invalid transcription settings"))?;
    let request: TranscriptionRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid transcription request"))?;
    let response = TranscriptionClient::new(settings)
        .map_err(|error| Error::from_reason(error.to_string()))?
        .transcribe_ephemeral(request, &context)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub fn image_generation_contract_version() -> u16 {
    vectora_engine::llm::image_generation::IMAGE_GENERATION_CONTRACT_VERSION
}

#[napi]
pub async fn generate_image(settings_json: String, request_json: String) -> Result<String> {
    let mut settings: serde_json::Value = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid client settings"))?;
    let context_value = settings
        .as_object_mut()
        .and_then(|settings| settings.remove("media_context"));
    let (context, store) = match context_value {
        Some(value) => {
            let (context, store) = binding_media_context_with_store(value)?;
            (Some(context), Some(store))
        }
        None => (None, None),
    };
    let provider: ImageGenerationClientSettings = serde_json::from_value(settings)
        .map_err(|_| Error::from_reason("invalid image generation settings"))?;
    let request: ImageGenerationRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid image generation request"))?;
    let response = ImageGenerationClient::new(provider)
        .map_err(|error| Error::from_reason(error.to_string()))?
        .generate(request, context.as_ref())
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let generated = store
        .map(|store| {
            store
                .generated
                .lock()
                .map(|mut assets| std::mem::take(&mut *assets))
                .map_err(|_| Error::from_reason("media store unavailable"))
        })
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .map(|(asset_id, bytes)| {
            serde_json::json!({"asset_id": asset_id, "bytes_base64": STANDARD.encode(bytes)})
        })
        .collect::<Vec<_>>();
    encode_json(&serde_json::json!({"response": response, "stored_assets": generated}))
}

#[napi]
pub async fn chat_complete(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_inputs(&settings_json, &request_json, false)?;
    let completion = match client.complete(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    serde_json::to_string(&completion).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub async fn llama_server_health(settings_json: String) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let health = client
        .health()
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&health)
}

#[napi]
pub async fn llama_server_embed(settings_json: String, request_json: String) -> Result<String> {
    let settings: LlamaServerSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid llama-server settings"))?;
    let request: EmbeddingRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid embedding request"))?;
    let client =
        LlamaServerClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    let response = client
        .embed(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn llama_server_embed_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, context) = parse_llama_server_inputs(&settings_json, None, false)?;
    let context = context.ok_or_else(|| {
        Error::from_reason("ephemeral embeddings require a consumer media context")
    })?;
    let request: EphemeralLlamaServerEmbeddingRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid ephemeral embedding request"))?;
    let response = client
        .embed_ephemeral(request, &context)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn llama_server_rerank_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, context) = parse_llama_server_inputs(&settings_json, None, false)?;
    let context = context
        .ok_or_else(|| Error::from_reason("ephemeral rerank requires a consumer media context"))?;
    let request: EphemeralLlamaServerRerankRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid ephemeral rerank request"))?;
    let response = client
        .rerank_ephemeral(request, &context)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn llama_server_models(settings_json: String) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let models = client
        .models()
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&models)
}

#[napi]
pub fn llama_server_model_media_capabilities(model_json: String) -> Result<String> {
    let model: LlamaServerModel = serde_json::from_str(&model_json)
        .map_err(|_| Error::from_reason("invalid llama-server model"))?;
    serde_json::to_string(&model.gateway_media_metadata())
        .map_err(|_| Error::from_reason("could not encode llama-server model capabilities"))
}

#[napi]
pub async fn llama_server_decide(settings_json: String, request_json: String) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: DecisionRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid decision request"))?;
    let response = client
        .decide(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn llama_server_decide_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, context) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: EphemeralDecisionRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid ephemeral decision request"))?;
    let response = match context.as_ref() {
        Some(context) => client.decide_ephemeral_with_context(request, context).await,
        None => client.decide_ephemeral(request).await,
    }
    .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

#[napi]
pub async fn laya_health(settings_json: String) -> Result<String> {
    let settings: LayaSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid Laya settings"))?;
    let client =
        LayaClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    let health = client
        .health()
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&health)
}

#[napi]
pub async fn decision_evaluate(
    config_json: String,
    purpose_json: String,
    request_json: String,
) -> Result<String> {
    let config = serde_json::from_str(&config_json)
        .map_err(|_| Error::from_reason("invalid decision configuration"))?;
    let purpose = serde_json::from_str(&purpose_json)
        .map_err(|_| Error::from_reason("invalid decision purpose"))?;
    let request = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid decision request"))?;
    let coordinator = vectora_engine::decisions::DecisionCoordinator::new(config)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&coordinator.evaluate(purpose, request).await)
}

#[napi]
pub async fn laya_decide(settings_json: String, request_json: String) -> Result<String> {
    let settings: LayaSettings = serde_json::from_str(&settings_json)
        .map_err(|_| Error::from_reason("invalid Laya settings"))?;
    let client =
        LayaClient::new(settings).map_err(|error| Error::from_reason(error.to_string()))?;
    let request: DecisionRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid decision request"))?;
    let response = client
        .decide(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    encode_json(&response)
}

fn speech_json(response: vectora_engine::chat::SpeechResponse) -> Result<String> {
    serde_json::to_string(&serde_json::json!({
        "audio_base64": STANDARD.encode(response.audio),
        "content_type": response.content_type,
        "format": response.format,
        "sample_rate_hz": response.sample_rate_hz,
    }))
    .map_err(|_| Error::from_reason("could not encode speech response"))
}

#[napi]
pub async fn llama_server_synthesize(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: SpeechRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid speech request"))?;
    speech_json(
        client
            .synthesize(request)
            .await
            .map_err(|error| Error::from_reason(error.to_string()))?,
    )
}

#[napi]
pub async fn llama_server_synthesize_native(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: NativeSpeechRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid native speech request"))?;
    speech_json(
        client
            .synthesize_native(request)
            .await
            .map_err(|error| Error::from_reason(error.to_string()))?,
    )
}

#[napi]
pub async fn llama_server_synthesize_native_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: EphemeralNativeSpeechRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid ephemeral native speech request"))?;
    speech_json(
        client
            .synthesize_native_ephemeral(request)
            .await
            .map_err(|error| Error::from_reason(error.to_string()))?,
    )
}

fn register_realtime_session(session: RealtimeSession) -> Result<String> {
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (event_tx, event_rx) = mpsc::channel(8);
    let (command_tx, mut command_rx) = mpsc::channel::<String>(8);
    let task_id = id.clone();
    let task = tokio::spawn(async move {
        let mut session = session;
        loop {
            tokio::select! {
                command = command_rx.recv() => {
                    let Some(command) = command else { break };
                    let value: Result<serde_json::Value> = serde_json::from_str(&command).map_err(|_| Error::from_reason("invalid realtime command"));
                    let value = match value { Ok(value) => value, Err(error) => { let _ = event_tx.send(Err(error)).await; break; } };
                    let close = value.get("op").and_then(serde_json::Value::as_str) == Some("close");
                    let result = match value.get("op").and_then(serde_json::Value::as_str) {
                        Some("audio") => {
                            let encoded = value.get("audio_base64").and_then(serde_json::Value::as_str);
                            match encoded.and_then(|encoded| STANDARD.decode(encoded).ok()) {
                                Some(bytes) => session.send_pcm16(&bytes).await.map_err(|e| Error::from_reason(e.to_string())),
                                None => Err(Error::from_reason("invalid PCM16 base64")),
                            }
                        }
                        Some("commit") => session.commit_audio(value.get("final").and_then(serde_json::Value::as_bool).unwrap_or(false)).await.map_err(|e| Error::from_reason(e.to_string())),
                        Some("event") => match value.get("event") {
                            Some(event) => session.send_event(event.clone()).await.map_err(|e| Error::from_reason(e.to_string())),
                            None => Err(Error::from_reason("missing realtime event")),
                        },
                        Some("close") => session.close().await.map_err(|e| Error::from_reason(e.to_string())),
                        _ => Err(Error::from_reason("unknown realtime command")),
                    };
                    if let Err(error) = result { let _ = event_tx.send(Err(error)).await; break; }
                    if close { break; }
                }
                event = session.receive() => match event {
                    Ok(Some(event)) => {
                        let serialized = serde_json::to_string(&event).map_err(|_| Error::from_reason("could not encode realtime event"));
                        if event_tx.send(serialized).await.is_err() { break; }
                    }
                    Ok(None) => break,
                    Err(error) => { let _ = event_tx.send(Err(Error::from_reason(error.to_string()))).await; break; }
                }
            }
        }
        if let Ok(mut senders) = realtime_senders().lock() {
            senders.remove(&task_id);
        }
    });
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(
            id.clone(),
            StreamState {
                receiver: Arc::new(tokio::sync::Mutex::new(event_rx)),
                abort: task.abort_handle(),
            },
        );
    realtime_senders()
        .lock()
        .map_err(|_| Error::from_reason("realtime registry unavailable"))?
        .insert(id.clone(), command_tx);
    Ok(id)
}

fn register_speech_stream(mut speech: SpeechStream) -> Result<String> {
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let info = speech.info().clone();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        loop {
            let item = match speech.next_chunk().await {
                Ok(Some(bytes)) => serde_json::to_string(&serde_json::json!({
                    "audio_base64": STANDARD.encode(bytes),
                }))
                .map_err(|_| Error::from_reason("could not encode speech chunk")),
                Ok(None) => break,
                Err(error) => Err(Error::from_reason(error.to_string())),
            };
            let failed = item.is_err();
            if sender.send(item).await.is_err() {
                break;
            }
            if failed {
                break;
            }
        }
    });
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(
            id.clone(),
            StreamState {
                receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
                abort: task.abort_handle(),
            },
        );
    serde_json::to_string(&serde_json::json!({ "id": id, "info": info }))
        .map_err(|_| Error::from_reason("could not encode speech stream metadata"))
}

#[napi]
pub async fn llama_server_synthesize_stream(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: SpeechRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid speech request"))?;
    let stream = client
        .synthesize_stream(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    register_speech_stream(stream)
}

#[napi]
pub async fn llama_server_synthesize_native_stream(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: NativeSpeechRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid native speech request"))?;
    let stream = client
        .synthesize_native_stream(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    register_speech_stream(stream)
}

#[napi]
pub async fn llama_server_synthesize_native_stream_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: EphemeralNativeSpeechRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid ephemeral native speech request"))?;
    let stream = client
        .synthesize_native_stream_ephemeral(request)
        .await
        .map_err(|error| Error::from_reason(error.to_string()))?;
    register_speech_stream(stream)
}

#[napi]
pub async fn llama_server_realtime_start(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, _, _) = parse_llama_server_inputs(&settings_json, None, false)?;
    let request: RealtimeSessionRequest = serde_json::from_str(&request_json)
        .map_err(|_| Error::from_reason("invalid realtime session request"))?;
    let session = client
        .connect_realtime(request)
        .await
        .map_err(|e| Error::from_reason(e.to_string()))?;
    register_realtime_session(session)
}

#[napi]
pub async fn llama_server_realtime_send(session_id: String, command_json: String) -> Result<()> {
    let sender = realtime_senders()
        .lock()
        .map_err(|_| Error::from_reason("realtime registry unavailable"))?
        .get(&session_id)
        .cloned()
        .ok_or_else(|| Error::from_reason("realtime session is closed"))?;
    sender
        .send(command_json)
        .await
        .map_err(|_| Error::from_reason("realtime session is closed"))
}

#[napi]
pub async fn llama_server_chat_complete(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request, media) =
        parse_llama_server_inputs(&settings_json, Some(&request_json), false)?;
    let request = request.ok_or_else(|| Error::from_reason("missing chat request"))?;
    let completion = match media {
        Some(context) => client.complete_with_media(request, &context).await,
        None => client.complete(request).await,
    };
    match completion {
        Ok(value) => encode_json(&value),
        Err(error) => Ok(chat_failure(error)),
    }
}

#[napi]
pub async fn llama_server_chat_complete_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request, media) =
        parse_llama_server_inputs(&settings_json, Some(&request_json), true)?;
    let request = request.ok_or_else(|| Error::from_reason("missing chat request"))?;
    let completion = match media {
        Some(context) => client.complete_with_media(request, &context).await,
        None => client.complete(request).await,
    };
    match completion {
        Ok(value) => encode_json(&value),
        Err(error) => Ok(chat_failure(error)),
    }
}

fn register_llama_server_stream(stream: ChatStream) -> Result<String> {
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    let state = StreamState {
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        abort: task.abort_handle(),
    };
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(id.clone(), state);
    Ok(id)
}

#[napi]
pub async fn llama_server_chat_stream_start(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    llama_server_stream_start_impl(settings_json, request_json, false).await
}

#[napi]
pub async fn llama_server_chat_stream_start_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    llama_server_stream_start_impl(settings_json, request_json, true).await
}

async fn llama_server_stream_start_impl(
    settings_json: String,
    request_json: String,
    ephemeral: bool,
) -> Result<String> {
    let (client, request, media) =
        parse_llama_server_inputs(&settings_json, Some(&request_json), ephemeral)?;
    let request = request.ok_or_else(|| Error::from_reason("missing chat request"))?;
    let stream = match media {
        Some(context) => client.stream_with_media(request, &context).await,
        None => client.stream(request).await,
    };
    match stream {
        Ok(stream) => register_llama_server_stream(stream),
        Err(error) => Ok(chat_failure(error)),
    }
}

#[napi]
pub async fn chat_complete_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_inputs(&settings_json, &request_json, true)?;
    let completion = match client.complete(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    serde_json::to_string(&completion).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub async fn chat_stream_start(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_inputs(&settings_json, &request_json, false)?;
    let stream = match client.stream(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    let state = StreamState {
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        abort: task.abort_handle(),
    };
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(id.clone(), state);
    Ok(id)
}

#[napi]
pub async fn chat_stream_start_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_inputs(&settings_json, &request_json, true)?;
    let stream = match client.stream(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    let state = StreamState {
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        abort: task.abort_handle(),
    };
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(id.clone(), state);
    Ok(id)
}

#[napi]
pub async fn chat_stream_next(id: String) -> Result<Option<String>> {
    let receiver = streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .get(&id)
        .map(|state| Arc::clone(&state.receiver))
        .ok_or_else(|| Error::from_reason("chat stream is closed"))?;
    let result = receiver.lock().await.recv().await;
    match result {
        Some(Ok(event)) => Ok(Some(event)),
        Some(Err(error)) => Err(error),
        None => {
            streams()
                .lock()
                .map_err(|_| Error::from_reason("stream registry unavailable"))?
                .remove(&id);
            Ok(None)
        }
    }
}

#[napi]
pub fn chat_stream_cancel(id: String) -> Result<()> {
    let state = streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .remove(&id);
    if let Some(state) = state {
        state.abort.abort();
    }
    Ok(())
}

#[napi]
pub async fn native_chat_complete(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_native_inputs(&settings_json, &request_json, false)?;
    let completion = match client.complete(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    serde_json::to_string(&completion).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub async fn native_chat_complete_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_native_inputs(&settings_json, &request_json, true)?;
    let completion = match client.complete(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    serde_json::to_string(&completion).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub async fn native_chat_stream_start(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_native_inputs(&settings_json, &request_json, false)?;
    let stream = match client.stream(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    let state = StreamState {
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        abort: task.abort_handle(),
    };
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(id.clone(), state);
    Ok(id)
}

#[napi]
pub async fn native_chat_stream_start_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_native_inputs(&settings_json, &request_json, true)?;
    let stream = match client.stream(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    let state = StreamState {
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        abort: task.abort_handle(),
    };
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(id.clone(), state);
    Ok(id)
}

#[napi]
pub async fn fallback_chat_complete(settings_json: String, request_json: String) -> Result<String> {
    let (client, request) = parse_fallback_inputs(&settings_json, &request_json, false)?;
    let completion = match client.complete(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    serde_json::to_string(&completion).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub async fn fallback_chat_complete_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_fallback_inputs(&settings_json, &request_json, true)?;
    let completion = match client.complete(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    serde_json::to_string(&completion).map_err(|_| Error::from_reason("could not encode response"))
}

#[napi]
pub async fn fallback_chat_stream_start(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_fallback_inputs(&settings_json, &request_json, false)?;
    let stream = match client.stream(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(
            id.clone(),
            StreamState {
                receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
                abort: task.abort_handle(),
            },
        );
    Ok(id)
}

#[napi]
pub async fn fallback_chat_stream_start_ephemeral(
    settings_json: String,
    request_json: String,
) -> Result<String> {
    let (client, request) = parse_fallback_inputs(&settings_json, &request_json, true)?;
    let stream = match client.stream(request).await {
        Ok(value) => value,
        Err(error) => return Ok(chat_failure(error)),
    };
    let id = NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed).to_string();
    let (sender, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            let serialized = serialize_chat_event(item);
            if sender.send(serialized).await.is_err() || failed {
                break;
            }
        }
    });
    let state = StreamState {
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        abort: task.abort_handle(),
    };
    streams()
        .lock()
        .map_err(|_| Error::from_reason("stream registry unavailable"))?
        .insert(id.clone(), state);
    Ok(id)
}
