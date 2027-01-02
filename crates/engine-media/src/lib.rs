//! Contratos compartilhados de chat e mídia da Engine.
//!
//! Tipos de request e mensagem, referências de mídia, classificação
//! pelos bytes, capability por modalidade e preparação de conteúdo
//! moram aqui, sem depender das crates de módulo nem do registro:
//! adapters de chat e operações de LLM consomem a mesma identidade
//! de tipo. Os métodos inerentes de [`MediaKind`] e
//! [`MediaExecutionContext`] ficam nesta crate, dona dos tipos.

#![forbid(unsafe_code)]

pub mod media;
pub mod types;

pub use media::{
    CapabilityResolver, CapabilityState, Classified, ContentSite, DEFAULT_MAX_MEDIA_BYTES,
    InlineMedia, MediaDecision, MediaError, MediaExecutionContext, MediaKind, MediaMode, MediaPart,
    MediaRef, MediaSizeLimits, MediaStore, Modality, ModalityCapabilities, PartialCapabilities,
    PreparedContent, PreparedRequest, ProviderMediaLimits, classify, prepare_content,
    prepare_content_with_limit, prepare_content_with_limits, sha256_hex,
};
pub use types::{
    CHAT_CONTRACT_VERSION, ChatCompletion, ChatEvent, ChatEventKind, ChatRequest, ContentPart,
    EPHEMERAL_CHAT_REQUEST_CONTRACT_VERSION, EphemeralChatRequest, FinishReason, GenerationOptions,
    ImageUrl, Message, MessageContent, MessageRole, PersistableChatRequest, ToolArguments,
    ToolCall, ToolCallDelta, ToolDefinition, Usage,
};

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
