//! Serviços, sincronização, skills e sua loja da Engine.
//!
//! Os descritores dos módulos `services`, `skills` e `skill_store`
//! moram nesta crate, dona das operações; a fachada `vectora-engine`
//! reexporta os três módulos, preservando os caminhos
//! `vectora_engine::{services,skills,skill_store}::*`. As credenciais
//! OAuth vêm de `engine-oauth`, os transportes MCP de `engine-mcp`,
//! os stores vetoriais de `engine-storage`, os tipos de chat de
//! `engine-chat` e os contratos de contexto de `engine-harness`.

#![forbid(unsafe_code)]

pub mod services;
pub mod skill_store;
pub mod skills;

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
