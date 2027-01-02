//! Capacidades de modelo além do chat: embeddings, rerank, geração
//! de imagem e transcrição.
//!
//! O descritor do módulo mora nesta crate, dona da operação; a
//! fachada `vectora-engine` reexporta esta crate como `llm`,
//! preservando os caminhos `vectora_engine::llm::*`. Os tipos de
//! mídia vêm de `engine-media`, a mesma identidade consumida pelo
//! chat.

#![forbid(unsafe_code)]

pub mod llm;

pub use llm::{DESCRIPTOR, LlmError, embeddings, error, image_generation, rerank, transcription};

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
