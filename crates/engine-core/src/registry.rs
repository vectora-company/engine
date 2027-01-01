//! Registro de módulos e capacidades da Engine.
//!
//! Cada módulo declara suas capacidades e o estado de cada uma.
//! Capacidade declarada sem implementação correspondente é defeito
//! do registro, não promessa: o estado precisa dizer a verdade,
//! inclusive quando é parcial ou ausente. Estado no registro é
//! declaração de contrato, não disponibilidade em runtime.

use serde::Serialize;

/// Estado de uma capacidade na Engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CapabilityState {
    /// Funcionalidade reimplementada na Engine.
    Implemented,
    /// Reimplementada em parte, com limitação declarada no módulo.
    Partial,
    /// Ainda não implementada na Engine.
    Absent,
}

/// Uma capacidade declarada por um módulo da Engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Capability {
    /// Identificador estável no formato `<modulo>.<capacidade>`.
    pub id: &'static str,
    pub state: CapabilityState,
    /// Versão do contrato da capacidade.
    pub contract_version: u32,
    /// Limitação documentada para uma capacidade parcial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limitation: Option<&'static str>,
}

impl Capability {
    pub const fn implemented(id: &'static str, contract_version: u32) -> Self {
        Self {
            id,
            state: CapabilityState::Implemented,
            contract_version,
            limitation: None,
        }
    }

    pub const fn partial(
        id: &'static str,
        contract_version: u32,
        limitation: &'static str,
    ) -> Self {
        Self {
            id,
            state: CapabilityState::Partial,
            contract_version,
            limitation: Some(limitation),
        }
    }

    pub const fn absent(id: &'static str, contract_version: u32) -> Self {
        Self {
            id,
            state: CapabilityState::Absent,
            contract_version,
            limitation: None,
        }
    }
}

/// Descritor de um módulo da Engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleDescriptor {
    pub name: &'static str,
    /// Crate do módulo, quando ele já vive em crate própria.
    pub crate_name: Option<&'static str>,
    pub capabilities: &'static [Capability],
}

impl ModuleDescriptor {
    pub fn capability(&self, capability_id: &str) -> Option<&Capability> {
        self.capabilities
            .iter()
            .find(|capability| capability.id == capability_id)
    }

    pub fn state_of(&self, capability_id: &str) -> Option<CapabilityState> {
        self.capability(capability_id)
            .map(|capability| capability.state)
    }
}

/// Contagem de capacidades por estado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub implemented: usize,
    pub partial: usize,
    pub absent: usize,
}

impl Summary {
    pub fn total(&self) -> usize {
        self.implemented + self.partial + self.absent
    }
}

/// Registro de módulos montado a partir dos descritores presentes.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    modules: Vec<ModuleDescriptor>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RegistryError {
    MissingLimitation {
        capability: &'static str,
    },
    DuplicateModule(&'static str),
    DuplicateCapability {
        module: &'static str,
        capability: &'static str,
    },
    EmptyModule(&'static str),
    CapabilityOutsideModule {
        module: &'static str,
        capability: &'static str,
    },
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingLimitation { capability } => {
                write!(f, "capacidade parcial sem limitação: {capability}")
            }
            Self::DuplicateModule(name) => write!(f, "módulo duplicado no registro: {name}"),
            Self::DuplicateCapability { module, capability } => {
                write!(f, "capacidade duplicada em {module}: {capability}")
            }
            Self::EmptyModule(name) => write!(f, "módulo sem capacidades no registro: {name}"),
            Self::CapabilityOutsideModule { module, capability } => {
                write!(
                    f,
                    "capacidade {capability} fora do prefixo do módulo {module}"
                )
            }
        }
    }
}

impl std::error::Error for RegistryError {}

impl Registry {
    pub fn new(modules: Vec<ModuleDescriptor>) -> Result<Self, RegistryError> {
        for (index, module) in modules.iter().enumerate() {
            if modules[..index]
                .iter()
                .any(|other| other.name == module.name)
            {
                return Err(RegistryError::DuplicateModule(module.name));
            }
            if module.capabilities.is_empty() {
                return Err(RegistryError::EmptyModule(module.name));
            }
            for (cap_index, capability) in module.capabilities.iter().enumerate() {
                if capability.state == CapabilityState::Partial
                    && capability
                        .limitation
                        .is_none_or(|value| value.trim().is_empty())
                {
                    return Err(RegistryError::MissingLimitation {
                        capability: capability.id,
                    });
                }
                let prefix = capability.id.split('.').next().unwrap_or_default();
                if prefix != module.name || !capability.id.contains('.') {
                    return Err(RegistryError::CapabilityOutsideModule {
                        module: module.name,
                        capability: capability.id,
                    });
                }
                if module.capabilities[..cap_index]
                    .iter()
                    .any(|other| other.id == capability.id)
                {
                    return Err(RegistryError::DuplicateCapability {
                        module: module.name,
                        capability: capability.id,
                    });
                }
            }
        }
        Ok(Self { modules })
    }

    pub fn modules(&self) -> &[ModuleDescriptor] {
        &self.modules
    }

    pub fn module(&self, name: &str) -> Option<&ModuleDescriptor> {
        self.modules.iter().find(|module| module.name == name)
    }

    /// Resumo por estado de todas as capacidades registradas.
    pub fn summary(&self) -> Summary {
        let mut summary = Summary::default();
        for capability in self.modules.iter().flat_map(|module| module.capabilities) {
            match capability.state {
                CapabilityState::Implemented => summary.implemented += 1,
                CapabilityState::Partial => summary.partial += 1,
                CapabilityState::Absent => summary.absent += 1,
            }
        }
        summary
    }

    /// Capacidades ainda ausentes na Engine, por módulo.
    pub fn absent(&self) -> Vec<(&'static str, &'static str)> {
        self.modules
            .iter()
            .flat_map(|module| {
                module
                    .capabilities
                    .iter()
                    .filter(|capability| capability.state == CapabilityState::Absent)
                    .map(move |capability| (module.name, capability.id))
            })
            .collect()
    }
}

/// Descritor do próprio núcleo.
pub const MODULE: ModuleDescriptor = ModuleDescriptor {
    name: "core",
    crate_name: Some("engine-core"),
    capabilities: &[Capability::implemented("core.module-registry", 1)],
};

#[cfg(test)]
mod tests {
    use super::*;

    const CHAT: ModuleDescriptor = ModuleDescriptor {
        name: "chat",
        crate_name: None,
        capabilities: &[
            Capability::implemented("chat.stream", 1),
            Capability::partial("chat.hitl", 1, "Aprovação depende do host"),
            Capability::absent("chat.subagents", 1),
        ],
    };

    #[test]
    fn registry_rejects_duplicates() {
        assert_eq!(
            Registry::new(vec![MODULE, MODULE]).unwrap_err(),
            RegistryError::DuplicateModule("core")
        );
        const DUP: ModuleDescriptor = ModuleDescriptor {
            name: "chat",
            crate_name: None,
            capabilities: &[
                Capability::implemented("chat.stream", 1),
                Capability::partial("chat.stream", 1, "Exemplo"),
            ],
        };
        assert_eq!(
            Registry::new(vec![DUP]).unwrap_err(),
            RegistryError::DuplicateCapability {
                module: "chat",
                capability: "chat.stream"
            }
        );
    }

    #[test]
    fn registry_rejects_empty_and_outside_prefix() {
        const EMPTY: ModuleDescriptor = ModuleDescriptor {
            name: "vazio",
            crate_name: None,
            capabilities: &[],
        };
        assert_eq!(
            Registry::new(vec![EMPTY]).unwrap_err(),
            RegistryError::EmptyModule("vazio")
        );
        const OUTSIDE: ModuleDescriptor = ModuleDescriptor {
            name: "chat",
            crate_name: None,
            capabilities: &[Capability::implemented("memory.vectors", 1)],
        };
        assert_eq!(
            Registry::new(vec![OUTSIDE]).unwrap_err(),
            RegistryError::CapabilityOutsideModule {
                module: "chat",
                capability: "memory.vectors"
            }
        );
    }

    #[test]
    fn summary_counts_capabilities_by_state() {
        let registry = Registry::new(vec![MODULE, CHAT]).unwrap();
        assert_eq!(
            registry.summary(),
            Summary {
                implemented: 2,
                partial: 1,
                absent: 1
            }
        );
        assert_eq!(registry.summary().total(), 4);
        assert_eq!(registry.absent(), vec![("chat", "chat.subagents")]);
        assert_eq!(CHAT.state_of("chat.hitl"), Some(CapabilityState::Partial));
        assert_eq!(CHAT.state_of("chat.inexistente"), None);
    }

    #[test]
    fn partial_capabilities_require_a_nonempty_limitation() {
        const INVALID: ModuleDescriptor = ModuleDescriptor {
            name: "chat",
            crate_name: None,
            capabilities: &[Capability::partial("chat.stream", 1, "  ")],
        };
        assert!(matches!(
            Registry::new(vec![INVALID]),
            Err(RegistryError::MissingLimitation { .. })
        ));
    }
}
