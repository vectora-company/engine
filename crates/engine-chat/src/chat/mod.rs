//! Versioned provider-neutral chat contracts and first provider transport.
use engine_core::{Capability, ModuleDescriptor};

/// Contratos de chat e mídia vivem em `engine-media`; os submódulos
/// seguem acessíveis dentro da crate pelos caminhos anteriores, sem
/// exposição nova na fachada.
pub(crate) use engine_media::{media, types};

#[cfg(feature = "candle")]
mod candle;
mod capabilities;
mod decision_model;
pub(crate) use decision_model::answer_matches as decision_answer_matches;
mod error;
mod fallback;
mod laya;
mod llama_server;
mod native_providers;
mod openai_compatible;
mod realtime;
mod speech;
/// Decoder SSE compartilhado com o cliente MCP, ainda na fachada;
/// visibilidade mínima entre crates, sem exposição deliberada.
#[doc(hidden)]
pub mod sse;
mod turn;

#[cfg(feature = "candle")]
pub use candle::{CandleCapabilities, CandleChatTemplate, CandleClient, CandleSettings};
pub use capabilities::{CapabilityMatrix, ModelOperation, ModelProfile, RoutingPolicy, Support};
pub use decision_model::{
    DecisionQuestion, DecisionQuestionKind, DecisionRequest, DecisionResponse, DecisionUsage,
    EphemeralDecisionRequest,
};
pub use engine_media::media::{
    CapabilityResolver, CapabilityState, Classified, ContentSite, DEFAULT_MAX_MEDIA_BYTES,
    InlineMedia, MediaDecision, MediaError, MediaExecutionContext, MediaKind, MediaMode, MediaPart,
    MediaRef, MediaSizeLimits, MediaStore, Modality, ModalityCapabilities, PartialCapabilities,
    PreparedContent, PreparedRequest, ProviderMediaLimits, classify, prepare_content,
    prepare_content_with_limit, prepare_content_with_limits, sha256_hex,
};
pub use engine_media::types::{
    CHAT_CONTRACT_VERSION, ChatCompletion, ChatEvent, ChatEventKind, ChatRequest, ContentPart,
    EPHEMERAL_CHAT_REQUEST_CONTRACT_VERSION, EphemeralChatRequest, FinishReason, GenerationOptions,
    ImageUrl, Message, MessageContent, MessageRole, PersistableChatRequest, ToolArguments,
    ToolCall, ToolCallDelta, ToolDefinition, Usage,
};
pub use error::ChatError;
pub use fallback::{
    FallbackCandidateSettings, FallbackChatClient, FallbackChatSettings, FallbackClientSettings,
};
pub use laya::{LayaClient, LayaHealth, LayaSettings};
pub use llama_server::{
    EphemeralLlamaServerEmbeddingRequest, EphemeralLlamaServerRerankRequest,
    LlamaServerArchitecture, LlamaServerClient, LlamaServerEmbeddingInput, LlamaServerHealth,
    LlamaServerModel, LlamaServerModelCapabilities, LlamaServerModelList, LlamaServerProperties,
    LlamaServerRerankInput, LlamaServerSettings, SpeechStream,
};
pub use native_providers::{NativeChatClient, NativeChatSettings, NativeProvider};
pub use openai_compatible::{
    ChatStream, OpenAiCompatibleClient, OpenAiCompatibleConfig, OpenAiCompatibleProfile,
    OpenAiCompatibleSettings,
};
pub use realtime::{RealtimeEvent, RealtimeIntent, RealtimeSession, RealtimeSessionRequest};
pub use speech::{
    EphemeralNativeSpeechRequest, NativeSpeechRequest, SpeechFormat, SpeechRequest, SpeechResponse,
    SpeechStreamInfo,
};
pub use turn::{TurnAccumulator, TurnAccumulatorSettings, TurnError, assemble_turn};

/// Descritor do módulo `chat` no registro da Engine.
///
/// O módulo mora nesta crate, `engine-chat`; a fachada
/// `vectora-engine` só reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `chat.completion`: `OpenAiCompatibleClient::complete, NativeChatClient::complete, LlamaServerClient::complete`; teste `responses_parse_text_reasoning_tools_usage_and_stream_terminal_events`.
/// - `chat.streaming`: `OpenAiCompatibleClient::stream, NativeChatClient::stream`; teste `stream_finish_allows_trailing_usage_before_completion`.
/// - `chat.turn-assembly`: `assemble_turn, TurnAccumulator`; teste `assembles_interleaved_text_and_fragmented_calls_in_index_order`.
/// - `chat.media-preparation`: `MediaExecutionContext::prepare_request, classify`; teste `classifica_pelos_bytes_e_nao_pelo_mime_declarado`.
/// - `chat.provider-fallback`: `FallbackChatClient`; teste `fallback_does_not_hide_permanent_errors_from_later_candidates`.
/// - `chat.model-routing`: `CapabilityMatrix, RoutingPolicy`; teste `routing_requires_identity_capability_and_cost_evidence`.
/// - `chat.typed-decision`: `LlamaServerClient::decide, LayaClient`; teste `validates_typed_answer_shape_and_probability_distribution`.
/// - `chat.speech-synthesis`: `LlamaServerClient::synthesize, synthesize_stream`; teste `contract_chat_speech_synthesis_llama_server_portion`.
/// - `chat.realtime-transcription`: `LlamaServerClient::connect_realtime`; teste `contract_chat_realtime_transcription_llama_server_portion`.
/// - `chat.local-inference`: `CandleClient`; teste `contract_chat_local_inference_candle_portion`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "chat",
    crate_name: Some("engine-chat"),
    capabilities: &[
        Capability::implemented("chat.completion", 1),
        Capability::implemented("chat.streaming", 1),
        Capability::implemented("chat.turn-assembly", 1),
        Capability::implemented("chat.media-preparation", 1),
        Capability::implemented("chat.provider-fallback", 1),
        Capability::implemented("chat.model-routing", 1),
        Capability::implemented("chat.typed-decision", 1),
        Capability::partial(
            "chat.speech-synthesis",
            1,
            "Só no adapter llama-server, nas rotas OpenAI e nativa; os demais adapters de chat não sintetizam fala",
        ),
        Capability::partial(
            "chat.realtime-transcription",
            1,
            "Só a sessão PCM do llama-server por WebSocket; sem adapter realtime nos demais providers",
        ),
        Capability::partial(
            "chat.local-inference",
            1,
            "Só com a feature candle, em CPU, com pesos GGUF Llama e tokenizer correspondente",
        ),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    fn partial_limitation(id: &str) -> &'static str {
        let capability = DESCRIPTOR.capability(id).unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        capability.limitation.unwrap()
    }

    #[test]
    fn contract_chat_speech_synthesis_llama_server_portion() {
        assert!(partial_limitation("chat.speech-synthesis").contains("llama-server"));
        let request = SpeechRequest {
            model: "speech-model".into(),
            input: "olá".into(),
            voice: None,
            format: SpeechFormat::default(),
            instructions: None,
            speed: 1.0,
        };
        assert!(request.validate().is_ok());
        let mut fast = request;
        fast.speed = 2.0;
        assert!(fast.validate().is_err());
    }

    #[test]
    fn contract_chat_realtime_transcription_llama_server_portion() {
        assert!(partial_limitation("chat.realtime-transcription").contains("llama-server"));
        let request = RealtimeSessionRequest {
            model: "realtime-model".into(),
            intent: RealtimeIntent::default(),
            input_sample_rate_hz: Some(16_000),
        };
        assert!(request.validate().is_ok());
        let mut invalid = request;
        invalid.input_sample_rate_hz = Some(1_000);
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn contract_chat_local_inference_candle_portion() {
        assert!(partial_limitation("chat.local-inference").contains("candle"));
        #[cfg(feature = "candle")]
        let _ = std::any::type_name::<CandleClient>();
    }
}
