//! Workspace e sandbox de workspace da Engine.
//!
//! Os descritores dos módulos `workspace` e `workspace_sandbox` moram
//! nesta crate, dona das operações; a fachada `vectora-engine`
//! reexporta os dois módulos, preservando os caminhos
//! `vectora_engine::{workspace,workspace_sandbox}::*`. Os tipos de
//! chat vêm de `engine-chat` e os contratos de ferramenta de
//! `engine-harness`.

#![forbid(unsafe_code)]

pub mod workspace;
pub mod workspace_sandbox;

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
