//! Reusable model capabilities beyond chat.
use engine_core::{Capability, ModuleDescriptor};

pub mod embeddings;
pub mod error;
mod http;
pub mod image_generation;
pub mod rerank;
pub mod transcription;

pub use error::LlmError;

/// Descritor do módulo `llm` no registro da Engine.
///
/// `crate_name` é `None` enquanto o módulo vive na fachada
/// `vectora-engine`; muda quando o módulo mudar de crate.
/// Capacidade, operação concreta e teste de contrato:
/// - `llm.embeddings`: `embeddings::EmbeddingClient::embed`; teste `restores_explicit_provider_indices_and_rejects_bad_vectors`.
/// - `llm.rerank`: `rerank::RerankClient::rerank`; teste `preserves_provider_ranking_order_and_accepts_score_alias`.
/// - `llm.image-generation`: `image_generation::ImageGenerationClient::generate`; teste `openrouter_image_api_returns_verified_ephemeral_image_bytes`.
/// - `llm.transcription`: `transcription::TranscriptionClient::transcribe_ephemeral`; teste `sends_verified_asset_as_multipart_and_parses_verbose_response`.
/// - `llm.provider-fallback`: `FallbackEmbeddingClient, FallbackRerankClient`; teste `contract_llm_provider_fallback_rejects_empty_candidates`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "llm",
    crate_name: None,
    capabilities: &[
        Capability::implemented("llm.embeddings", 1),
        Capability::implemented("llm.rerank", 1),
        Capability::implemented("llm.image-generation", 1),
        Capability::implemented("llm.transcription", 1),
        Capability::implemented("llm.provider-fallback", 1),
    ],
};

#[cfg(test)]
mod tests {
    use super::embeddings::{FallbackEmbeddingClient, FallbackEmbeddingSettings};
    use super::rerank::{FallbackRerankClient, FallbackRerankSettings};

    #[test]
    fn contract_llm_provider_fallback_rejects_empty_candidates() {
        assert!(
            FallbackEmbeddingClient::new(FallbackEmbeddingSettings {
                candidates: Vec::new(),
            })
            .is_err()
        );
        assert!(
            FallbackRerankClient::new(FallbackRerankSettings {
                candidates: Vec::new(),
            })
            .is_err()
        );
        assert_eq!(
            super::DESCRIPTOR.state_of("llm.provider-fallback"),
            Some(engine_core::CapabilityState::Implemented)
        );
    }
}
