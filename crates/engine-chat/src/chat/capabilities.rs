//! Explicit model-operation evidence and host routing policy.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ModelOperation {
    Text,
    StructuredChat,
    ToolCalls,
    Streaming,
    Media,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Unknown,
    Unsupported,
    Declared,
    Verified,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProfile {
    pub operations: BTreeMap<ModelOperation, Support>,
    /// A host-supplied upper bound for one request, in millionths of a currency unit.
    pub max_request_cost_micros: Option<u64>,
    pub device: String,
    pub evidence: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingPolicy {
    pub required: BTreeSet<ModelOperation>,
    pub require_verified: bool,
    pub max_request_cost_micros: Option<u64>,
    /// Exact provider:model identities authorized by the host.
    pub allowed_models: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityMatrix {
    pub models: BTreeMap<String, ModelProfile>,
}

impl CapabilityMatrix {
    pub fn permits(&self, model: &str, policy: &RoutingPolicy) -> bool {
        if !policy.allowed_models.contains(model) {
            return false;
        }
        let Some(profile) = self.models.get(model) else {
            return false;
        };
        if policy.max_request_cost_micros.is_some_and(|limit| {
            profile
                .max_request_cost_micros
                .is_none_or(|cost| cost > limit)
        }) {
            return false;
        }
        policy
            .required
            .iter()
            .all(|operation| match profile.operations.get(operation) {
                Some(Support::Verified) => profile
                    .evidence
                    .as_deref()
                    .is_some_and(|e| !e.trim().is_empty()),
                Some(Support::Declared) => !policy.require_verified,
                _ => false,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routing_requires_identity_capability_and_cost_evidence() {
        let profile = ModelProfile {
            operations: [
                (ModelOperation::Text, Support::Verified),
                (ModelOperation::ToolCalls, Support::Declared),
            ]
            .into(),
            max_request_cost_micros: Some(12),
            device: "cpu".into(),
            evidence: Some("test".into()),
        };
        let matrix = CapabilityMatrix {
            models: [("local:model".into(), profile)].into(),
        };
        let mut policy = RoutingPolicy {
            required: [ModelOperation::Text].into(),
            require_verified: true,
            max_request_cost_micros: Some(12),
            allowed_models: ["local:model".into()].into(),
        };
        assert!(matrix.permits("local:model", &policy));
        assert!(!matrix.permits("other:model", &policy));
        policy.required.insert(ModelOperation::ToolCalls);
        assert!(!matrix.permits("local:model", &policy));
        policy.require_verified = false;
        assert!(matrix.permits("local:model", &policy));
        policy.max_request_cost_micros = Some(11);
        assert!(!matrix.permits("local:model", &policy));
    }
    #[test]
    fn verified_capabilities_require_evidence_and_cost_ceiling_requires_a_bound() {
        let mut profile = ModelProfile {
            operations: [(ModelOperation::ToolCalls, Support::Verified)].into(),
            max_request_cost_micros: None,
            device: "cpu".into(),
            evidence: None,
        };
        let policy = RoutingPolicy {
            required: [ModelOperation::ToolCalls].into(),
            require_verified: true,
            max_request_cost_micros: Some(100),
            allowed_models: ["local:model".into()].into(),
        };
        let permits = |profile: ModelProfile| {
            CapabilityMatrix {
                models: [("local:model".into(), profile)].into(),
            }
            .permits("local:model", &policy)
        };
        assert!(!permits(profile.clone()));
        profile.evidence = Some("  ".into());
        profile.max_request_cost_micros = Some(50);
        assert!(!permits(profile.clone()));
        profile.evidence = Some("integration-test:tools-v1".into());
        assert!(permits(profile.clone()));
        profile.max_request_cost_micros = None;
        assert!(!permits(profile));
    }
}
