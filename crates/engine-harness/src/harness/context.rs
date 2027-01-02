//! Scoped, reproducible context supplied by a trusted host for a run.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use thiserror::Error;

use engine_chat::chat::{Message, MessageRole};

pub const RUN_CONTEXT_CONTRACT_VERSION: u16 = 1;
const MAX_LAYERS: usize = 64;
const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 128 * 1024;

/// Later layers override earlier entries with the same key.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ContextLayer {
    pub name: String,
    #[serde(default)]
    pub instructions: BTreeMap<String, String>,
    #[serde(default)]
    pub skills: BTreeMap<String, String>,
    #[serde(default)]
    pub configuration: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RunContext {
    pub contract_version: u16,
    pub scope_id: String,
    pub revision: String,
    pub layers: Vec<ContextLayer>,
}

/// Persist this snapshot with the run to reproduce the effective context.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ResolvedRunContext {
    pub contract_version: u16,
    pub scope_id: String,
    pub revision: String,
    pub instructions: BTreeMap<String, String>,
    pub skills: BTreeMap<String, String>,
    pub configuration: BTreeMap<String, Value>,
    pub digest: String,
}

#[derive(Debug, Error, PartialEq)]
pub enum RunContextError {
    #[error("unsupported context version")]
    Version,
    #[error("context scope does not match run scope")]
    Scope,
    #[error("invalid context field")]
    Field,
    #[error("context exceeds limits")]
    Limit,
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

pub fn resolve_run_context(
    context: &RunContext,
    scope: &str,
) -> Result<ResolvedRunContext, RunContextError> {
    if context.contract_version != RUN_CONTEXT_CONTRACT_VERSION {
        return Err(RunContextError::Version);
    }
    if !valid_name(scope) || context.scope_id != scope {
        return Err(RunContextError::Scope);
    }
    if !valid_name(&context.revision) {
        return Err(RunContextError::Field);
    }
    if context.layers.len() > MAX_LAYERS
        || serde_json::to_vec(context)
            .map_err(|_| RunContextError::Field)?
            .len()
            > MAX_BYTES
    {
        return Err(RunContextError::Limit);
    }
    let mut result = ResolvedRunContext {
        contract_version: RUN_CONTEXT_CONTRACT_VERSION,
        scope_id: scope.into(),
        revision: context.revision.clone(),
        instructions: BTreeMap::new(),
        skills: BTreeMap::new(),
        configuration: BTreeMap::new(),
        digest: String::new(),
    };
    let mut count = 0usize;
    let mut names = std::collections::HashSet::new();
    for layer in &context.layers {
        if !valid_name(&layer.name) || !names.insert(&layer.name) {
            return Err(RunContextError::Field);
        }
        count += layer.instructions.len() + layer.skills.len() + layer.configuration.len();
        if count > MAX_ENTRIES {
            return Err(RunContextError::Limit);
        }
        if layer
            .instructions
            .keys()
            .chain(layer.skills.keys())
            .chain(layer.configuration.keys())
            .any(|key| !valid_name(key))
            || layer
                .instructions
                .values()
                .chain(layer.skills.values())
                .any(|v| v.trim().is_empty())
        {
            return Err(RunContextError::Field);
        }
        result.instructions.extend(layer.instructions.clone());
        result.skills.extend(layer.skills.clone());
        result.configuration.extend(layer.configuration.clone());
    }
    let bytes = serde_json::to_vec(&result).map_err(|_| RunContextError::Field)?;
    result.digest = blake3::hash(&bytes).to_hex().to_string();
    Ok(result)
}

impl ResolvedRunContext {
    /// Configuration remains host metadata and is never inserted as instructions.
    pub fn messages(&self) -> Vec<Message> {
        self.instructions
            .iter()
            .chain(self.skills.iter())
            .map(|(_, text)| Message::text(MessageRole::System, text.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_layers_are_deterministic_and_reject_other_scopes() {
        let layer = |name: &str, text: &str| ContextLayer {
            name: name.into(),
            instructions: [("policy".into(), text.into())].into(),
            skills: BTreeMap::new(),
            configuration: BTreeMap::new(),
        };
        let input = RunContext {
            contract_version: 1,
            scope_id: "a".into(),
            revision: "1".into(),
            layers: vec![layer("base", "first"), layer("run", "second")],
        };
        let resolved = resolve_run_context(&input, "a").unwrap();
        assert_eq!(resolved.instructions["policy"], "second");
        assert_eq!(resolved, resolve_run_context(&input, "a").unwrap());
        assert_eq!(
            resolve_run_context(&input, "b"),
            Err(RunContextError::Scope)
        );
        let mut invalid = input.clone();
        invalid.layers.push(layer("run", "duplicate"));
        assert_eq!(
            resolve_run_context(&invalid, "a"),
            Err(RunContextError::Field)
        );
        invalid.layers.clear();
        invalid.revision = "x".repeat(200_000);
        assert!(resolve_run_context(&invalid, "a").is_err());
    }
}
