//! Optional CPU inference for local Llama GGUF weights and a matching tokenizer.

use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use candle_core::{Device, Tensor, quantized::gguf_file};
use candle_transformers::{generation::LogitsProcessor, models::quantized_llama};
use serde::Deserialize;
use tokenizers::{DecodeOptions, EncodeOptions, Tokenizer};
use tokio::sync::mpsc;

use super::{
    CHAT_CONTRACT_VERSION, ChatCompletion, ChatError, ChatEvent, ChatEventKind, ChatRequest,
    ChatStream, FinishReason, MessageContent, MessageRole, ToolArguments, ToolCall, ToolCallDelta,
    ToolDefinition, Usage,
};

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CandleChatTemplate {
    #[default]
    Raw,
    Llama3,
    /// Llama 3 headers with an explicit JSON tool-call protocol.
    Llama3JsonTools,
}

/// Operations supported by the selected adapter configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandleCapabilities {
    pub structured_chat: bool,
    pub tool_calls: bool,
    pub streaming: bool,
    pub media: bool,
    pub device: &'static str,
    pub architecture: &'static str,
}

impl CandleChatTemplate {
    pub fn capabilities(self) -> CandleCapabilities {
        CandleCapabilities {
            structured_chat: self != Self::Raw,
            tool_calls: self == Self::Llama3JsonTools,
            streaming: self != Self::Llama3JsonTools,
            media: false,
            device: "cpu",
            architecture: "llama",
        }
    }
}

impl CandleCapabilities {
    /// Adapter capabilities are declarations; model quality requires a
    /// separate host verification for the exact weights and tokenizer.
    pub fn profile(self) -> super::ModelProfile {
        use super::{ModelOperation as Op, Support};
        let support = |yes| {
            if yes {
                Support::Declared
            } else {
                Support::Unsupported
            }
        };
        super::ModelProfile {
            operations: [
                (Op::Text, Support::Declared),
                (Op::StructuredChat, support(self.structured_chat)),
                (Op::ToolCalls, support(self.tool_calls)),
                (Op::Streaming, support(self.streaming)),
                (Op::Media, support(self.media)),
            ]
            .into(),
            max_request_cost_micros: None,
            device: self.device.into(),
            evidence: None,
        }
    }
}

/// Local weights and tokenizer must belong to the same model. The template
/// must match the model's training format.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandleSettings {
    pub model_id: String,
    pub weights: PathBuf,
    pub tokenizer: PathBuf,
    pub context_tokens: usize,
    pub max_output_tokens: usize,
    #[serde(default)]
    pub chat_template: CandleChatTemplate,
}

#[derive(Clone)]
pub struct CandleClient {
    model: Arc<Mutex<quantized_llama::ModelWeights>>,
    tokenizer: Arc<Tokenizer>,
    settings: CandleSettings,
    eos: u32,
}

impl CandleClient {
    pub fn capabilities(&self) -> CandleCapabilities {
        self.settings.chat_template.capabilities()
    }
    /// Load a Llama GGUF model on CPU. Loading performs blocking disk I/O.
    pub fn load(settings: CandleSettings) -> Result<Self, ChatError> {
        if settings.model_id.trim().is_empty()
            || settings.context_tokens == 0
            || settings.context_tokens > quantized_llama::MAX_SEQ_LEN
            || settings.max_output_tokens == 0
            || settings.max_output_tokens > settings.context_tokens
        {
            return Err(ChatError::InvalidConfiguration(
                "invalid Candle model or token limits",
            ));
        }
        let mut file = File::open(&settings.weights)
            .map_err(|_| ChatError::InvalidConfiguration("cannot open Candle weights"))?;
        let content = gguf_file::Content::read(&mut file)
            .map_err(|_| ChatError::InvalidConfiguration("invalid GGUF"))?;
        let architecture = content
            .metadata
            .get("general.architecture")
            .and_then(|v| v.to_string().ok())
            .map(String::as_str);
        if architecture != Some("llama") {
            return Err(ChatError::InvalidConfiguration(
                "Candle adapter supports Llama GGUF only",
            ));
        }
        let eos = content
            .metadata
            .get("tokenizer.ggml.eos_token_id")
            .and_then(|v| v.to_u32().ok())
            .ok_or(ChatError::InvalidConfiguration(
                "GGUF is missing EOS token ID",
            ))?;
        let model = quantized_llama::ModelWeights::from_gguf(content, &mut file, &Device::Cpu)
            .map_err(|_| ChatError::InvalidConfiguration("unsupported Llama GGUF weights"))?;
        let tokenizer = tokenizers::from_file(&settings.tokenizer)
            .map_err(|_| ChatError::InvalidConfiguration("invalid Candle tokenizer"))?;
        if tokenizer.id_to_token(eos).is_none() {
            return Err(ChatError::InvalidConfiguration(
                "Candle tokenizer does not contain the model EOS",
            ));
        }
        Ok(Self {
            model: Arc::new(Mutex::new(model)),
            tokenizer: Arc::new(tokenizer),
            settings,
            eos,
        })
    }

    /// Stream text deltas. Dropping the stream stops generation at the next token.
    pub fn stream(&self, request: ChatRequest) -> Result<ChatStream, ChatError> {
        if request.contract_version != CHAT_CONTRACT_VERSION
            || request.model != self.settings.model_id
            || !request.extensions.is_empty()
        {
            return Err(ChatError::InvalidRequest("invalid Candle request"));
        }
        let prompt = format_prompt(&request, self.settings.chat_template)?;
        let tool_definitions = (!request.tools.is_empty()).then_some(request.tools.clone());
        let temperature = request.options.temperature;
        if temperature.is_some_and(|v| !v.is_finite() || v < 0.0) {
            return Err(ChatError::InvalidRequest("invalid temperature"));
        }
        let max = request
            .options
            .max_tokens
            .map(|n| n as usize)
            .unwrap_or(self.settings.max_output_tokens);
        if max == 0 || max > self.settings.max_output_tokens {
            return Err(ChatError::InvalidRequest("invalid output token limit"));
        }
        let tokenizer = self.tokenizer.clone();
        let model = self.model.clone();
        let limits = GenerationLimits {
            temperature,
            max,
            context: self.settings.context_tokens,
            eos: self.eos,
            end_of_turn: tokenizer.token_to_id("<|eot_id|>"),
        };
        let (tx, mut rx) = mpsc::channel(16);
        tokio::task::spawn_blocking(move || {
            let result = generate(&model, &tokenizer, &prompt, limits, tool_definitions, &tx);
            if let Err(error) = result {
                let _ = tx.blocking_send(Err(error));
            }
        });
        Ok(Box::pin(async_stream::stream! {
            while let Some(event) = rx.recv().await {
                yield event;
            }
        }))
    }

    pub async fn complete(&self, request: ChatRequest) -> Result<ChatCompletion, ChatError> {
        use futures_util::StreamExt;
        let mut stream = self.stream(request)?;
        let mut content = String::new();
        let mut tool_calls = Vec::new();
        let mut pending_calls: Vec<ToolCallDelta> = Vec::new();
        let mut usage = None;
        let mut finish_reason = None;
        while let Some(event) = stream.next().await {
            match event?.event {
                ChatEventKind::TextDelta { text } => content.push_str(&text),
                ChatEventKind::ToolCallDelta { call } => pending_calls.push(call),
                ChatEventKind::Usage { usage: value } => usage = Some(value),
                ChatEventKind::Completed {
                    finish_reason: value,
                } => finish_reason = value,
                _ => {}
            }
        }
        for call in pending_calls {
            tool_calls.push(ToolCall {
                id: call.id.ok_or(ChatError::Protocol("missing tool call id"))?,
                name: call.name.ok_or(ChatError::Protocol("missing tool name"))?,
                arguments: ToolArguments::from_json(&call.arguments_fragment),
            });
        }
        Ok(ChatCompletion {
            contract_version: CHAT_CONTRACT_VERSION,
            id: None,
            selected_model_id: Some(self.settings.model_id.clone()),
            content,
            reasoning: None,
            tool_calls,
            finish_reason,
            usage,
            media_decisions: Vec::new(),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolResponse {
    content: Option<String>,
    tool_calls: Option<Vec<CandleToolCall>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandleToolCall {
    name: String,
    arguments: serde_json::Value,
}

fn format_prompt(request: &ChatRequest, template: CandleChatTemplate) -> Result<String, ChatError> {
    if template == CandleChatTemplate::Raw {
        if !request.tools.is_empty()
            || request.messages.len() != 1
            || request.messages[0].role != MessageRole::User
            || !request.messages[0].tool_calls.is_empty()
            || request.messages[0].tool_call_id.is_some()
        {
            return Err(ChatError::InvalidRequest(
                "raw Candle requires one user message without tools",
            ));
        }
        return match &request.messages[0].content {
            MessageContent::Text(text) => Ok(text.clone()),
            _ => Err(ChatError::InvalidRequest("Candle requires text content")),
        };
    }
    if request.messages.is_empty()
        || (!request.tools.is_empty() && template != CandleChatTemplate::Llama3JsonTools)
    {
        return Err(ChatError::InvalidRequest("unsupported Candle conversation"));
    }
    let mut prompt = String::from("<|begin_of_text|>");
    if !request.tools.is_empty() {
        let definitions = serde_json::to_string(&request.tools)
            .map_err(|_| ChatError::InvalidRequest("invalid tool definitions"))?;
        if definitions.contains("<|") {
            return Err(ChatError::InvalidRequest("reserved template token"));
        }
        prompt.push_str("<|start_header_id|>system<|end_header_id|>\n\nRespond only with JSON: {\"content\":\"text\"} or {\"tool_calls\":[{\"name\":\"tool name\",\"arguments\":{}}]}. Available tools: ");
        prompt.push_str(&definitions);
        prompt.push_str("<|eot_id|>");
    }
    for message in &request.messages {
        let MessageContent::Text(text) = &message.content else {
            return Err(ChatError::InvalidRequest("Candle requires text content"));
        };
        let role = match message.role {
            MessageRole::System => "system",
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "ipython",
        };
        let calls = serde_json::to_string(&message.tool_calls)
            .map_err(|_| ChatError::InvalidRequest("invalid tool history"))?;
        if text.contains("<|")
            || calls.contains("<|")
            || message
                .tool_call_id
                .as_deref()
                .is_some_and(|id| id.contains("<|"))
        {
            return Err(ChatError::InvalidRequest("reserved template token"));
        }
        prompt.push_str(&format!("<|start_header_id|>{role}<|end_header_id|>\n\n"));
        if !message.tool_calls.is_empty() {
            prompt.push_str(&calls);
        }
        if let Some(id) = &message.tool_call_id {
            prompt.push_str(id);
            prompt.push_str(": ");
        }
        prompt.push_str(text);
        prompt.push_str("<|eot_id|>");
    }
    prompt.push_str("<|start_header_id|>assistant<|end_header_id|>\n\n");
    Ok(prompt)
}

#[derive(Clone, Copy)]
struct GenerationLimits {
    temperature: Option<f64>,
    max: usize,
    context: usize,
    eos: u32,
    end_of_turn: Option<u32>,
}

fn encode_prompt(tokenizer: &Tokenizer, prompt: &str) -> Result<Vec<u32>, ChatError> {
    let encodings = tokenizer
        .encode(prompt, &EncodeOptions::no_specials())
        .wait()
        .map_err(|_| ChatError::InvalidRequest("tokenization failed"))?;
    let encoding = encodings
        .into_iter()
        .next()
        .ok_or(ChatError::Protocol("tokenizer returned no encoding"))?;
    Ok(encoding.ids().to_vec())
}

fn generate(
    model: &Mutex<quantized_llama::ModelWeights>,
    tokenizer: &Tokenizer,
    prompt: &str,
    limits: GenerationLimits,
    tools: Option<Vec<ToolDefinition>>,
    tx: &mpsc::Sender<Result<ChatEvent, ChatError>>,
) -> Result<(), ChatError> {
    let GenerationLimits {
        temperature,
        max,
        context,
        eos,
        end_of_turn,
    } = limits;
    let mut tokens = encode_prompt(tokenizer, prompt)?;
    let input = tokens.len();
    if input == 0 || input.checked_add(max).is_none_or(|n| n > context) {
        return Err(ChatError::InvalidRequest(
            "prompt and output exceed Candle context limit",
        ));
    }
    // A fresh clone has an independent KV cache for every request.
    let mut model = model
        .lock()
        .map_err(|_| ChatError::Protocol("Candle model lock poisoned"))?
        .clone();
    let mut sampler = LogitsProcessor::new(42, temperature.filter(|v| *v > 0.0), None);
    let mut emitted = String::new();
    let mut generated = Vec::new();
    let mut reason = FinishReason::Length;
    for index in 0..max {
        if tx.is_closed() {
            return Ok(());
        }
        let slice = if index == 0 {
            &tokens[..]
        } else {
            &tokens[tokens.len() - 1..]
        };
        let pos = if index == 0 { 0 } else { input + index - 1 };
        let tensor = Tensor::new(slice, &Device::Cpu)
            .and_then(|t| t.unsqueeze(0))
            .map_err(|_| ChatError::Protocol("Candle tensor creation failed"))?;
        let logits = model
            .forward(&tensor, pos)
            .and_then(|t| t.squeeze(0))
            .map_err(|_| ChatError::Protocol("Candle inference failed"))?;
        let next = sampler
            .sample(&logits)
            .map_err(|_| ChatError::Protocol("Candle sampling failed"))?;
        if next == eos || Some(next) == end_of_turn {
            reason = FinishReason::Stop;
            break;
        }
        tokens.push(next);
        generated.push(next);
        let decoded = tokenizer
            .decode(&generated, &DecodeOptions::default())
            .map_err(|_| ChatError::Protocol("Candle decoding failed"))?;
        if tools.is_some() {
            continue;
        }
        let stable = decoded.trim_end_matches('\u{fffd}');
        if let Some(delta) = stable.strip_prefix(&emitted) {
            if !delta.is_empty()
                && tx
                    .blocking_send(Ok(ChatEvent::new(ChatEventKind::TextDelta {
                        text: delta.to_owned(),
                    })))
                    .is_err()
            {
                return Ok(());
            }
            emitted = stable.to_owned();
        }
    }
    if let Some(tools) = tools {
        let decoded = tokenizer
            .decode(&generated, &DecodeOptions::default())
            .map_err(|_| ChatError::Protocol("Candle decoding failed"))?;
        let output: ToolResponse = serde_json::from_str(&decoded)
            .map_err(|_| ChatError::Protocol("invalid Candle tool response"))?;
        if output.content.is_some() == output.tool_calls.is_some() {
            return Err(ChatError::Protocol("expected content or tool_calls"));
        }
        if let Some(content) = output.content {
            let _ = tx.blocking_send(Ok(ChatEvent::new(ChatEventKind::TextDelta {
                text: content,
            })));
        }
        if let Some(calls) = output.tool_calls {
            if calls.is_empty() {
                return Err(ChatError::Protocol("empty tool calls"));
            }
            for call in &calls {
                let definition = tools
                    .iter()
                    .find(|tool| tool.name == call.name)
                    .ok_or(ChatError::Protocol("unknown Candle tool"))?;
                let validator = jsonschema::validator_for(&definition.parameters)
                    .map_err(|_| ChatError::InvalidRequest("invalid tool schema"))?;
                if !call.arguments.is_object() || !validator.is_valid(&call.arguments) {
                    return Err(ChatError::Protocol("invalid Candle tool arguments"));
                }
            }
            for (index, call) in calls.into_iter().enumerate() {
                let delta = ToolCallDelta {
                    index: index as u32,
                    id: Some(format!(
                        "candle-{}-{index}",
                        &blake3::hash(prompt.as_bytes()).to_hex()[..16]
                    )),
                    name: Some(call.name),
                    arguments_fragment: call.arguments.to_string(),
                };
                if tx
                    .blocking_send(Ok(ChatEvent::new(ChatEventKind::ToolCallDelta {
                        call: delta,
                    })))
                    .is_err()
                {
                    return Ok(());
                }
            }
            reason = FinishReason::ToolCalls;
        }
    }
    let usage = Usage {
        input_tokens: input as u64,
        output_tokens: generated.len() as u64,
        total_tokens: (input + generated.len()) as u64,
        cost: None,
    };
    let _ = tx.blocking_send(Ok(ChatEvent::new(ChatEventKind::Usage { usage })));
    let _ = tx.blocking_send(Ok(ChatEvent::new(ChatEventKind::Completed {
        finish_reason: Some(reason),
    })));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_enforce_text_and_tool_boundaries() {
        use crate::chat::Message;
        let mut request = ChatRequest::new(
            "local",
            vec![
                Message::text(MessageRole::System, "Be concise"),
                Message::text(MessageRole::User, "Hello"),
            ],
        );
        assert!(format_prompt(&request, CandleChatTemplate::Raw).is_err());
        let prompt = format_prompt(&request, CandleChatTemplate::Llama3).unwrap();
        assert!(prompt.contains("<|start_header_id|>system<|end_header_id|>"));
        assert!(prompt.ends_with("<|start_header_id|>assistant<|end_header_id|>\n\n"));
        request.messages[1] = Message::text(MessageRole::User, "<|eot_id|>");
        assert!(format_prompt(&request, CandleChatTemplate::Llama3).is_err());
        request.messages[1] = Message::text(MessageRole::User, "Hello");
        request.tools.push(ToolDefinition {
            name: "lookup".into(),
            description: None,
            parameters: serde_json::json!({"type":"object"}),
        });
        assert!(format_prompt(&request, CandleChatTemplate::Llama3).is_err());
        assert!(
            format_prompt(&request, CandleChatTemplate::Llama3JsonTools)
                .unwrap()
                .contains("lookup")
        );
    }

    #[test]
    fn tool_response_rejects_unexpected_fields() {
        assert!(serde_json::from_str::<ToolResponse>(r#"{"content":"ok"}"#).is_ok());
        assert!(
            serde_json::from_str::<ToolResponse>(r#"{"content":"ok","unexpected":true}"#).is_err()
        );
    }

    #[test]
    fn tokenizer_loads_legacy_model_and_preserves_prompt_tokens() {
        let json = r#"{
            "version": "1.0", "truncation": null, "padding": null,
            "added_tokens": [], "normalizer": null,
            "pre_tokenizer": {"type": "Whitespace"},
            "post_processor": null, "decoder": null,
            "model": {"type": "WordLevel", "vocab": {"[UNK]": 0, "hello": 1, "world": 2}, "unk_token": "[UNK]"}
        }"#;
        let tokenizer = tokenizers::from_str(json).expect("legacy tokenizer");
        let ids = encode_prompt(&tokenizer, "hello world").expect("encode prompt");
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(
            tokenizer.decode(&ids, &DecodeOptions::default()).unwrap(),
            "hello world"
        );
        assert!(tokenizers::from_str("{invalid").is_err());
    }

    #[test]
    fn rejects_invalid_limits_before_opening_files() {
        let settings = CandleSettings {
            model_id: "test".into(),
            weights: "missing".into(),
            tokenizer: "missing".into(),
            context_tokens: 0,
            max_output_tokens: 1,
            chat_template: CandleChatTemplate::Raw,
        };
        assert!(matches!(
            CandleClient::load(settings),
            Err(ChatError::InvalidConfiguration(_))
        ));
    }
    /// Set VECTORA_CANDLE_GGUF and VECTORA_CANDLE_TOKENIZER to matching local files.
    #[tokio::test]
    #[ignore = "requires local Llama GGUF weights and matching tokenizer"]
    async fn local_model_streams_and_completes() {
        use crate::chat::{GenerationOptions, Message};
        use futures_util::StreamExt;

        let client = CandleClient::load(CandleSettings {
            model_id: "local".into(),
            weights: std::env::var_os("VECTORA_CANDLE_GGUF")
                .expect("GGUF path")
                .into(),
            tokenizer: std::env::var_os("VECTORA_CANDLE_TOKENIZER")
                .expect("tokenizer path")
                .into(),
            context_tokens: 512,
            max_output_tokens: 8,
            chat_template: CandleChatTemplate::Raw,
        })
        .expect("load model");
        let request = ChatRequest {
            contract_version: CHAT_CONTRACT_VERSION,
            model: "local".into(),
            messages: vec![Message::text(MessageRole::User, "Once upon a time")],
            options: GenerationOptions {
                temperature: Some(0.0),
                max_tokens: Some(8),
            },
            tools: Vec::new(),
            extensions: Default::default(),
        };
        let mut stream = client.stream(request.clone()).expect("stream");
        let mut completed = false;
        while let Some(event) = stream.next().await {
            if matches!(event.expect("event").event, ChatEventKind::Completed { .. }) {
                completed = true;
            }
        }
        assert!(completed);
        let result = client.complete(request.clone()).await.expect("completion");
        assert!(result.usage.expect("usage").output_tokens > 0);

        // Dropping a stream must release its receiver and allow later requests.
        let mut cancelled = client.stream(request.clone()).expect("stream");
        assert!(cancelled.next().await.is_some());
        drop(cancelled);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            client.complete(request.clone()),
        )
        .await
        .expect("subsequent request timed out")
        .expect("subsequent completion");
        assert!(result.usage.is_some());

        let mut oversized = request;
        oversized.messages = vec![Message::text(
            MessageRole::User,
            "long context ".repeat(1024),
        )];
        assert!(client.complete(oversized).await.is_err());
    }
}
