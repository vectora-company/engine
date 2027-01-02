//! Consistência do registro montado pela fachada.
//!
//! O inventário abaixo é a superfície que a fachada preserva: cada
//! módulo declara o próprio descritor, e este teste confere o conjunto
//! montado, sem duplicata, sem capacidade órfã e sem módulo vazio.

use std::collections::BTreeSet;

use vectora_engine::{CapabilityState, registry};

const INVENTORY: [&str; 16] = [
    "acp",
    "chat",
    "context_window",
    "decisions",
    "delegation",
    "delegation_supervisor",
    "harness",
    "llm",
    "mcp",
    "oauth",
    "services",
    "skill_store",
    "skills",
    "storage",
    "workspace",
    "workspace_sandbox",
];

#[test]
fn registry_mounts_every_inventory_module_plus_core() {
    let registry = registry();
    let names: Vec<&str> = registry
        .modules()
        .iter()
        .map(|module| module.name)
        .collect();
    assert_eq!(names.len(), INVENTORY.len() + 1);
    assert_eq!(names[0], "core");
    for module in INVENTORY {
        assert!(
            registry.module(module).is_some(),
            "módulo ausente: {module}"
        );
    }
    let unique: BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(unique.len(), names.len(), "módulo duplicado no registro");
}

#[test]
fn registry_capabilities_are_consistent() {
    let registry = registry();
    let mut capability_ids = BTreeSet::new();
    for module in registry.modules() {
        assert!(
            !module.capabilities.is_empty(),
            "módulo sem capacidades: {}",
            module.name
        );
        // Cada módulo declara a crate dona em `crate_name`.
        if module.name == "core" {
            assert_eq!(module.crate_name, Some("engine-core"));
        } else if matches!(module.name, "chat" | "context_window" | "decisions") {
            assert_eq!(module.crate_name, Some("engine-chat"));
        } else if matches!(module.name, "acp" | "harness") {
            assert_eq!(module.crate_name, Some("engine-harness"));
        } else if module.name == "delegation" {
            assert_eq!(module.crate_name, Some("engine-delegation"));
        } else if module.name == "llm" {
            assert_eq!(module.crate_name, Some("engine-llm"));
        } else if module.name == "mcp" {
            assert_eq!(module.crate_name, Some("engine-mcp"));
        } else if module.name == "oauth" {
            assert_eq!(module.crate_name, Some("engine-oauth"));
        } else if matches!(module.name, "services" | "skill_store" | "skills") {
            assert_eq!(module.crate_name, Some("engine-services"));
        } else if matches!(module.name, "storage" | "delegation_supervisor") {
            assert_eq!(module.crate_name, Some("engine-storage"));
        } else if matches!(module.name, "workspace" | "workspace_sandbox") {
            assert_eq!(module.crate_name, Some("engine-workspace"));
        } else {
            assert_eq!(module.crate_name, None, "módulo {}", module.name);
        }
        for capability in module.capabilities {
            assert!(
                capability.id.starts_with(module.name)
                    && capability.id[module.name.len()..].starts_with('.')
                    && capability.id.len() > module.name.len() + 1,
                "capacidade fora do prefixo do módulo: {} em {}",
                capability.id,
                module.name
            );
            assert!(
                capability_ids.insert(capability.id),
                "capacidade duplicada: {}",
                capability.id
            );
            assert!(
                capability.contract_version >= 1,
                "versão de contrato inválida: {}",
                capability.id
            );
            match capability.state {
                CapabilityState::Partial => assert!(
                    capability
                        .limitation
                        .is_some_and(|limitation| !limitation.trim().is_empty()),
                    "capacidade parcial sem limitação: {}",
                    capability.id
                ),
                CapabilityState::Implemented => assert!(
                    capability.limitation.is_none(),
                    "capacidade implementada com limitação: {}",
                    capability.id
                ),
                CapabilityState::Absent => {
                    panic!("capacidade ausente sem frente declarada: {}", capability.id)
                }
            }
        }
    }
    let summary = registry.summary();
    assert_eq!(summary.total(), capability_ids.len());
    assert_eq!(summary.absent, 0);
    assert!(summary.implemented > 0);
    assert!(summary.partial > 0);
    assert!(registry.absent().is_empty());
}

#[test]
fn facade_mounts_the_descriptor_declared_by_each_module() {
    let registry = registry();
    let declared = [
        vectora_engine::acp::DESCRIPTOR,
        vectora_engine::chat::DESCRIPTOR,
        vectora_engine::context_window::DESCRIPTOR,
        vectora_engine::decisions::DESCRIPTOR,
        vectora_engine::delegation::DESCRIPTOR,
        vectora_engine::delegation_supervisor::DESCRIPTOR,
        vectora_engine::harness::DESCRIPTOR,
        vectora_engine::llm::DESCRIPTOR,
        vectora_engine::mcp::DESCRIPTOR,
        vectora_engine::oauth::DESCRIPTOR,
        vectora_engine::services::DESCRIPTOR,
        vectora_engine::skill_store::DESCRIPTOR,
        vectora_engine::skills::DESCRIPTOR,
        vectora_engine::storage::DESCRIPTOR,
        vectora_engine::workspace::DESCRIPTOR,
        vectora_engine::workspace_sandbox::DESCRIPTOR,
    ];
    for descriptor in declared {
        assert_eq!(registry.module(descriptor.name), Some(&descriptor));
    }
}
