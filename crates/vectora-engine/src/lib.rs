//! Core crate for reusable Vectora agent capabilities.
//!
//! Public runtime contracts are introduced only after their consumers and
//! conformance requirements are documented.

#![forbid(unsafe_code)]

/// Version of this crate's public package.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use engine_core::registry;

pub mod acp;
pub mod chat;
pub mod context_window;
pub mod decisions;
pub mod delegation;
pub mod delegation_supervisor;
pub mod harness;
pub mod llm;
pub mod mcp;
pub mod oauth;
pub mod services;
pub mod skill_store;
pub mod skills;
pub mod storage;
pub mod workspace;
pub mod workspace_sandbox;
