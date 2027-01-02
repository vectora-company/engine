//! Adapters de chat, turnos, janela de contexto e decisões da Engine.
//!
//! Os descritores dos módulos `chat`, `context_window` e `decisions`
//! moram nesta crate, dona das operações; a fachada `vectora-engine`
//! reexporta os três módulos, preservando os caminhos
//! `vectora_engine::{chat,context_window,decisions}::*`. Os contratos
//! de chat e mídia vêm de `engine-media` e são reexportados por
//! `chat`, como antes da extração; embeddings e rerank vêm de
//! `engine-llm`. A feature `candle` acompanha o módulo dono e a
//! fachada a reexpõe com o mesmo nome.

#![forbid(unsafe_code)]

pub mod chat;
pub mod context_window;
pub mod decisions;

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
