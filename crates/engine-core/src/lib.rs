//! Núcleo da Engine.
//!
//! Crate principal da Engine: os módulos declaram descritores e
//! capacidades aqui, sem importar uns aos outros, e o registro
//! valida o conjunto. É a base para quebrar os módulos em crates
//! próprias, cada uma com suas capacidades declaradas.

#![forbid(unsafe_code)]

pub mod registry;

pub use registry::{
    Capability, CapabilityState, ModuleDescriptor, Registry, RegistryError, Summary,
};

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
