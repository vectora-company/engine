//! Ledger, stores e supervisão durável de delegação da Engine.
//!
//! Os descritores dos módulos `storage` e `delegation_supervisor`
//! moram nesta crate, dona das operações; a fachada `vectora-engine`
//! reexporta os dois módulos, preservando os caminhos
//! `vectora_engine::{storage,delegation_supervisor}::*`. Os tipos de
//! chat vêm de `engine-chat`, os contratos de ferramenta de
//! `engine-harness`, a árvore de delegação de `engine-delegation` e
//! o workspace/sandbox de `engine-workspace`.

#![forbid(unsafe_code)]

pub mod delegation_supervisor;
pub mod storage;

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
