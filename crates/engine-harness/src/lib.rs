//! Lifecycle, policy, dispatch, loop modelo/tool e ACP da Engine.
//!
//! Os descritores dos módulos `harness` e `acp` moram nesta crate,
//! dona das operações; a fachada `vectora-engine` reexporta os dois
//! módulos, preservando os caminhos
//! `vectora_engine::{harness,acp}::*`. Os tipos de chat vêm de
//! `engine-chat`.

#![forbid(unsafe_code)]

pub mod acp;
pub mod harness;

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
