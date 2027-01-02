//! Delegação da Engine: árvore de execução e limites de delegação.
//!
//! O descritor do módulo mora nesta crate, dona da operação; a
//! fachada `vectora-engine` reexporta esta crate como `delegation`,
//! preservando os caminhos `vectora_engine::delegation::*`.

#![forbid(unsafe_code)]

pub mod delegation;

pub use delegation::{
    DELEGATION_CONTRACT_VERSION, DESCRIPTOR, DelegatedRun, DelegationError, DelegationLimits,
    DelegationStatus, DelegationTree, child_run_id,
};

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
