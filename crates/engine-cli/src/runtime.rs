//! Host adapters for the Engine model/tool state machine.
use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, IsTerminal, Write},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::StreamExt;
use vectora_engine::{
    chat::{
        ChatEventKind, ChatRequest, Message, MessageRole, TurnAccumulator, TurnAccumulatorSettings,
    },
    harness::{
        ApprovalGrant, ApprovalMode, ModelToolLoopAction, ModelToolLoopSettings, PolicySnapshot,
        RUN_CONTRACT_VERSION, ResourceRule, RunIdentity, RunLifecycle, RunStatus,
        TOOL_CONTRACT_VERSION, TOOL_POLICY_CONTRACT_VERSION, TOOL_RESULT_CONTRACT_VERSION,
        ToolAuthorizationDecision, ToolContract, ToolDecision, ToolDispatchSettings, ToolEffect,
        ToolEffectState, ToolIdempotency, ToolResult, ToolResultPart, ToolResultStatus,
        authorize_tool_dispatch_with_resources, tool_chat_definitions, validate_tool_result_output,
    },
    mcp::{HttpTransport, McpError, ReconnectingMcpClient, StdioTransport},
    services::RegisteredTransport,
    storage::sqlite_loop::{ProviderAttemptPhase, ProviderAttemptRecord, SqliteModelToolLoopStore},
};

use super::{ChatClient, ChatConfig, McpServerConfig, execute_tool, tool_definition, workspace};

fn calculator_contract() -> ToolContract {
    let definition = tool_definition();
    ToolContract {
        contract_version: TOOL_CONTRACT_VERSION,
        schema_version: "1".into(),
        name: definition.name,
        description: definition.description,
        input_schema: definition.parameters,
        output_schema: None,
        required_capability: "calculator".into(),
        timeout_ms: 1000,
        effect: ToolEffect::ReadOnly,
        idempotency: ToolIdempotency::Idempotent,
    }
}

type McpConnector = Box<dyn Fn() -> Result<RegisteredTransport, McpError> + Send + Sync>;
type HostMcpClient = ReconnectingMcpClient<RegisteredTransport, McpConnector>;

/// Only explicitly registered read-only tools are exposed to the model.
pub(crate) struct ToolRegistry {
    contracts: Vec<ToolContract>,
    clients: Vec<HostMcpClient>,
    owners: BTreeMap<String, usize>,
    workspace: Option<workspace::Workspace>,
    executables: std::collections::BTreeSet<std::path::PathBuf>,
}

impl ToolRegistry {
    pub(crate) async fn for_config(config: &super::Config) -> Result<Self, Box<dyn Error>> {
        if (config.workspace_writes || !config.workspace_executables.is_empty())
            && config.workspace.is_none()
        {
            return Err("configure a raiz do workspace primeiro".into());
        }
        if config.workspace_executables.iter().any(|p| {
            !p.starts_with("/usr/bin")
                || p.components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
        }) {
            return Err("executáveis devem estar em /usr/bin".into());
        }
        let mut registry = Self::open(&config.mcp, config.workspace.as_deref()).await?;
        if config.workspace_writes {
            registry
                .contracts
                .extend(vectora_engine::workspace::editing_contracts());
        }
        if !config.workspace_executables.is_empty() {
            registry
                .contracts
                .push(vectora_engine::workspace::test_contract());
            registry.executables = config.workspace_executables.clone();
        }
        Ok(registry)
    }
    pub(crate) async fn open(
        configs: &[McpServerConfig],
        root: Option<&Path>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut registry = Self {
            contracts: vec![calculator_contract()],
            clients: Vec::new(),
            owners: BTreeMap::new(),
            workspace: root.map(workspace::Workspace::open).transpose()?,
            executables: Default::default(),
        };
        if registry.workspace.is_some() {
            registry.contracts.extend(workspace::contracts());
        }
        for config in configs {
            let connect: McpConnector = if let Some(url) = &config.http_url {
                if !config.program.is_empty() || !config.args.is_empty() {
                    return Err("MCP: escolha HTTP ou stdio".into());
                }
                let url = url.clone();
                let bearer_env = config.bearer_env.clone();
                Box::new(move || {
                    let bearer = bearer_env
                        .as_ref()
                        .map(|name| std::env::var(name).map_err(|_| McpError::Authentication))
                        .transpose()?;
                    HttpTransport::new(&url, bearer).map(RegisteredTransport::Http)
                })
            } else {
                if config.program.is_empty() || config.bearer_env.is_some() {
                    return Err("MCP stdio: programa obrigatório e bearer indisponível".into());
                }
                let program = config.program.clone();
                let args = config.args.clone();
                Box::new(move || {
                    StdioTransport::spawn(&program, &args)
                        .map(|transport| RegisteredTransport::Stdio(Box::new(transport)))
                })
            };
            let client = ReconnectingMcpClient::open(connect, Duration::from_secs(30)).await?;
            let tools = client.catalog();
            for name in &config.tools {
                if registry
                    .contracts
                    .iter()
                    .any(|contract| &contract.name == name)
                {
                    return Err(format!("duplicate tool name: {name}").into());
                }
                let tool = tools
                    .get(name)
                    .ok_or_else(|| format!("MCP tool not found: {name}"))?;
                registry.owners.insert(name.clone(), registry.clients.len());
                registry.contracts.push(tool.contract(
                    "mcp.invoke".into(),
                    ToolEffect::ExternalEffect,
                    30_000,
                ));
            }
            registry.clients.push(client);
        }
        tool_chat_definitions(&registry.contracts)?;
        Ok(registry)
    }

    pub(crate) fn contracts(&self) -> &[ToolContract] {
        &self.contracts
    }

    pub(crate) async fn close(&self) {
        for client in &self.clients {
            let _ = client.close().await;
        }
    }

    async fn execute(
        &self,
        decision: &ToolDecision,
    ) -> Result<(ToolResultStatus, String), Box<dyn Error>> {
        let ToolDecision::Invoke {
            call,
            schema_version,
            required_capability,
            timeout_ms,
            effect,
            ..
        } = decision
        else {
            return Err("tool was not authorized".into());
        };
        let contract = self
            .contracts
            .iter()
            .find(|c| c.name == call.name)
            .ok_or("ferramenta não registrada")?;
        if &contract.schema_version != schema_version
            || &contract.required_capability != required_capability
            || contract.timeout_ms != *timeout_ms
            || contract.effect != *effect
        {
            return Err("contrato de ferramenta alterado".into());
        }
        let vectora_engine::chat::ToolArguments::Object { value } = &call.arguments else {
            return Err("argumentos inválidos".into());
        };
        let arguments = serde_json::Value::Object(value.clone().into_iter().collect());
        if !jsonschema::validator_for(&contract.input_schema)?.is_valid(&arguments) {
            return Err("argumentos fora do schema".into());
        }
        if call.name == "calculator" {
            return Ok(match execute_tool(call) {
                Ok(value) => (ToolResultStatus::Succeeded, value),
                Err(error) => (ToolResultStatus::Failed, error),
            });
        }
        if let Some(workspace) = &self.workspace {
            match call.name.as_str() {
                "workspace_preview" => {
                    let path = arguments["path"].as_str().ok_or("caminho inválido")?;
                    let content = arguments["content"].as_str().ok_or("conteúdo inválido")?;
                    let (digest, diff) = workspace.preview(Path::new(path), content)?;
                    return Ok((
                        ToolResultStatus::Succeeded,
                        serde_json::json!({"sha256":digest,"diff":diff}).to_string(),
                    ));
                }
                "workspace_edit" => {
                    let edit: vectora_engine::workspace::WorkspaceEdit =
                        serde_json::from_value(arguments)?;
                    let digest = workspace.apply_edit(&edit, true)?;
                    return Ok((ToolResultStatus::Succeeded, digest));
                }
                "workspace_test" => {
                    #[cfg(target_os = "linux")]
                    {
                        use vectora_engine::workspace_sandbox::{SandboxPolicy, SandboxRequest};
                        #[derive(serde::Deserialize)]
                        #[serde(deny_unknown_fields)]
                        struct Request {
                            executable: std::path::PathBuf,
                            arguments: Vec<String>,
                            files: Vec<std::path::PathBuf>,
                        }
                        let input: Request = serde_json::from_value(arguments)?;
                        let policy = SandboxPolicy {
                            executables: self.executables.clone(),
                            timeout_ms: 60_000,
                            cpu_seconds: 30,
                            memory_bytes: 1024 * 1024 * 1024,
                            output_bytes: 1024 * 1024,
                        };
                        let output = workspace
                            .run_sandbox(
                                SandboxRequest {
                                    executable: input.executable,
                                    arguments: input.arguments,
                                    files: input.files,
                                },
                                &policy,
                            )
                            .await?;
                        return Ok((if output.exit_code == Some(0) { ToolResultStatus::Succeeded } else { ToolResultStatus::Failed },
                            serde_json::json!({"exit_code":output.exit_code,"stdout":String::from_utf8_lossy(&output.stdout),"stderr":String::from_utf8_lossy(&output.stderr)}).to_string()));
                    }
                    #[cfg(not(target_os = "linux"))]
                    return Err("sandbox indisponível nesta plataforma".into());
                }
                _ => {}
            }
        }
        if let Some(workspace) = &self.workspace
            && workspace::is_tool(&call.name)
        {
            return Ok(match workspace.execute(call) {
                Ok(value) => (ToolResultStatus::Succeeded, value),
                Err(error) => (ToolResultStatus::Failed, error.to_string()),
            });
        }
        let owner = self.owners.get(&call.name).ok_or("unknown tool")?;
        match tokio::time::timeout(
            Duration::from_millis(*timeout_ms),
            self.clients[*owner].invoke(decision),
        )
        .await
        {
            Ok(Ok(response)) if response["isError"].as_bool() != Some(true) => {
                Ok((ToolResultStatus::Succeeded, response.to_string()))
            }
            _ => Err("resultado MCP incerto; reconcilie a chamada antes de continuar".into()),
        }
    }
}

pub(crate) struct TurnIdentity<'a> {
    pub thread_id: &'a str,
    pub run_id: String,
    pub store: &'a mut SqliteModelToolLoopStore,
    pub resume: bool,
}

type ProjectionRecorder<'a> =
    dyn FnMut(&vectora_engine::context_window::ContextSnapshot) -> Result<(), Box<dyn Error>> + 'a;

pub(crate) async fn turn(
    client: &ChatClient,
    config: &ChatConfig,
    registry: &ToolRegistry,
    identity: TurnIdentity<'_>,
    history: &mut Vec<Message>,
    max_tool_turns: usize,
    record_projection: &mut ProjectionRecorder<'_>,
) -> Result<(), Box<dyn Error>> {
    let TurnIdentity {
        thread_id,
        run_id,
        store,
        resume,
    } = identity;
    let turn_id = format!("{run_id}-turn");
    let identity = RunIdentity {
        contract_version: RUN_CONTRACT_VERSION,
        run_id: run_id.clone(),
        idempotency_key: run_id.clone(),
        thread_id: thread_id.into(),
        turn_id: turn_id.clone(),
        actor_id: None,
        scope_id: Some(thread_id.into()),
        provider: None,
        model: Some(config.model.clone()),
        capabilities: registry
            .contracts
            .iter()
            .map(|tool| tool.required_capability.clone())
            .collect(),
    };
    let mut run = RunLifecycle::new(identity)?;
    run.transition(RunStatus::Running)?;
    let contracts = registry.contracts();
    let trusted = vectora_engine::harness::ToolRegistry::new(contracts.iter().map(|contract| {
        vectora_engine::harness::RegisteredTool {
            owner: format!("cli:{}", contract.name),
            contract: contract.clone(),
            resource: if workspace::is_tool(&contract.name) && contract.name != "workspace_test" {
                ResourceRule::WorkspacePath {
                    argument: "path".into(),
                    prefixes: vec!["*".into()],
                }
            } else {
                ResourceRule::Unrestricted
            },
        }
    }))?;
    trusted.validate_selection(contracts)?;
    let owners = trusted.owners();
    let resources = trusted.resource_policy(thread_id, "1");
    let policy = PolicySnapshot {
        contract_version: TOOL_POLICY_CONTRACT_VERSION,
        run_id: run_id.clone(),
        thread_id: thread_id.into(),
        turn_id: turn_id.clone(),
        actor_id: None,
        scope_id: Some(thread_id.into()),
        policy_digest: resources.digest(),
        revision: "1".into(),
        disabled_tools: vec![],
        denied_capabilities: vec![],
        untrusted_content: false,
        approval_mode: ApprovalMode::RequireAllEffects,
        expires_at_ms: None,
    };
    let definitions = tool_chat_definitions(contracts)?;
    let mut state = if resume {
        let state = store
            .load_latest(&run_id, &turn_id)?
            .ok_or("checkpoint ausente")?;
        if state.loop_state.phase != vectora_engine::harness::ModelToolLoopPhase::AwaitingModel {
            return Err("reconcilie as ferramentas pendentes antes de continuar".into());
        }
        state
    } else {
        store.start(
            &run_id,
            &turn_id,
            ModelToolLoopSettings {
                max_model_turns: u32::try_from(max_tool_turns + 1)?,
                ..Default::default()
            },
            &format!("start:{run_id}"),
        )?
    };

    let skill_messages = match std::env::var_os("ENGINE_SKILL_DB") {
        Some(path) => {
            let scope = std::env::var("ENGINE_SKILL_SCOPE")?;
            let selected: Vec<String> = serde_json::from_str(&std::env::var("ENGINE_SKILLS")?)?;
            let mut store = vectora_engine::skill_store::SqliteSkillStore::open(
                std::path::Path::new(&path),
                Default::default(),
            )?;
            store.snapshot(&scope, &run_id, &selected)?.messages()
        }
        None => Vec::new(),
    };
    let context_budget: Option<vectora_engine::context_window::ContextBudget> =
        std::env::var("ENGINE_CONTEXT_BUDGET")
            .ok()
            .map(|value| serde_json::from_str(&value))
            .transpose()?;
    loop {
        let mut request = ChatRequest::new(&config.model, history.clone());
        request.messages.splice(0..0, skill_messages.clone());
        request.tools = definitions.clone();
        if let Some(budget) = context_budget {
            let source = request.messages.clone();
            let projection =
                vectora_engine::context_window::project_byte_bounded_request(&mut request, budget)?;
            record_projection(&vectora_engine::context_window::ContextSnapshot {
                projection,
                source,
            })?;
        }
        let attempt = ProviderAttemptRecord {
            run_id: run_id.clone(),
            turn_id: turn_id.clone(),
            logical_step: state.loop_state.model_turns,
            attempt: store.next_provider_attempt(
                &run_id,
                &turn_id,
                state.loop_state.model_turns,
            )?,
            phase: ProviderAttemptPhase::Started,
        };
        store.record_provider_attempt(attempt.clone())?;
        let response: Result<_, Box<dyn Error>> = async {
            let mut stream = client.stream(request).await?;
            let mut accumulator = TurnAccumulator::new(TurnAccumulatorSettings::new(&turn_id))?;
            let mut observed = false;
            let mut printed = false;
            while let Some(event) = stream.next().await {
                let event = event?;
                if !observed {
                    store.record_provider_attempt(ProviderAttemptRecord {
                        phase: ProviderAttemptPhase::OutputObserved,
                        ..attempt.clone()
                    })?;
                    observed = true;
                }
                if let ChatEventKind::TextDelta { text } = &event.event {
                    print!("{text}");
                    io::stdout().flush()?;
                    printed = true;
                }
                accumulator.push(event)?;
            }
            if printed {
                println!();
            }
            Ok(accumulator.finish()?)
        }
        .await;
        let completion = match response {
            Ok(completion) => {
                store.record_provider_attempt(ProviderAttemptRecord {
                    phase: ProviderAttemptPhase::Completed,
                    ..attempt
                })?;
                completion
            }
            Err(error) => {
                store.record_provider_attempt(ProviderAttemptRecord {
                    phase: ProviderAttemptPhase::Failed,
                    ..attempt
                })?;
                return Err(error);
            }
        };
        let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        let evaluation = authorize_tool_dispatch_with_resources(
            &run,
            &completion,
            contracts,
            ToolDispatchSettings::default(),
            &policy,
            &[],
            &resources,
            &owners,
            now,
        )?;
        let dispatch = if let Some(dispatch) = evaluation.dispatch {
            dispatch
        } else {
            if !io::stdin().is_terminal() {
                return Err("aprovação interativa necessária para executar ferramentas".into());
            }
            let mut grants = Vec::new();
            for decision in evaluation.decisions {
                if let ToolAuthorizationDecision::RequireApproval { request } = decision {
                    let call = completion
                        .tool_calls
                        .iter()
                        .find(|call| call.id == request.call_id)
                        .ok_or("chamada de aprovação ausente")?;
                    eprintln!(
                        "Autorizar {} ({}) com argumentos {:?}? Digite sim para aprovar.",
                        call.name, call.id, call.arguments
                    );
                    let answer = tokio::task::spawn_blocking(|| {
                        let mut answer = String::new();
                        io::stdin().read_line(&mut answer).map(|_| answer)
                    })
                    .await??;
                    if answer.trim() != "sim" {
                        return Err("ferramenta não aprovada".into());
                    }
                    let issued =
                        u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
                    grants.push(ApprovalGrant {
                        contract_version: TOOL_POLICY_CONTRACT_VERSION,
                        binding_digest: request.binding_digest,
                        approved_by: "local-operator".into(),
                        issued_at_ms: issued,
                        expires_at_ms: issued.saturating_add(60_000),
                    });
                }
            }
            let issued = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
            authorize_tool_dispatch_with_resources(
                &run,
                &completion,
                contracts,
                ToolDispatchSettings::default(),
                &policy,
                &grants,
                &resources,
                &owners,
                issued,
            )?
            .dispatch
            .ok_or("aprovação inválida")?
        };
        let transition = store.accept_model_turn(
            &state,
            completion,
            dispatch,
            &format!("model:{run_id}:{}", state.loop_state.model_turns),
        )?;
        state = transition.state;
        let mut action = transition.action;
        action = match action {
            ModelToolLoopAction::ExecuteTools { invocations, .. } => {
                let mut outcome = None;
                for invocation in invocations {
                    let ToolDecision::Invoke { call, .. } = &invocation else {
                        return Err("unexpected tool decision".into());
                    };
                    let (status, text) = registry.execute(&invocation).await?;
                    let contract = contracts
                        .iter()
                        .find(|tool| tool.name == call.name)
                        .ok_or("unknown tool")?;
                    let result = ToolResult {
                        contract_version: TOOL_RESULT_CONTRACT_VERSION,
                        run_id: run_id.clone(),
                        turn_id: turn_id.clone(),
                        call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        status,
                        effect_state: if contract.effect == ToolEffect::ReadOnly {
                            ToolEffectState::NotApplicable
                        } else {
                            ToolEffectState::Applied
                        },
                        code: None,
                        parts: vec![ToolResultPart::Text { text }],
                    };
                    validate_tool_result_output(contract, &result)?;
                    let transition = store.submit_tool_result(
                        &state,
                        result,
                        &format!("tool:{run_id}:{}", call.id),
                    )?;
                    state = transition.state;
                    outcome = Some(transition.action);
                }
                outcome.ok_or("empty tool dispatch")?
            }
            other => other,
        };
        match action {
            ModelToolLoopAction::Complete {
                assistant_completion,
                ..
            } => {
                append_assistant(history, &assistant_completion);
                return Ok(());
            }
            ModelToolLoopAction::ContinueWithToolResults {
                assistant_completion,
                results,
                ..
            } => {
                append_assistant(history, &assistant_completion);
                history.extend(results.iter().map(ToolResult::to_chat_message));
            }
            ModelToolLoopAction::Stopped { reason, .. } => {
                return Err(format!("limite do loop atingido: {reason:?}").into());
            }
            other => return Err(format!("estado inesperado do loop: {other:?}").into()),
        }
    }
}

fn append_assistant(history: &mut Vec<Message>, completion: &vectora_engine::chat::ChatCompletion) {
    let mut message = Message::text(MessageRole::Assistant, completion.content.clone());
    message.tool_calls = completion.tool_calls.clone();
    history.push(message);
}

/// Run a single prompt against the optional local Candle backend.
#[cfg(feature = "candle")]
pub(crate) async fn candle(args: &[String]) -> Result<(), Box<dyn Error>> {
    use std::path::PathBuf;
    use vectora_engine::chat::{CandleClient, CandleSettings};

    let [model, weights, tokenizer, prompt] = args else {
        return Err("use candle <model> <weights.gguf> <tokenizer.json> <prompt>".into());
    };
    let client = CandleClient::load(CandleSettings {
        model_id: model.clone(),
        weights: PathBuf::from(weights),
        tokenizer: PathBuf::from(tokenizer),
        context_tokens: 2048,
        max_output_tokens: 128,
        chat_template: Default::default(),
    })?;
    let request = ChatRequest::new(model, vec![Message::text(MessageRole::User, prompt)]);
    let mut stream = client.stream(request)?;
    let mut accumulator = TurnAccumulator::new(TurnAccumulatorSettings::new("candle"))?;
    loop {
        let event = tokio::select! {
            event = stream.next() => event,
            _ = tokio::signal::ctrl_c() => return Err("turno cancelado".into()),
        };
        let Some(event) = event else { break };
        let event = event?;
        if let ChatEventKind::TextDelta { text } = &event.event {
            print!("{text}");
            io::stdout().flush()?;
        }
        accumulator.push(event)?;
    }
    accumulator.finish()?;
    println!();
    Ok(())
}

/// Execute a versioned tool program using the CLI's explicitly trusted read-only tools.
pub(crate) async fn program_command(args: &[String]) -> Result<(), Box<dyn Error>> {
    use vectora_engine::{
        harness::{ProgramLimits, ToolProgram},
        storage::sqlite::{SqliteLedger, tool_programs::execute_durable_tool_program},
    };
    let [operation, ledger_path, scope, program_path, rest @ ..] = args else {
        return Err("use program run <ledger.sqlite> <scope> <program.json> [config.json]".into());
    };
    if operation != "run" || rest.len() > 1 || scope.trim().is_empty() {
        return Err("use program run <ledger.sqlite> <scope> <program.json> [config.json]".into());
    }
    if std::fs::metadata(program_path)?.len() > 1024 * 1024 {
        return Err("program file too large".into());
    }
    let program: ToolProgram = serde_json::from_slice(&std::fs::read(program_path)?)?;
    let path = rest
        .first()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(super::config_path);
    let config = super::read_config(&path)?;
    let registry = ToolRegistry::for_config(&config).await?;
    let run = tool_host_run(&registry, scope)?;
    let effects = CliProgramEffects {
        registry: &registry,
        run: &run,
    };
    let ledger = tokio::sync::Mutex::new(SqliteLedger::open_persistent(ledger_path)?);
    let (cancel, receiver) = tokio::sync::watch::channel(false);
    let signal = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = cancel.send(true);
        }
    });
    let result = execute_durable_tool_program(
        &ledger,
        scope,
        &program,
        ProgramLimits {
            max_steps: 128,
            max_bytes: 1024 * 1024,
            timeout_ms: 300_000,
        },
        &effects,
        receiver,
    )
    .await;
    signal.abort();
    registry.close().await;
    println!(
        "{}",
        serde_json::to_string_pretty(&result.map_err(|e| e.to_string())?)?
    );
    Ok(())
}

fn tool_host_run(registry: &ToolRegistry, scope: &str) -> Result<RunLifecycle, Box<dyn Error>> {
    let mut run = RunLifecycle::new(RunIdentity {
        contract_version: RUN_CONTRACT_VERSION,
        run_id: "cli-program".into(),
        idempotency_key: "cli-program".into(),
        thread_id: scope.into(),
        turn_id: "program".into(),
        actor_id: None,
        scope_id: Some(scope.into()),
        provider: None,
        model: None,
        capabilities: registry
            .contracts()
            .iter()
            .filter(|c| c.effect == ToolEffect::ReadOnly)
            .map(|c| c.required_capability.clone())
            .collect(),
    })?;
    run.transition(RunStatus::Running)?;
    Ok(run)
}

struct CliProgramEffects<'a> {
    registry: &'a ToolRegistry,
    run: &'a RunLifecycle,
}
impl CliProgramEffects<'_> {
    fn decision(
        &self,
        tool: &str,
        arguments: &serde_json::Value,
        key: &str,
    ) -> Option<ToolDecision> {
        use vectora_engine::{
            chat::{CHAT_CONTRACT_VERSION, ChatCompletion, ToolArguments, ToolCall},
            harness::prepare_tool_dispatch,
        };
        if !self
            .registry
            .contracts()
            .iter()
            .any(|c| c.name == tool && c.effect == ToolEffect::ReadOnly)
        {
            return None;
        }
        let completion = ChatCompletion {
            contract_version: CHAT_CONTRACT_VERSION,
            id: None,
            selected_model_id: None,
            content: String::new(),
            reasoning: None,
            finish_reason: None,
            usage: None,
            media_decisions: vec![],
            tool_calls: vec![ToolCall {
                id: key.into(),
                name: tool.into(),
                arguments: ToolArguments::from_json(&arguments.to_string()),
            }],
        };
        let dispatch = prepare_tool_dispatch(
            self.run,
            &completion,
            self.registry.contracts(),
            ToolDispatchSettings::default(),
        )
        .ok()?;
        dispatch
            .decisions
            .into_iter()
            .next()
            .filter(|d| matches!(d, ToolDecision::Invoke { .. }))
    }
}

#[async_trait::async_trait]
impl vectora_engine::storage::sqlite::tool_programs::ProgramEffects for CliProgramEffects<'_> {
    async fn authorize(&self, tool: &str, arguments: &serde_json::Value) -> bool {
        self.decision(tool, arguments, "authorize").is_some()
    }
    async fn invoke(
        &self,
        tool: &str,
        arguments: serde_json::Value,
        key: &str,
    ) -> Result<serde_json::Value, vectora_engine::harness::ProgramError> {
        use vectora_engine::harness::ProgramError;
        let decision = self
            .decision(tool, &arguments, key)
            .ok_or(ProgramError::Denied)?;
        let (status, text) = self
            .registry
            .execute(&decision)
            .await
            .map_err(|_| ProgramError::Recording)?;
        if status != ToolResultStatus::Succeeded {
            return Err(ProgramError::Recording);
        }
        Ok(serde_json::json!({"text":text}))
    }
}

#[async_trait::async_trait]
impl vectora_engine::storage::sqlite::automations::AutomationExecutor for CliProgramEffects<'_> {
    async fn before_action(&self, _: &str, _: usize) -> bool {
        true
    }

    async fn execute(
        &self,
        job: &str,
        claim: &str,
        index: usize,
        action: &vectora_engine::storage::sqlite::automations::RecipeAction,
    ) -> vectora_engine::storage::sqlite::automations::ActionOutcome {
        use vectora_engine::storage::sqlite::automations::ActionOutcome;
        let key = format!("{job}:{claim}:{index}");
        let Some(decision) = self.decision(&action.tool, &action.arguments, &key) else {
            return ActionOutcome::Failed(serde_json::json!({"code":"tool_denied"}));
        };
        match self.registry.execute(&decision).await {
            Ok((ToolResultStatus::Succeeded, text)) => {
                ActionOutcome::Completed(serde_json::json!({"text":text}))
            }
            _ => ActionOutcome::Uncertain,
        }
    }
}

/// Manage durable automation jobs and run a local worker using trusted read-only tools.
pub(crate) async fn automation_command(args: &[String]) -> Result<(), Box<dyn Error>> {
    use vectora_engine::storage::sqlite::{
        SqliteLedger,
        automations::{AutomationJob, dispatch_due_automations},
    };
    let usage = "use automation schedule <ledger> <scope> <job.json> | status <ledger> <scope> <id> | serve <ledger> <scope> [config.json] | cancel <ledger> <scope> <id> <version>";
    let Some(operation) = args.first().map(String::as_str) else {
        return Err(usage.into());
    };
    let (Some(path), Some(scope)) = (args.get(1), args.get(2)) else {
        return Err(usage.into());
    };
    let mut ledger = SqliteLedger::open_persistent(path)?;
    match operation {
        "schedule" if args.len() == 4 => {
            if std::fs::metadata(&args[3])?.len() > 1024 * 1024 {
                return Err("job file too large".into());
            }
            let job: AutomationJob = serde_json::from_slice(&std::fs::read(&args[3])?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&ledger.schedule_automation(scope, job)?)?
            );
        }
        "status" if args.len() == 4 => {
            let job = ledger.automation(scope, &args[3])?.ok_or("job not found")?;
            println!("{}", serde_json::to_string_pretty(&job)?);
        }
        "cancel" if args.len() == 5 => {
            let job = ledger.cancel_automation(scope, &args[3], args[4].parse()?)?;
            println!("{}", serde_json::to_string_pretty(&job)?);
        }
        "serve" if (3..=4).contains(&args.len()) => {
            let config_path = args
                .get(3)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(super::config_path);
            let config = super::read_config(&config_path)?;
            let registry = ToolRegistry::for_config(&config).await?;
            let run = tool_host_run(&registry, scope)?;
            let effects = CliProgramEffects {
                registry: &registry,
                run: &run,
            };
            let ledger = tokio::sync::Mutex::new(ledger);
            let worker = async {
                loop {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)?
                        .as_millis()
                        .try_into()?;
                    let results = dispatch_due_automations(
                        &ledger, scope, now_ms, 3_600_000, 32, 4, &effects,
                    )
                    .await?;
                    for result in results {
                        match result.result {
                            Ok(job) => println!("{}", serde_json::to_string(&job)?),
                            Err(error) => eprintln!("{}: {error}", result.id),
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                #[allow(unreachable_code)]
                Ok::<(), Box<dyn Error>>(())
            };
            let result = tokio::select! {
                result = worker => result,
                signal = tokio::signal::ctrl_c() => signal.map_err(Into::into),
            };
            registry.close().await;
            result?;
        }
        _ => return Err(usage.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    use serde_json::{Value, json};
    use vectora_engine::chat::{MessageRole, OpenAiCompatibleClient, OpenAiCompatibleSettings};

    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_editing_is_opt_in_and_checks_digests() {
        let root =
            std::env::temp_dir().join(format!("engine-cli-workspace-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut config = super::super::Config {
            workspace: Some(root.clone()),
            ..Default::default()
        };
        let read_only = ToolRegistry::for_config(&config).await.unwrap();
        assert!(
            !read_only
                .contracts()
                .iter()
                .any(|c| c.name == "workspace_edit")
        );
        config.workspace_writes = true;
        let registry = ToolRegistry::for_config(&config).await.unwrap();
        let contract = registry
            .contracts()
            .iter()
            .find(|c| c.name == "workspace_edit")
            .unwrap();
        let decision = ToolDecision::Invoke {
            call: vectora_engine::chat::ToolCall {
                id: "edit".into(), name: contract.name.clone(),
                arguments: vectora_engine::chat::ToolArguments::from_json(
                    &serde_json::json!({"path":"file.txt","content":"hello","expected_sha256":null}).to_string()
                ),
            },
            schema_version: contract.schema_version.clone(),
            required_capability: contract.required_capability.clone(),
            timeout_ms: contract.timeout_ms, effect: contract.effect,
            idempotency: contract.idempotency, idempotency_key: None,
        };
        let (status, _) = registry.execute(&decision).await.unwrap();
        assert_eq!(status, ToolResultStatus::Succeeded);
        assert!(registry.execute(&decision).await.is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).unwrap(),
            "hello"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn workspace_access_is_rejected_when_platform_is_unsupported() {
        let config = super::super::Config {
            workspace: Some(std::env::temp_dir()),
            ..Default::default()
        };
        assert!(ToolRegistry::for_config(&config).await.is_err());
    }

    #[tokio::test]
    async fn automation_worker_executes_only_registered_tools() {
        use vectora_engine::storage::sqlite::{SqliteLedger, automations::*};
        let registry = ToolRegistry::open(&[], None).await.unwrap();
        let run = tool_host_run(&registry, "scope").unwrap();
        let effects = CliProgramEffects {
            registry: &registry,
            run: &run,
        };
        let mut ledger = SqliteLedger::open(":memory:").unwrap();
        for (id, tool) in [("good", "calculator"), ("bad", "unknown")] {
            ledger
                .schedule_automation(
                    "scope",
                    AutomationJob {
                        id: id.into(),
                        recipe: AutomationRecipe {
                            revision: "v1".into(),
                            actions: vec![RecipeAction {
                                tool: tool.into(),
                                arguments: json!({"expression":"2+2"}),
                                budget: 1,
                            }],
                        },
                        dependencies: Default::default(),
                        due_ms: 0,
                        max_attempts: 1,
                        attempts: 0,
                        budget: 1,
                        status: JobStatus::Scheduled,
                        claim: None,
                        lease_until_ms: None,
                        result: None,
                        checkpoints: Default::default(),
                    },
                )
                .unwrap();
        }
        let ledger = tokio::sync::Mutex::new(ledger);
        let results = dispatch_due_automations(&ledger, "scope", 1, 1000, 10, 2, &effects)
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
        let ledger = ledger.lock().await;
        assert_eq!(
            ledger
                .automation("scope", "good")
                .unwrap()
                .unwrap()
                .job
                .status,
            JobStatus::Completed
        );
        assert_eq!(
            ledger
                .automation("scope", "bad")
                .unwrap()
                .unwrap()
                .job
                .status,
            JobStatus::Failed
        );
    }

    #[tokio::test]
    async fn program_effects_validate_registered_tools() {
        let registry = ToolRegistry::open(&[], None).await.unwrap();
        let mut run = RunLifecycle::new(RunIdentity {
            contract_version: RUN_CONTRACT_VERSION,
            run_id: "program-test".into(),
            idempotency_key: "program-test".into(),
            thread_id: "thread".into(),
            turn_id: "turn".into(),
            actor_id: None,
            scope_id: Some("scope".into()),
            provider: None,
            model: None,
            capabilities: registry
                .contracts()
                .iter()
                .map(|c| c.required_capability.clone())
                .collect(),
        })
        .unwrap();
        run.transition(RunStatus::Running).unwrap();
        let host = CliProgramEffects {
            registry: &registry,
            run: &run,
        };
        assert!(
            host.decision("calculator", &json!({"expression":"2+2"}), "call")
                .is_some()
        );
        assert!(host.decision("unknown", &json!({}), "call").is_none());
        assert!(
            host.decision("calculator", &json!({"unexpected":1}), "call")
                .is_none()
        );
    }
    use crate::{ChatBackend, ChatConfig};

    #[tokio::test]
    async fn mcp_only_registers_explicitly_trusted_tools() {
        let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if "id" not in request:
        continue
    if method == "initialize":
        result = {"protocolVersion": "2025-03-26", "serverInfo": {"name": "fixture", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "lookup", "inputSchema": {"type": "object"}}, {"name": "write", "inputSchema": {"type": "object"}}]}
    else:
        result = {"content": [{"type": "text", "text": "found"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
"#;
        let config = McpServerConfig {
            http_url: None,
            bearer_env: None,
            program: if cfg!(windows) { "python" } else { "python3" }.into(),
            args: vec!["-u".into(), "-c".into(), script.into()],
            tools: vec!["lookup".into()],
        };
        let registry = ToolRegistry::open(&[config], None).await.unwrap();
        assert_eq!(registry.contracts().len(), 2);
        assert!(registry.contracts().iter().any(|c| c.name == "lookup"));
        assert!(!registry.contracts().iter().any(|c| c.name == "write"));
        let decision = ToolDecision::Invoke {
            call: vectora_engine::chat::ToolCall {
                id: "call-1".into(),
                name: "lookup".into(),
                arguments: vectora_engine::chat::ToolArguments::from_json("{}"),
            },
            schema_version: "1".into(),
            required_capability: "mcp.invoke".into(),
            timeout_ms: 30_000,
            effect: ToolEffect::ExternalEffect,
            idempotency: ToolIdempotency::NotGuaranteed,
            idempotency_key: None,
        };
        let (status, output) = registry.execute(&decision).await.unwrap();
        assert_eq!(status, ToolResultStatus::Succeeded);
        assert!(output.contains("found"));
    }

    #[tokio::test]
    async fn streamed_tool_turn_uses_engine_dispatch_and_returns_result() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for turn in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse::<usize>().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["stream"], true);
                let delta = if turn == 0 {
                    json!({"tool_calls":[{"index":0,"id":"call-1","type":"function",
                        "function":{"name":"calculator","arguments":r#"{"expression":"2+3"}"#}}]})
                } else {
                    assert_eq!(
                        request["messages"].as_array().unwrap().last().unwrap()["role"],
                        "tool"
                    );
                    assert!(request["messages"].to_string().contains("5"));
                    json!({"content":"5"})
                };
                let finish = if turn == 0 { "tool_calls" } else { "stop" };
                let frame = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
                let body = format!("data: {frame}\n\ndata: [DONE]\n\n");
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let settings: OpenAiCompatibleSettings =
            serde_json::from_value(json!({"base_url":format!("http://{address}/v1")})).unwrap();
        let client = ChatClient::OpenAi(Box::new(
            OpenAiCompatibleClient::new(settings.into_config()).unwrap(),
        ));
        let config = ChatConfig {
            backend: ChatBackend::OpenAiCompatible,
            profile: None,
            base_url: format!("http://{address}/v1"),
            model: "test".into(),
            api_key_env: None,
        };
        let registry = ToolRegistry::open(&[], None).await.unwrap();
        let mut history = vec![Message::text(MessageRole::User, "2+3")];
        let db = std::env::temp_dir().join(format!(
            "engine-cli-loop-test-{}.sqlite3",
            std::process::id()
        ));
        let mut store = SqliteModelToolLoopStore::open(&db, "test").unwrap();
        turn(
            &client,
            &config,
            &registry,
            TurnIdentity {
                thread_id: "session",
                run_id: "test-run".to_owned(),
                store: &mut store,
                resume: false,
            },
            &mut history,
            2,
            &mut |_| Ok(()),
        )
        .await
        .unwrap();
        let checkpoint = store
            .load_latest("test-run", "test-run-turn")
            .unwrap()
            .unwrap();
        assert_eq!(
            checkpoint.loop_state.phase,
            vectora_engine::harness::ModelToolLoopPhase::Completed
        );
        drop(store);
        let _ = std::fs::remove_file(db);
        assert_eq!(history.len(), 4);
        assert_eq!(history[2].role, MessageRole::Tool);
        assert_eq!(history[2].tool_call_id.as_deref(), Some("call-1"));
        server.join().unwrap();
    }
}
