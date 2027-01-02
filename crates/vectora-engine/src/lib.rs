//! Fachada pública da Vectora Engine: só reexporta os módulos das
//! crates donas e monta o registro completo.
//!
//! Nenhum módulo interno vive nesta crate. Cada caminho histórico
//! `vectora_engine::<modulo>` reexporta o módulo da crate dona com o
//! mesmo nome, tipos, traits, erros e assinaturas. Consumidores
//! internos do workspace (`engine-cli`, `engine-server`) importam
//! direto das crates donas; esta fachada fica para consumidor
//! externo, incluindo os bindings Python e TypeScript.
//!
//! Cada módulo declara um descritor com suas capacidades e o estado de
//! cada uma, na crate dona; [`registry()`] monta o registro completo
//! da Engine a partir desses descritores. O registro declara contrato
//! implementado, não conexão, credencial ou disponibilidade de
//! serviço externo.

#![forbid(unsafe_code)]

/// Version of this crate's public package.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use engine_core::registry;
pub use engine_core::{
    Capability, CapabilityState, ModuleDescriptor, Registry, RegistryError, Summary,
};

pub use engine_chat::{chat, context_window, decisions};
pub use engine_delegation as delegation;
pub use engine_harness::{acp, harness};
pub use engine_llm as llm;
pub use engine_mcp as mcp;
pub use engine_oauth as oauth;
pub use engine_services::{services, skill_store, skills};
pub use engine_storage::{delegation_supervisor, storage};
pub use engine_workspace::{workspace, workspace_sandbox};

/// Registro montado com o descritor do núcleo e o de cada módulo.
///
/// Os descritores são constantes validadas pelo teste de consistência
/// do registro; um descritor inválido aqui é defeito de programação,
/// não condição de runtime, por isso a montagem não retorna erro.
pub fn registry() -> Registry {
    Registry::new(vec![
        engine_core::registry::MODULE,
        acp::DESCRIPTOR,
        chat::DESCRIPTOR,
        context_window::DESCRIPTOR,
        decisions::DESCRIPTOR,
        delegation::DESCRIPTOR,
        delegation_supervisor::DESCRIPTOR,
        harness::DESCRIPTOR,
        llm::DESCRIPTOR,
        mcp::DESCRIPTOR,
        oauth::DESCRIPTOR,
        services::DESCRIPTOR,
        skill_store::DESCRIPTOR,
        skills::DESCRIPTOR,
        storage::DESCRIPTOR,
        workspace::DESCRIPTOR,
        workspace_sandbox::DESCRIPTOR,
    ])
    .expect("descritores estáticos do registro são válidos")
}
