use std::{
    collections::BTreeMap,
    env,
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use indicatif::{ProgressBar, ProgressStyle};
use rustyline::{Config as ReadlineConfig, DefaultEditor, error::ReadlineError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
mod runtime;
mod services;
mod session;
mod workspace;
use vectora_engine::chat::{
    ChatRequest, DecisionQuestion, DecisionQuestionKind, DecisionRequest, LayaClient, LayaSettings,
    LlamaServerClient, LlamaServerSettings, Message, MessageRole, NativeChatClient,
    NativeChatSettings, OpenAiCompatibleClient, OpenAiCompatibleProfile, OpenAiCompatibleSettings,
    ToolArguments, ToolCall, ToolDefinition,
};

const TOOL_NAME: &str = "calculator";
const CHAT_API_KEY_ENV: &str = "ENGINE_API_KEY";
const CHAT_API_KEY_PROMPT: &str =
    "API key (visible; leave empty to set ENGINE_API_KEY in your shell)";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ChatBackend {
    LlamaServer,
    OpenAiCompatible,
    Native,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ChatProfile {
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "openrouter")]
    OpenRouter,
    Ollama,
    Custom,
    Anthropic,
    Google,
    Cohere,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DecisionBackend {
    LayaServer,
    LlamaServer,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ChatConfig {
    backend: ChatBackend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<ChatProfile>,
    base_url: String,
    model: String,
    #[serde(default)]
    api_key_env: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DecisionConfig {
    backend: DecisionBackend,
    base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default)]
    api_key_env: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct McpServerConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    http_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bearer_env: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    /// Tool names explicitly trusted by the operator as read-only.
    #[serde(alias = "read_only_tools")]
    tools: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Config {
    chat: ChatConfig,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mcp: Vec<McpServerConfig>,
    #[serde(default)]
    workspace: Option<PathBuf>,
    #[serde(default)]
    workspace_writes: bool,
    #[serde(default)]
    workspace_executables: std::collections::BTreeSet<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision: Option<DecisionConfig>,
    #[serde(default = "default_tool_turns")]
    max_tool_turns: usize,
}

const fn default_tool_turns() -> usize {
    6
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mcp: Vec::new(),
            workspace: None,
            workspace_writes: false,
            workspace_executables: Default::default(),
            chat: ChatConfig {
                backend: ChatBackend::LlamaServer,
                profile: None,
                base_url: "http://127.0.0.1:8080".into(),
                model: "local-model".into(),
                api_key_env: None,
            },
            decision: Some(DecisionConfig {
                backend: DecisionBackend::LayaServer,
                base_url: "http://127.0.0.1:18000".into(),
                model: None,
                api_key_env: None,
            }),
            max_tool_turns: default_tool_turns(),
        }
    }
}

fn config_path() -> PathBuf {
    if let Some(path) = env::var_os("ENGINE_CLI_CONFIG") {
        return PathBuf::from(path);
    }
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("vectora").join("engine-cli").join("config.json")
}

fn read_config(path: &Path) -> Result<Config, Box<dyn Error>> {
    let text = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)?)
}

fn write_config(path: &Path, config: &Config) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(config)?;
    fs::write(path, format!("{json}\n"))?;
    Ok(())
}

fn write_secrets(path: &Path, values: &BTreeMap<String, String>) -> Result<(), Box<dyn Error>> {
    if values.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let serialized = serde_json::to_vec_pretty(values)?;
    fs::write(path, serialized)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn read_secrets(path: &Path) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "{} must be accessible only by its owner (chmod 600)",
                path.display()
            )
            .into());
        }
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn secrets_path(config_path: &Path) -> PathBuf {
    config_path.with_file_name("secrets.json")
}

fn read_secret(env_name: &str, config_path: &Path) -> Result<Option<String>, Box<dyn Error>> {
    if let Ok(value) = env::var(env_name) {
        return Ok(Some(value));
    }
    let path = secrets_path(config_path);
    if !path.exists() {
        return Ok(None);
    }
    let values = read_secrets(&path)?;
    Ok(values.get(env_name).cloned())
}

fn api_key(
    env_name: &Option<String>,
    config_path: &Path,
) -> Result<Option<String>, Box<dyn Error>> {
    env_name
        .as_ref()
        .map(|name| {
            read_secret(name, config_path)?.ok_or_else(|| {
                format!("set environment variable {name} or configure it with `engine-cli setup`")
                    .into()
            })
        })
        .transpose()
}

fn make_chat_client(config: &ChatConfig, config_path: &Path) -> Result<ChatClient, Box<dyn Error>> {
    let key = api_key(&config.api_key_env, config_path)?;
    match config.backend {
        ChatBackend::LlamaServer => {
            let mut settings = json!({ "base_url": config.base_url });
            if let Some(key) = key {
                settings["api_key"] = json!(key);
            }
            let client =
                LlamaServerClient::new(serde_json::from_value::<LlamaServerSettings>(settings)?)?;
            Ok(ChatClient::LlamaServer(Box::new(client)))
        }
        ChatBackend::OpenAiCompatible => {
            let profile = match config.profile {
                Some(ChatProfile::OpenAi) => Some(OpenAiCompatibleProfile::OpenAi),
                Some(ChatProfile::OpenRouter) => Some(OpenAiCompatibleProfile::OpenRouter),
                Some(
                    ChatProfile::Ollama
                    | ChatProfile::Custom
                    | ChatProfile::Anthropic
                    | ChatProfile::Google
                    | ChatProfile::Cohere
                    | ChatProfile::OpenAiResponses,
                )
                | None => None,
            };
            let mut settings = json!({ "base_url": config.base_url });
            if let Some(profile) = profile {
                settings["profile"] = json!(match profile {
                    OpenAiCompatibleProfile::OpenAi => "openai",
                    OpenAiCompatibleProfile::OpenRouter => "openrouter",
                });
            }
            if let Some(key) = key {
                settings["api_key"] = json!(key);
            }
            let endpoint =
                serde_json::from_value::<OpenAiCompatibleSettings>(settings)?.into_config();
            Ok(ChatClient::OpenAi(Box::new(OpenAiCompatibleClient::new(
                endpoint,
            )?)))
        }
        ChatBackend::Native => {
            let provider = match config.profile {
                Some(ChatProfile::Anthropic) => "anthropic",
                Some(ChatProfile::Google) => "google",
                Some(ChatProfile::Cohere) => "cohere",
                Some(ChatProfile::Ollama) => "ollama",
                Some(ChatProfile::OpenAiResponses) => "openai_responses",
                _ => return Err("native provider profile is missing or incompatible".into()),
            };
            let mut settings = json!({ "provider": provider });
            if !config.base_url.is_empty() {
                settings["base_url"] = json!(config.base_url);
            }
            if let Some(key) = key {
                settings["api_key"] = json!(key);
            }
            let client =
                NativeChatClient::new(serde_json::from_value::<NativeChatSettings>(settings)?)?;
            Ok(ChatClient::Native(Box::new(client)))
        }
    }
}

enum ChatClient {
    LlamaServer(Box<LlamaServerClient>),
    OpenAi(Box<OpenAiCompatibleClient>),
    Native(Box<NativeChatClient>),
}

fn tool_definition() -> ToolDefinition {
    ToolDefinition {
        name: TOOL_NAME.into(),
        description: Some("Evaluate a basic arithmetic expression safely.".into()),
        parameters: json!({
            "type": "object",
            "properties": { "expression": { "type": "string" } },
            "required": ["expression"],
            "additionalProperties": false
        }),
    }
}

fn execute_tool(call: &ToolCall) -> Result<String, String> {
    if call.name != TOOL_NAME {
        return Err(format!(
            "tool '{}' is not available in engine-cli",
            call.name
        ));
    }
    let ToolArguments::Object { value } = &call.arguments else {
        return Err("tool arguments are not a valid JSON object".into());
    };
    let expression = value
        .get("expression")
        .and_then(Value::as_str)
        .ok_or_else(|| "expression must be a string".to_owned())?;
    evaluate(expression).map(|number| number.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Expr<'a> {
    input: &'a [u8],
    cursor: usize,
}

fn evaluate(input: &str) -> Result<f64, String> {
    if input.len() > 256 {
        return Err("expression exceeds limit".into());
    }
    let mut parser = Expr {
        input: input.as_bytes(),
        cursor: 0,
    };
    let value = parser.sum()?;
    parser.whitespace();
    if parser.cursor != parser.input.len() || !value.is_finite() {
        return Err("invalid or non-finite arithmetic expression".into());
    }
    Ok(value)
}

impl Expr<'_> {
    fn whitespace(&mut self) {
        while self
            .input
            .get(self.cursor)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.cursor += 1;
        }
    }
    fn sum(&mut self) -> Result<f64, String> {
        let mut value = self.product()?;
        loop {
            self.whitespace();
            match self.input.get(self.cursor) {
                Some(b'+') => {
                    self.cursor += 1;
                    value += self.product()?;
                }
                Some(b'-') => {
                    self.cursor += 1;
                    value -= self.product()?;
                }
                _ => return Ok(value),
            }
        }
    }
    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.atom()?;
        loop {
            self.whitespace();
            match self.input.get(self.cursor) {
                Some(b'*') => {
                    self.cursor += 1;
                    value *= self.atom()?;
                }
                Some(b'/') => {
                    self.cursor += 1;
                    value /= self.atom()?;
                }
                _ => return Ok(value),
            }
        }
    }
    fn atom(&mut self) -> Result<f64, String> {
        self.whitespace();
        if self.input.get(self.cursor) == Some(&b'-') {
            self.cursor += 1;
            return Ok(-self.atom()?);
        }
        if self.input.get(self.cursor) == Some(&b'(') {
            self.cursor += 1;
            let value = self.sum()?;
            self.whitespace();
            if self.input.get(self.cursor) != Some(&b')') {
                return Err("missing closing parenthesis".into());
            }
            self.cursor += 1;
            return Ok(value);
        }
        let start = self.cursor;
        while self
            .input
            .get(self.cursor)
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'.')
        {
            self.cursor += 1;
        }
        if start == self.cursor {
            return Err("expected a number".into());
        }
        std::str::from_utf8(&self.input[start..self.cursor])
            .map_err(|_| "invalid number")?
            .parse()
            .map_err(|_| "invalid number".into())
    }
}

impl ChatClient {
    async fn stream(
        &self,
        request: ChatRequest,
    ) -> Result<vectora_engine::chat::ChatStream, Box<dyn Error>> {
        match self {
            Self::LlamaServer(client) => Ok(client.stream(request).await?),
            Self::OpenAi(client) => Ok(client.stream(request).await?),
            Self::Native(client) => Ok(client.stream(request).await?),
        }
    }
}

fn spinner() -> ProgressBar {
    let bar = ProgressBar::new_spinner();
    bar.set_style(ProgressStyle::with_template("{spinner:.cyan} {msg}").expect("static template"));
    bar.set_message("Engine thinking");
    bar.enable_steady_tick(Duration::from_millis(90));
    bar
}

async fn decide(
    config: &DecisionConfig,
    prompt: &str,
    config_path: &Path,
) -> Result<Value, Box<dyn Error>> {
    let key = api_key(&config.api_key_env, config_path)?;
    let request = DecisionRequest {
        model: config.model.clone(),
        state: json!({ "prompt": prompt }),
        questions: BTreeMap::from([(
            "answer".into(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Noul,
                instructions: Some(json!(
                    "Determine whether the prompt can be answered affirmatively."
                )),
                criteria: None,
            },
        )]),
    };
    let progress = spinner();
    let result = match config.backend {
        DecisionBackend::LayaServer => {
            let mut settings = json!({ "base_url": config.base_url });
            if let Some(key) = key {
                settings["api_key"] = json!(key);
            }
            let client = LayaClient::new(serde_json::from_value::<LayaSettings>(settings)?)?;
            client
                .decide(request)
                .await
                .map(|response| serde_json::to_value(response).expect("serializable response"))
        }
        DecisionBackend::LlamaServer => {
            let mut settings = json!({ "base_url": config.base_url });
            if let Some(key) = key {
                settings["api_key"] = json!(key);
            }
            let client =
                LlamaServerClient::new(serde_json::from_value::<LlamaServerSettings>(settings)?)?;
            client
                .decide(request)
                .await
                .map(|response| serde_json::to_value(response).expect("serializable response"))
        }
    };
    progress.finish_and_clear();
    Ok(result?)
}

fn usage() {
    eprintln!(
        "engine-cli [setup|init|show|validate|set|chat|run|session|services|candle|decide] [args]\n\n  engine-cli                  first run: setup wizard; later: start chat\n  --version                   print the CLI version\n  setup [path]                configure provider, model and credentials\n  init [path]                 write a starter config\n  show [path]                 print config with secret references only\n  validate [path]             validate config without connecting\n  set <key> <value> [path]    update a dotted JSON config field\n  chat [path]                 start a ReAct chat\n  run <prompt>                run one prompt and save a session\n  session list                list saved sessions\n  session resume <id>         resume a saved session\n  session inspect <id>         inspect an active turn\n  session continue <id>        continue from a safe checkpoint\n  session reconcile <id> <file>  record a confirmed tool result\n  session abandon <id> <run-id> --reconciled  release a reconciled turn\n  automation <schedule|status|cancel|serve> <ledger.sqlite> <scope> [args]  manage durable jobs
  program run <ledger.sqlite> <scope> <program.json> [config.json]  execute a durable read-only tool program
  services <command>          access optional Vectora Services
  candle <model> <weights> <tokenizer> <prompt>  run local inference with the candle feature\n  decide <prompt> [path]      test configured Laya/llama.cpp Decision Model
  decision evaluate <config.json> <purpose> <request.json>  evaluate governed decision\n\nAPI keys are read from environment variables first, then from the local secrets file."
    );
}

fn ask(editor: &mut DefaultEditor, label: &str, default: &str) -> Result<String, Box<dyn Error>> {
    let prompt = format!("{label} [{default}]: ");
    let answer = editor.readline(&prompt)?;
    Ok(if answer.trim().is_empty() {
        default.to_owned()
    } else {
        answer.trim().to_owned()
    })
}

fn ask_secret_visible(editor: &mut DefaultEditor, label: &str) -> Result<String, Box<dyn Error>> {
    let prompt = format!("{label}: ");
    Ok(editor.readline(&prompt)?)
}

fn setup_editor_config() -> ReadlineConfig {
    ReadlineConfig::builder().auto_add_history(false).build()
}

fn setup_wizard(path: &Path) -> Result<Config, Box<dyn Error>> {
    println!("Engine CLI setup — secrets are stored separately with user-only permissions.");
    let mut editor = DefaultEditor::with_config(setup_editor_config())?;
    println!(
        "\nChat provider:\n  1) llama.cpp / Laya GGUF\n  2) Ollama\n  3) OpenAI Chat Completions\n  4) OpenAI Responses\n  5) OpenRouter\n  6) Anthropic\n  7) Google Gemini\n  8) Cohere\n  9) OpenAI-compatible endpoint (9router, OmniRouter, or custom gateway)"
    );
    let selection = ask(&mut editor, "Choose provider 1-9", "1")?;
    let (backend, profile, default_url, default_model, needs_key) = match selection.as_str() {
        "1" => (
            ChatBackend::LlamaServer,
            None,
            "http://127.0.0.1:8080",
            "local-model",
            false,
        ),
        "2" => (
            ChatBackend::Native,
            Some(ChatProfile::Ollama),
            "http://localhost:11434/api",
            "llama3.2",
            false,
        ),
        "3" => (
            ChatBackend::OpenAiCompatible,
            Some(ChatProfile::OpenAi),
            "https://api.openai.com/v1",
            "gpt-4.1-mini",
            true,
        ),
        "4" => (
            ChatBackend::Native,
            Some(ChatProfile::OpenAiResponses),
            "https://api.openai.com/v1",
            "",
            true,
        ),
        "5" => (
            ChatBackend::OpenAiCompatible,
            Some(ChatProfile::OpenRouter),
            "https://openrouter.ai/api/v1",
            "",
            true,
        ),
        "6" => (
            ChatBackend::Native,
            Some(ChatProfile::Anthropic),
            "https://api.anthropic.com/v1",
            "",
            true,
        ),
        "7" => (
            ChatBackend::Native,
            Some(ChatProfile::Google),
            "https://generativelanguage.googleapis.com/v1beta",
            "",
            true,
        ),
        "8" => (
            ChatBackend::Native,
            Some(ChatProfile::Cohere),
            "https://api.cohere.com/v2",
            "",
            true,
        ),
        "9" => (
            ChatBackend::OpenAiCompatible,
            Some(ChatProfile::Custom),
            "",
            "",
            true,
        ),
        _ => return Err("choose a provider from 1 to 9".into()),
    };
    let endpoint = ask(&mut editor, "API base URL", default_url)?;
    let model = ask(&mut editor, "Model id", default_model)?;
    let mut secrets = BTreeMap::new();
    secrets.extend(read_secrets(&secrets_path(path))?);
    let api_key_env = if needs_key {
        if env::var_os(CHAT_API_KEY_ENV).is_none() {
            let secret = ask_secret_visible(&mut editor, CHAT_API_KEY_PROMPT)?;
            if !secret.is_empty() {
                secrets.insert(CHAT_API_KEY_ENV.to_owned(), secret);
            }
        }
        Some(CHAT_API_KEY_ENV.to_owned())
    } else {
        None
    };
    println!(
        "\nDecision Model runtime:\n  1) Laya standalone server\n  2) llama.cpp server (including Laya-GGUF)\n  3) Skip Decision Model"
    );
    let decision_choice = ask(&mut editor, "Choose Decision Model runtime 1-3", "1")?;
    let decision = match decision_choice.as_str() {
        "1" | "2" => {
            let backend = if decision_choice == "1" {
                DecisionBackend::LayaServer
            } else {
                DecisionBackend::LlamaServer
            };
            let (default_url, default_model) = if backend == DecisionBackend::LayaServer {
                ("http://127.0.0.1:18000", "")
            } else {
                ("http://127.0.0.1:8080", "local-model")
            };
            let decision_url = ask(&mut editor, "Decision Model API base URL", default_url)?;
            let model_label = if backend == DecisionBackend::LayaServer {
                "Laya checkpoint/model id"
            } else {
                "llama-server model id"
            };
            let decision_model = ask(&mut editor, model_label, default_model)?;
            let key_name = ask(
                &mut editor,
                "Decision Model API key environment variable (blank for none)",
                "",
            )?;
            let api_key_env = if key_name.is_empty() {
                None
            } else {
                if env::var_os(&key_name).is_none() {
                    let secret = rpassword::prompt_password(format!(
                        "Value for {key_name} (leave empty to set it in your shell): "
                    ))?;
                    if !secret.is_empty() {
                        secrets.insert(key_name.clone(), secret);
                    }
                }
                Some(key_name)
            };
            Some(DecisionConfig {
                backend,
                base_url: decision_url,
                model: (!decision_model.is_empty()).then_some(decision_model),
                api_key_env,
            })
        }
        "3" => None,
        _ => return Err("choose a Decision Model runtime from 1 to 3".into()),
    };
    let config = Config {
        mcp: Vec::new(),
        workspace: None,
        workspace_writes: false,
        workspace_executables: Default::default(),
        chat: ChatConfig {
            backend,
            profile,
            base_url: endpoint,
            model,
            api_key_env,
        },
        decision,
        max_tool_turns: default_tool_turns(),
    };
    validate_config(&config)?;
    write_config(path, &config)?;
    write_secrets(&secrets_path(path), &secrets)?;
    println!("Configuration saved to {}", path.display());
    if let Some(name) = &config.chat.api_key_env
        && !secrets.contains_key(name)
        && env::var_os(name).is_none()
    {
        println!("Set {name} in your shell before chatting; its value was not stored.");
    }
    Ok(config)
}

fn run_config_command(command: &str, args: &[String]) -> Result<(), Box<dyn Error>> {
    match command {
        "setup" => {
            let path = args.first().map(PathBuf::from).unwrap_or_else(config_path);
            setup_wizard(&path)?;
        }
        "init" => {
            let path = args.first().map(PathBuf::from).unwrap_or_else(config_path);
            if path.exists() {
                return Err(format!("config already exists: {}", path.display()).into());
            }
            let config = Config::default();
            write_config(&path, &config)?;
            println!("Wrote {}", path.display());
        }
        "show" | "validate" => {
            let path = args.first().map(PathBuf::from).unwrap_or_else(config_path);
            let config = read_config(&path)?;
            validate_config(&config)?;
            if command == "show" {
                println!("{}", serde_json::to_string_pretty(&config)?);
            } else {
                println!("Configuration is valid: {}", path.display());
            }
        }
        "set" => {
            if args.len() < 2 {
                return Err("set requires a dotted key and value".into());
            }
            let path = args.get(2).map(PathBuf::from).unwrap_or_else(config_path);
            let mut value: Value = serde_json::from_slice(&fs::read(&path)?)?;
            if args[0] == "workspace" && value.get("workspace").is_none() {
                value
                    .as_object_mut()
                    .ok_or("invalid config")?
                    .insert("workspace".into(), Value::Null);
            }
            set_dotted(&mut value, &args[0], &args[1])?;
            let config: Config = serde_json::from_value(value)?;
            validate_config(&config)?;
            write_config(&path, &config)?;
        }
        _ => usage(),
    }
    Ok(())
}

fn validate_config(config: &Config) -> Result<(), Box<dyn Error>> {
    for server in &config.mcp {
        if server.program.trim().is_empty()
            || server.tools.is_empty()
            || server.tools.iter().any(|name| name.trim().is_empty())
        {
            return Err(
                "MCP requires a program and explicitly trusted read-only tool names".into(),
            );
        }
    }
    if config.chat.base_url.trim().is_empty()
        || config.chat.model.trim().is_empty()
        || config.max_tool_turns == 0
        || config.max_tool_turns > 32
    {
        return Err(
            "chat endpoint/model must be non-empty and max_tool_turns must be 1..=32".into(),
        );
    }
    if let Some(decision) = &config.decision
        && (decision.base_url.trim().is_empty()
            || decision
                .model
                .as_deref()
                .is_some_and(|model| model.trim().is_empty())
            || (decision.backend == DecisionBackend::LlamaServer && decision.model.is_none()))
    {
        return Err(
            "decision endpoint must be non-empty; llama-server also requires a model id".into(),
        );
    }
    let profile_matches_backend = matches!(
        (config.chat.backend, config.chat.profile),
        (ChatBackend::LlamaServer, None)
            | (
                ChatBackend::OpenAiCompatible,
                None | Some(ChatProfile::OpenAi | ChatProfile::OpenRouter | ChatProfile::Custom),
            )
            | (
                ChatBackend::Native,
                Some(
                    ChatProfile::Ollama
                        | ChatProfile::Anthropic
                        | ChatProfile::Google
                        | ChatProfile::Cohere
                        | ChatProfile::OpenAiResponses,
                ),
            )
    );
    if !profile_matches_backend {
        return Err("chat backend and provider profile do not match".into());
    }
    Ok(())
}

fn skill_command(args: &[String]) -> Result<(), Box<dyn Error>> {
    use std::collections::BTreeSet;
    use vectora_engine::skill_store::{InstalledSkill, SqliteSkillStore};
    let [database, scope, operation, rest @ ..] = args else {
        return Err("use skills <database> <scope> list|install|remove|snapshot|replay ...".into());
    };
    let sources: BTreeSet<String> = env::var("ENGINE_TRUSTED_SKILL_SOURCES")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let mut store = SqliteSkillStore::open(Path::new(database), sources)?;
    match operation.as_str() {
        "list" if rest.is_empty() => {
            println!("{}", serde_json::to_string_pretty(&store.list(scope)?)?)
        }
        "install" if rest.len() == 1 => {
            let entries: Vec<InstalledSkill> = serde_json::from_slice(&fs::read(&rest[0])?)?;
            store.install(scope, entries)?;
        }
        "remove" if rest.len() == 1 => store.remove(scope, &rest[0])?,
        "snapshot" if !rest.is_empty() => println!(
            "{}",
            serde_json::to_string_pretty(&store.snapshot(scope, &rest[0], &rest[1..])?)?
        ),
        "replay" if rest.len() == 1 => println!(
            "{}",
            serde_json::to_string_pretty(&store.replay(scope, &rest[0])?)?
        ),
        _ => return Err("invalid skills operation or arguments".into()),
    }
    Ok(())
}

fn set_dotted(root: &mut Value, dotted: &str, text: &str) -> Result<(), Box<dyn Error>> {
    let keys: Vec<_> = dotted.split('.').collect();
    if keys.is_empty() || keys.iter().any(|key| key.is_empty()) {
        return Err("invalid dotted config key".into());
    }
    let mut current = root;
    for key in &keys[..keys.len() - 1] {
        current = current.get_mut(*key).ok_or("unknown config key")?;
    }
    let target = current
        .get_mut(keys[keys.len() - 1])
        .ok_or("unknown config key")?;
    let replacement = match target {
        Value::String(_) => Value::String(text.to_owned()),
        Value::Number(_) => Value::Number(text.parse::<u64>()?.into()),
        Value::Bool(_) => Value::Bool(text.parse()?),
        Value::Null => Value::String(text.to_owned()),
        _ => return Err("only existing string, number, or boolean fields can be set".into()),
    };
    *target = replacement;
    Ok(())
}

fn main_result() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help");
    if matches!(command, "setup" | "init" | "show" | "validate" | "set") {
        return run_config_command(command, &args[1..]);
    }
    if command == "help" || command == "--help" || command == "-h" {
        usage();
        return Ok(());
    }
    Ok(())
}

fn initial_history() -> Vec<Message> {
    vec![Message::text(
        MessageRole::System,
        "You are a concise assistant. Use the calculator tool for arithmetic; never invent tool results.",
    )]
}

async fn run_chat(
    config: &Config,
    config_path: &Path,
    resume: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let client = make_chat_client(&config.chat, config_path)?;
    let mut registry = runtime::ToolRegistry::for_config(config).await?;
    let mut editor = DefaultEditor::new()?;
    let mut session = session::Session::open(config_path, resume)?;
    println!("Sessão {}. Use /help para comandos.", session.id());
    loop {
        match editor.readline("you> ") {
            Ok(line) => {
                let line = line.trim();
                match line {
                    "" => continue,
                    "/exit" | "/quit" => break,
                    "/help" => {
                        println!("/help /new /session /tools /exit");
                        continue;
                    }
                    "/tools" => {
                        for tool in registry.contracts() {
                            println!("{}", tool.name);
                        }
                        continue;
                    }
                    "/session" => {
                        println!("{}", session.id());
                        continue;
                    }
                    "/new" => {
                        session = session::Session::open(config_path, None)?;
                        println!("Sessão {}", session.id());
                        continue;
                    }
                    _ if line.starts_with('/') => {
                        eprintln!("Comando desconhecido. Use /help.");
                        continue;
                    }
                    _ => {}
                }
                let _ = editor.add_history_entry(line);
                if let Err(error) =
                    execute_turn(&client, config, &registry, &mut session, line).await
                {
                    eprintln!("engine-cli: {error}");
                    // A cancelled MCP exchange may leave unread protocol frames.
                    registry.close().await;
                    registry = runtime::ToolRegistry::for_config(config).await?;
                }
            }
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => break,
            Err(error) => return Err(error.into()),
        }
    }
    registry.close().await;
    Ok(())
}

async fn execute_turn(
    client: &ChatClient,
    config: &Config,
    registry: &runtime::ToolRegistry,
    session: &mut session::Session,
    prompt: &str,
) -> Result<(), Box<dyn Error>> {
    session.start_turn(prompt)?;
    drive_session_turn(client, config, registry, session, false).await
}

async fn drive_session_turn(
    client: &ChatClient,
    config: &Config,
    registry: &runtime::ToolRegistry,
    session: &mut session::Session,
    resume: bool,
) -> Result<(), Box<dyn Error>> {
    let run_id = session.active_run().ok_or("turno não iniciado")?.to_owned();
    let session_id = session.id().to_owned();
    let mut loop_store = session.loop_store()?;
    let mut history = initial_history();
    history.extend_from_slice(session.messages());
    let start = history.len();
    if resume {
        history.extend(loop_store.transcript(&run_id, &format!("{run_id}-turn"))?);
        if let Some(state) = loop_store.load_latest(&run_id, &format!("{run_id}-turn"))?
            && state.loop_state.phase == vectora_engine::harness::ModelToolLoopPhase::Completed
        {
            session.finish_turn(&history[start..])?;
            return Ok(());
        }
    }
    let mut record_projection = |snapshot: &vectora_engine::context_window::ContextSnapshot| {
        session.record_projection(snapshot)
    };
    let result = tokio::select! {
        result = runtime::turn(client, &config.chat, registry, runtime::TurnIdentity { thread_id: &session_id, run_id: run_id.clone(), store: &mut loop_store, resume }, &mut history, config.max_tool_turns, &mut record_projection) => Some(result),
        _ = tokio::signal::ctrl_c() => None,
    };
    match result {
        Some(result) => result?,
        None => {
            let turn_id = format!("{run_id}-turn");
            if let Some(state) = loop_store.load_latest(&run_id, &turn_id)? {
                loop_store.cancel(&state, &format!("cancel:{run_id}"))?;
            }
            return Err("turno cancelado; verifique a sessão antes de retomá-la".into());
        }
    }
    println!();
    session.finish_turn(&history[start + 1..])?;
    Ok(())
}

#[tokio::main]
async fn main() {
    let result = async {
        let args: Vec<String> = env::args().skip(1).collect();
        let command = args.first().map(String::as_str).unwrap_or("chat");
        if command == "--version" || command == "-V" {
            println!("engine-cli {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        if command == "decision" {
            if args.len() != 5 || args[1] != "evaluate" {
                return Err(
                    "uso: engine-cli decision evaluate <config.json> <purpose> <request.json>"
                        .into(),
                );
            }
            let config = serde_json::from_str(&fs::read_to_string(&args[2])?)?;
            let purpose = serde_json::from_value(serde_json::Value::String(args[3].clone()))?;
            let request = serde_json::from_str(&fs::read_to_string(&args[4])?)?;
            let coordinator = vectora_engine::decisions::DecisionCoordinator::new(config)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&coordinator.evaluate(purpose, request).await)?
            );
            return Ok(());
        }
        if command == "services" {
            return services::run(&args[1..]).await;
        }
        if command == "skills" {
            return skill_command(&args[1..]);
        }
        if command == "workspace" {
            return workspace::command(&args[1..]).await;
        }
        if command == "program" {
            return runtime::program_command(&args[1..]).await;
        }
        if command == "automation" {
            return runtime::automation_command(&args[1..]).await;
        }
        if command == "candle" {
            #[cfg(feature = "candle")]
            return runtime::candle(&args[1..]).await;
            #[cfg(not(feature = "candle"))]
            return Err("recompile engine-cli with --features candle".into());
        }
        if matches!(
            command,
            "setup" | "init" | "show" | "validate" | "set" | "help" | "--help" | "-h"
        ) {
            return main_result();
        }
        let path = if command == "chat" {
            args.get(1).map(PathBuf::from).unwrap_or_else(config_path)
        } else if command == "decide" {
            args.get(2).map(PathBuf::from).unwrap_or_else(config_path)
        } else {
            config_path()
        };
        if command == "session" && args.get(1).map(String::as_str) == Some("list") {
            for (id, title) in session::list(&path)? {
                println!("{id}\t{title}");
            }
            return Ok(());
        }
        let config = if command == "chat" && !path.exists() {
            setup_wizard(&path)?
        } else {
            read_config(&path)?
        };
        validate_config(&config)?;
        match command {
            "chat" => run_chat(&config, &path, None).await?,
            "run" => {
                let prompt = args
                    .get(1)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("run requires a prompt")?;
                let client = make_chat_client(&config.chat, &path)?;
                let registry = runtime::ToolRegistry::for_config(&config).await?;
                let mut session = session::Session::open(&path, None)?;
                let result = execute_turn(&client, &config, &registry, &mut session, prompt).await;
                registry.close().await;
                result?;
                eprintln!("Sessão {}", session.id());
            }
            "session" => match args.get(1).map(String::as_str) {
                Some("list") => {
                    for (id, title) in session::list(&path)? {
                        println!("{id}\t{title}");
                    }
                }
                Some("resume") => {
                    let id = args.get(2).ok_or("session resume requires an id")?;
                    run_chat(&config, &path, Some(id)).await?;
                }
                Some("abandon") => {
                    let id = args.get(2).ok_or("session abandon requires a session id")?;
                    let run = args.get(3).ok_or("session abandon requires a run id")?;
                    if args.get(4).map(String::as_str) != Some("--reconciled") {
                        return Err(
                            "reconcile external effects first, then pass --reconciled".into()
                        );
                    }
                    session::Session::open(&path, Some(id))?.abandon_turn(run)?;
                }
                Some("inspect") => {
                    let id = args.get(2).ok_or("session inspect requires a session id")?;
                    let session = session::Session::open(&path, Some(id))?;
                    println!(
                        "Sessão {id}\nTurno ativo: {}",
                        session.active_run().unwrap_or("nenhum")
                    );
                    if let Some(run) = session.active_run()
                        && let Some(state) = session
                            .loop_store()?
                            .load_latest(run, &format!("{run}-turn"))?
                    {
                        println!("{}", serde_json::to_string_pretty(&state)?);
                    }
                }
                Some("continue") => {
                    let id = args
                        .get(2)
                        .ok_or("session continue requires a session id")?;
                    let mut session = session::Session::open(&path, Some(id))?;
                    let client = make_chat_client(&config.chat, &path)?;
                    let registry = runtime::ToolRegistry::for_config(&config).await?;
                    let result =
                        drive_session_turn(&client, &config, &registry, &mut session, true).await;
                    registry.close().await;
                    result?;
                }
                Some("reconcile") => {
                    let id = args
                        .get(2)
                        .ok_or("session reconcile requires a session id")?;
                    let file = args
                        .get(3)
                        .ok_or("session reconcile requires a tool result JSON file")?;
                    let session = session::Session::open(&path, Some(id))?;
                    let run = session.active_run().ok_or("nenhum turno ativo")?;
                    let turn = format!("{run}-turn");
                    let mut store = session.loop_store()?;
                    let mut state = store.load_latest(run, &turn)?.ok_or("checkpoint ausente")?;
                    if matches!(
                        state.loop_state.phase,
                        vectora_engine::harness::ModelToolLoopPhase::AwaitingToolResults
                            | vectora_engine::harness::ModelToolLoopPhase::Cancelling
                    ) {
                        state = store.recover(&state, &format!("recover:{run}"))?.state;
                    }
                    let result: vectora_engine::harness::ToolResult =
                        serde_json::from_slice(&std::fs::read(file)?)?;
                    let operation = format!("reconcile:{run}:{}", result.call_id);
                    let transition = store.reconcile_tool_result(&state, result, &operation)?;
                    println!("{}", serde_json::to_string_pretty(&transition.state)?);
                }
                _ => {
                    return Err(
                        "use session list, resume, inspect, continue, reconcile, or abandon".into(),
                    );
                }
            },
            "decide" => {
                let prompt = args.get(1).ok_or("decide requires a prompt")?;
                let decision = config
                    .decision
                    .as_ref()
                    .ok_or("no decision endpoint configured")?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&decide(decision, prompt, &path).await?)?
                );
            }
            _ => usage(),
        }
        Ok::<(), Box<dyn Error>>(())
    }
    .await;
    if let Err(error) = result {
        let _ = writeln!(io::stderr(), "engine-cli: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_keep_credentials_out_of_the_file() {
        let value = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(value["chat"]["backend"], "llama_server");
        assert_eq!(value["decision"]["backend"], "laya_server");
        assert_eq!(value["chat"]["api_key_env"], Value::Null);
        assert!(value.get("api_key").is_none());
    }

    #[test]
    fn gateway_api_key_uses_a_generic_internal_environment_name() {
        let config = ChatConfig {
            backend: ChatBackend::OpenAiCompatible,
            profile: Some(ChatProfile::Custom),
            base_url: "http://localhost:20128/v1".into(),
            model: "auto".into(),
            api_key_env: Some(CHAT_API_KEY_ENV.to_owned()),
        };
        let serialized = serde_json::to_value(config).unwrap();
        assert_eq!(serialized["api_key_env"], "ENGINE_API_KEY");
        assert!(serialized.get("api_key").is_none());
    }

    #[test]
    fn gateway_api_key_prompt_is_visible_and_not_added_to_editor_history() {
        assert!(CHAT_API_KEY_PROMPT.contains("visible"));
        assert!(!CHAT_API_KEY_PROMPT.contains("hidden"));
        assert!(!setup_editor_config().auto_add_history());
    }

    #[test]
    fn validates_optional_laya_checkpoint_and_required_llama_server_model() {
        let mut config = Config::default();
        config.decision.as_mut().unwrap().backend = DecisionBackend::LlamaServer;
        assert!(validate_config(&config).is_err());
        config.decision.as_mut().unwrap().model = Some("decision-model".into());
        validate_config(&config).unwrap();
        config.decision.as_mut().unwrap().backend = DecisionBackend::LayaServer;
        config.decision.as_mut().unwrap().model = None;
        validate_config(&config).unwrap();
    }

    #[test]
    fn config_set_updates_only_existing_fields() {
        let mut value = serde_json::to_value(Config::default()).unwrap();
        set_dotted(&mut value, "chat.model", "laya-GGUF").unwrap();
        assert_eq!(value["chat"]["model"], "laya-GGUF");
        assert!(set_dotted(&mut value, "chat.secret", "oops").is_err());
    }

    #[test]
    fn config_accepts_named_and_custom_openai_compatible_profiles() {
        for (backend, profile) in [
            ("open_ai_compatible", "openai"),
            ("open_ai_compatible", "openrouter"),
            ("native", "ollama"),
            ("open_ai_compatible", "custom"),
            ("native", "anthropic"),
            ("native", "google"),
            ("native", "cohere"),
            ("native", "openai_responses"),
        ] {
            let config: Config = serde_json::from_value(json!({
                "chat": {
                    "backend": backend,
                    "profile": profile,
                    "base_url": "https://gateway.example/v1",
                    "model": "test-model",
                    "api_key_env": "ROUTER_KEY"
                },
                "max_tool_turns": 6
            }))
            .unwrap();
            validate_config(&config).unwrap();
        }
    }

    #[test]
    fn builds_each_supported_provider_client_without_network_access() {
        let config_path = env::temp_dir().join(format!(
            "engine-cli-provider-config-{}.json",
            std::process::id()
        ));
        let secrets_path = secrets_path(&config_path);
        write_secrets(
            &secrets_path,
            &BTreeMap::from([("CHAT_KEY".to_owned(), "test-credential".to_owned())]),
        )
        .unwrap();
        let providers = [
            (ChatBackend::LlamaServer, None, None),
            (
                ChatBackend::OpenAiCompatible,
                Some(ChatProfile::OpenAi),
                Some("CHAT_KEY".to_owned()),
            ),
            (
                ChatBackend::OpenAiCompatible,
                Some(ChatProfile::OpenRouter),
                Some("CHAT_KEY".to_owned()),
            ),
            (
                ChatBackend::OpenAiCompatible,
                Some(ChatProfile::Custom),
                Some("CHAT_KEY".to_owned()),
            ),
            (ChatBackend::Native, Some(ChatProfile::Ollama), None),
            (
                ChatBackend::Native,
                Some(ChatProfile::Anthropic),
                Some("CHAT_KEY".to_owned()),
            ),
            (
                ChatBackend::Native,
                Some(ChatProfile::Google),
                Some("CHAT_KEY".to_owned()),
            ),
            (
                ChatBackend::Native,
                Some(ChatProfile::Cohere),
                Some("CHAT_KEY".to_owned()),
            ),
            (
                ChatBackend::Native,
                Some(ChatProfile::OpenAiResponses),
                Some("CHAT_KEY".to_owned()),
            ),
        ];
        for (backend, profile, api_key_env) in providers {
            let config = ChatConfig {
                backend,
                profile,
                base_url: "https://provider.example/v1".into(),
                model: "test-model".into(),
                api_key_env,
            };
            make_chat_client(&config, &config_path).unwrap();
        }
        fs::remove_file(secrets_path).unwrap();
    }

    #[test]
    fn secret_file_roundtrips_and_rejects_group_or_world_access_on_unix() {
        let path = env::temp_dir().join(format!("engine-cli-secrets-{}.json", std::process::id()));
        let secrets = BTreeMap::from([("ROUTER_KEY".to_owned(), "hidden-test-value".to_owned())]);
        write_secrets(&path, &secrets).unwrap();
        assert_eq!(read_secrets(&path).unwrap(), secrets);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(read_secrets(&path).is_err());
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn calculator_obeys_precedence_and_rejects_code_and_non_finite_values() {
        assert_eq!(evaluate("2 + 3 * (4 - 1)").unwrap(), 11.0);
        assert_eq!(evaluate("-8 / 2 + 1").unwrap(), -3.0);
        assert!(evaluate("1 / 0").is_err());
        assert!(evaluate("std::process::exit(1)").is_err());
    }
}
