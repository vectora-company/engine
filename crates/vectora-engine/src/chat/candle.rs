//! Optional CPU inference for local Llama GGUF weights and a matching tokenizer.

use std::{
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use candle_core::{Device, Tensor, quantized::gguf_file};
use candle_transformers::{generation::LogitsProcessor, models::quantized_llama};
use tokenizers::Tokenizer;
use tokio::sync::mpsc;

use super::{
    CHAT_CONTRACT_VERSION, ChatCompletion, ChatError, ChatEvent, ChatEventKind, ChatRequest,
    ChatStream, FinishReason, MessageContent, MessageRole, Usage,
};

/// Local files must belong to the same model. The prompt is passed to the
/// tokenizer as text; callers provide the model's chat template in the prompt.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandleSettings {
    pub model_id: String,
    pub weights: PathBuf,
    pub tokenizer: PathBuf,
    pub context_tokens: usize,
    pub max_output_tokens: usize,
}

#[derive(Clone)]
pub struct CandleClient {
    model: Arc<Mutex<quantized_llama::ModelWeights>>,
    tokenizer: Arc<Tokenizer>,
    settings: CandleSettings,
    eos: u32,
}

impl CandleClient {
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
        let tokenizer = Tokenizer::from_file(&settings.tokenizer)
            .map_err(|_| ChatError::InvalidConfiguration("invalid Candle tokenizer"))?;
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
            || !request.tools.is_empty()
            || !request.extensions.is_empty()
            || request.messages.len() != 1
            || request.messages[0].role != MessageRole::User
            || !request.messages[0].tool_calls.is_empty()
            || request.messages[0].tool_call_id.is_some()
        {
            return Err(ChatError::InvalidRequest(
                "Candle requires one text user message and no tools or extensions",
            ));
        }
        let MessageContent::Text(prompt) = &request.messages[0].content else {
            return Err(ChatError::InvalidRequest("Candle requires text content"));
        };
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
        let prompt = prompt.clone();
        let tokenizer = self.tokenizer.clone();
        let model = self.model.clone();
        let limits = GenerationLimits {
            temperature,
            max,
            context: self.settings.context_tokens,
            eos: self.eos,
        };
        let (tx, mut rx) = mpsc::channel(16);
        tokio::task::spawn_blocking(move || {
            let result = generate(&model, &tokenizer, &prompt, limits, &tx);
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
        let mut usage = None;
        let mut finish_reason = None;
        while let Some(event) = stream.next().await {
            match event?.event {
                ChatEventKind::TextDelta { text } => content.push_str(&text),
                ChatEventKind::Usage { usage: value } => usage = Some(value),
                ChatEventKind::Completed {
                    finish_reason: value,
                } => finish_reason = value,
                _ => {}
            }
        }
        Ok(ChatCompletion {
            contract_version: CHAT_CONTRACT_VERSION,
            id: None,
            selected_model_id: Some(self.settings.model_id.clone()),
            content,
            reasoning: None,
            tool_calls: Vec::new(),
            finish_reason,
            usage,
            media_decisions: Vec::new(),
        })
    }
}

#[derive(Clone, Copy)]
struct GenerationLimits {
    temperature: Option<f64>,
    max: usize,
    context: usize,
    eos: u32,
}

fn generate(
    model: &Mutex<quantized_llama::ModelWeights>,
    tokenizer: &Tokenizer,
    prompt: &str,
    limits: GenerationLimits,
    tx: &mpsc::Sender<Result<ChatEvent, ChatError>>,
) -> Result<(), ChatError> {
    let GenerationLimits {
        temperature,
        max,
        context,
        eos,
    } = limits;
    let encoding = tokenizer
        .encode(prompt, true)
        .map_err(|_| ChatError::InvalidRequest("tokenization failed"))?;
    let mut tokens = encoding.get_ids().to_vec();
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
        if next == eos {
            reason = FinishReason::Stop;
            break;
        }
        tokens.push(next);
        generated.push(next);
        let decoded = tokenizer
            .decode(&generated, true)
            .map_err(|_| ChatError::Protocol("Candle decoding failed"))?;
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
    fn rejects_invalid_limits_before_opening_files() {
        let settings = CandleSettings {
            model_id: "test".into(),
            weights: "missing".into(),
            tokenizer: "missing".into(),
            context_tokens: 0,
            max_output_tokens: 1,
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
        let result = client.complete(request).await.expect("completion");
        assert!(result.usage.expect("usage").output_tokens > 0);
    }
}
