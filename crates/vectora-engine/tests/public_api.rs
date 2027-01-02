//! API pública da fachada: cada caminho `vectora_engine::<modulo>` do
//! inventário continua importável e os tipos principais continuam
//! utilizáveis por um consumidor externo. Compilar já é parte da
//! prova; os usos abaixo exercitam operações puras de cada módulo.

use std::collections::BTreeMap;
use std::time::Duration;

fn assert_type<T>() {}

#[test]
fn facade_registry_types_are_reexported() {
    assert_type::<vectora_engine::Registry>();
    assert_type::<vectora_engine::ModuleDescriptor>();
    assert_type::<vectora_engine::Capability>();
    assert_type::<vectora_engine::CapabilityState>();
    assert_type::<vectora_engine::RegistryError>();
    assert_type::<vectora_engine::Summary>();
    let registry = vectora_engine::registry();
    assert!(registry.module("chat").is_some());
    assert!(!vectora_engine::VERSION.is_empty());
}

#[test]
fn acp_public_api() {
    use vectora_engine::acp::{self, AcpContent, AcpError, AcpPrompt};
    assert_type::<AcpError>();
    assert_eq!(acp::ACP_PROTOCOL_VERSION, 1);
    let prompt = AcpPrompt {
        session_id: "s1".into(),
        prompt: vec![AcpContent::Text {
            text: "olá".into()
        }],
    };
    assert_eq!(prompt.text().unwrap(), "olá");
    assert!(acp::initialize(&serde_json::json!({"protocolVersion": 1})).is_ok());
}

#[test]
fn chat_public_api() {
    use vectora_engine::chat::{
        self, ChatCompletion, ChatError, ChatEvent, ChatRequest, ContentPart, FallbackChatClient,
        MediaExecutionContext, MediaKind, Message, MessageContent, MessageRole, NativeChatClient,
        OpenAiCompatibleClient, SpeechRequest, ToolCall, TurnAccumulator,
    };
    assert_type::<ChatCompletion>();
    assert_type::<ChatError>();
    assert_type::<ChatEvent>();
    assert_type::<ChatRequest>();
    assert_type::<FallbackChatClient>();
    assert_type::<MediaExecutionContext>();
    assert_type::<NativeChatClient>();
    assert_type::<OpenAiCompatibleClient>();
    assert_type::<SpeechRequest>();
    assert_type::<ToolCall>();
    assert_type::<TurnAccumulator>();
    let message = Message {
        role: MessageRole::User,
        content: MessageContent::Text("olá".into()),
        tool_calls: Vec::new(),
        tool_call_id: None,
        name: None,
        is_error: false,
    };
    assert_eq!(message.role, MessageRole::User);
    assert!(matches!(
        MessageContent::Parts(vec![ContentPart::Text { text: "x".into() }]),
        MessageContent::Parts(_)
    ));
    assert_eq!(
        chat::classify(b"\x89PNG\r\n\x1a\nrestante", None).kind,
        MediaKind::Image
    );
}

#[test]
fn context_window_public_api() {
    use vectora_engine::chat::{Message, MessageContent, MessageRole};
    use vectora_engine::context_window::{
        ContextBudget, ContextProjection, ContextSnapshot, ContextWindowError, project_context,
    };
    assert_type::<ContextProjection>();
    assert_type::<ContextSnapshot>();
    assert_type::<ContextWindowError>();
    let messages = vec![Message {
        role: MessageRole::User,
        content: MessageContent::Text("olá".into()),
        tool_calls: Vec::new(),
        tool_call_id: None,
        name: None,
        is_error: false,
    }];
    let projection = project_context(
        &messages,
        ContextBudget {
            window_tokens: 100,
            reserved_output_tokens: 10,
        },
        |_| 1,
    )
    .unwrap();
    assert_eq!(projection.retained_indices, vec![0]);
}

#[test]
fn decisions_public_api() {
    use vectora_engine::decisions::{
        DecisionConfig, DecisionCoordinator, DecisionEvaluation, choice_request, noul_request,
        score_request,
    };
    assert_type::<DecisionConfig>();
    assert_type::<DecisionCoordinator>();
    assert_type::<DecisionEvaluation>();
    let choice = choice_request(
        serde_json::json!({"state": 1}),
        "qual?",
        BTreeMap::from([("a".into(), serde_json::json!("A"))]),
    );
    assert_eq!(choice.questions.len(), 1);
    assert_eq!(
        score_request(serde_json::json!({}), "nota?", vec![serde_json::json!(1)])
            .questions
            .len(),
        1
    );
    assert_eq!(
        noul_request(serde_json::json!({}), "sim?").questions.len(),
        1
    );
}

#[test]
fn delegation_public_api() {
    use vectora_engine::delegation::{
        DelegatedRun, DelegationError, DelegationLimits, DelegationStatus, DelegationTree,
        child_run_id,
    };
    assert_type::<DelegatedRun>();
    assert_type::<DelegationError>();
    assert_type::<DelegationStatus>();
    assert_type::<DelegationTree>();
    let limits = DelegationLimits {
        max_children_running: 2,
        max_depth: 3,
        total_budget: 100,
    };
    assert_eq!(limits.max_depth, 3);
    assert_eq!(child_run_id("root", "child"), child_run_id("root", "child"));
    assert_ne!(child_run_id("root", "a"), child_run_id("root", "b"));
}

#[test]
fn delegation_supervisor_public_api() {
    use vectora_engine::delegation_supervisor::{
        ChildOutcome, ChildRunExecutor, DelegationSupervisor, SupervisorError,
    };
    assert_type::<ChildOutcome>();
    assert_type::<DelegationSupervisor<()>>();
    assert_type::<SupervisorError>();
    let _ = std::any::type_name::<dyn ChildRunExecutor>;
}

#[test]
fn harness_public_api() {
    use vectora_engine::harness::{
        ConversationEvent, ModelToolLoopState, PolicySnapshot, RunIdentity, RunLifecycle,
        RunStatus, ToolRegistry, VerificationReport, authorize_tool_dispatch,
        evaluate_verification, prepare_tool_dispatch,
    };
    assert_type::<ConversationEvent>();
    assert_type::<ModelToolLoopState>();
    assert_type::<PolicySnapshot>();
    assert_type::<ToolRegistry>();
    assert_type::<VerificationReport>();
    let _ = authorize_tool_dispatch;
    let _ = evaluate_verification;
    let _ = prepare_tool_dispatch;
    let identity: RunIdentity = serde_json::from_value(serde_json::json!({
        "contract_version": vectora_engine::harness::RUN_CONTRACT_VERSION,
        "run_id": "run-1",
        "idempotency_key": "key-1",
        "thread_id": "thread-1",
        "turn_id": "turn-1"
    }))
    .unwrap();
    let lifecycle = RunLifecycle::new(identity).unwrap();
    assert_eq!(lifecycle.status, RunStatus::Planned);
}

#[test]
fn llm_public_api() {
    use vectora_engine::llm::{
        LlmError,
        embeddings::{EmbeddingClient, EmbeddingRequest, FallbackEmbeddingClient},
        image_generation::{ImageGenerationClient, ImageGenerationRequest},
        rerank::{FallbackRerankClient, RerankClient, RerankRequest},
        transcription::{TranscriptionClient, TranscriptionRequest},
    };
    assert_type::<LlmError>();
    assert_type::<EmbeddingClient>();
    assert_type::<EmbeddingRequest>();
    assert_type::<FallbackEmbeddingClient>();
    assert_type::<ImageGenerationClient>();
    assert_type::<ImageGenerationRequest>();
    assert_type::<FallbackRerankClient>();
    assert_type::<RerankClient>();
    assert_type::<RerankRequest>();
    assert_type::<TranscriptionClient>();
    assert_type::<TranscriptionRequest>();
}

#[test]
fn mcp_public_api() {
    use vectora_engine::mcp::{
        HttpTransport, McpClient, McpError, ReconnectingMcpClient, RemotePrompt, RemoteResource,
        RemoteTool, StdioTransport,
    };
    assert_type::<McpClient<StdioTransport>>();
    assert_type::<McpError>();
    assert_type::<ReconnectingMcpClient<(), ()>>();
    assert_type::<RemotePrompt>();
    assert_type::<RemoteResource>();
    assert_type::<RemoteTool>();
    assert!(HttpTransport::new("https://example.com/mcp", None).is_ok());
    assert!(HttpTransport::new("ftp://example.com/mcp", None).is_err());
}

#[test]
fn oauth_public_api() {
    use vectora_engine::oauth::{
        CredentialScope, DeviceAuthorization, OAuthConfig, OAuthError, OAuthManager, OAuthToken,
        TokenStore,
    };
    assert_type::<DeviceAuthorization>();
    assert_type::<OAuthConfig>();
    assert_type::<OAuthError>();
    assert_type::<OAuthToken>();
    assert_type::<OAuthManager<()>>();
    let _ = std::any::type_name::<dyn TokenStore>;
    let scope = CredentialScope {
        user: "user".into(),
        integration: "integration".into(),
    };
    assert_eq!(scope.integration, "integration");
}

#[test]
fn services_public_api() {
    use vectora_engine::services::{
        EncryptedBackup, LibraryKind, LibraryStore, McpRegistry, MemoryBucket, ServicesClient,
        ServicesError, ServicesSession, SqliteSyncStore, reconcile_resources,
    };
    assert_type::<EncryptedBackup>();
    assert_type::<LibraryStore>();
    assert_type::<McpRegistry>();
    assert_type::<MemoryBucket>();
    assert_type::<ServicesError>();
    assert_type::<ServicesSession>();
    assert_type::<SqliteSyncStore>();
    let _ = reconcile_resources;
    assert_eq!(LibraryKind::Skills, LibraryKind::Skills);
    assert!(
        ServicesClient::new(
            "https://example.com",
            "token".into(),
            Duration::from_secs(1)
        )
        .is_ok()
    );
    assert!(
        ServicesClient::new("http://example.com", "token".into(), Duration::from_secs(1)).is_err()
    );
}

#[test]
fn skill_store_public_api() {
    use vectora_engine::skill_store::{
        InstalledSkill, SkillOrigin, SkillSnapshot, SkillStoreError, SqliteSkillStore,
    };
    assert_type::<InstalledSkill>();
    assert_type::<SkillSnapshot>();
    assert_type::<SkillStoreError>();
    assert_type::<SqliteSkillStore>();
    let origin = SkillOrigin {
        source: "library".into(),
        revision: "1".into(),
        signature: None,
    };
    assert_eq!(origin.source, "library");
}

#[test]
fn skills_public_api() {
    use vectora_engine::skills::{
        PackageKind, SkillError, SkillPackage, SkillRegistry, validate_installed_skills,
    };
    assert_type::<SkillError>();
    assert_type::<SkillRegistry>();
    let _ = validate_installed_skills;
    let package = SkillPackage::from_markdown(
        "---\nname: exemplo\ndescription: Exemplo\nversion: 1.0.0\n---\nFaça algo.\n",
        PackageKind::Skill,
    );
    assert!(package.is_ok(), "{package:?}");
}

#[test]
fn storage_public_api() {
    use vectora_engine::storage::{
        GraphBackend, KvBackend, PubSubBackend, QueueBackend, SqlBackend, StorageError,
        StorageScope, StorageSelection, VectorBackend,
        capabilities::StorageCapabilities,
        graph::FalkorDbStore,
        messaging::{RedisPubSub, RedisStore, RedisStreamQueue},
        postgres::PostgresLedger,
        resilient_ledger::ResilientLedger,
        sqlite::SqliteLedger,
        vector::LanceDbStore,
    };
    assert_type::<StorageCapabilities>();
    assert_type::<StorageError>();
    assert_type::<FalkorDbStore>();
    assert_type::<RedisStreamQueue>();
    assert_type::<RedisPubSub>();
    assert_type::<RedisStore>();
    assert_type::<PostgresLedger>();
    assert_type::<ResilientLedger>();
    assert_type::<SqliteLedger>();
    assert_type::<LanceDbStore>();
    let selection = StorageSelection {
        contract_version: vectora_engine::storage::STORAGE_CONTRACT_VERSION,
        sql: Some(SqlBackend::Sqlite),
        vector: Some(VectorBackend::LanceDb),
        kv: Some(KvBackend::Redis),
        queue: Some(QueueBackend::RedisStreams),
        pubsub: Some(PubSubBackend::Redis),
        graph: Some(GraphBackend::Falkordb),
    };
    assert!(selection.validate().is_ok());
    assert_eq!(selection.capabilities().backends.len(), 6);
    assert!(
        StorageScope {
            namespace: "scope".into()
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn workspace_public_api() {
    use vectora_engine::workspace::{Workspace, WorkspaceEdit, contracts, is_tool, test_contract};
    assert_type::<Workspace>();
    let edit = WorkspaceEdit {
        path: "file.txt".into(),
        expected_sha256: None,
        content: "novo".into(),
    };
    assert_eq!(edit.content, "novo");
    assert!(is_tool("workspace_read"));
    assert!(contracts().iter().any(|tool| tool.name == "workspace_read"));
    assert_eq!(test_contract().name, "workspace_test");
}

#[test]
fn workspace_sandbox_public_api() {
    use vectora_engine::workspace_sandbox::{
        SandboxError, SandboxPolicy, SandboxRequest, SandboxResult,
    };
    assert_type::<SandboxError>();
    assert_type::<SandboxResult>();
    let policy = SandboxPolicy {
        executables: ["/usr/bin/cat".into()].into_iter().collect(),
        timeout_ms: 5_000,
        cpu_seconds: 2,
        memory_bytes: 128 * 1024 * 1024,
        output_bytes: 4096,
    };
    let request = SandboxRequest {
        executable: "/usr/bin/cat".into(),
        arguments: vec!["file.txt".into()],
        files: vec!["file.txt".into()],
    };
    assert!(policy.executables.contains(&request.executable));
}
