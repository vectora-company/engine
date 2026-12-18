//! Durable delegation transitions on the existing SQLite ledger.
use super::sqlite::{EventDraft, LedgerError, SqliteLedger};
use crate::delegation::{DelegationError, DelegationLimits, DelegationTree};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};
use thiserror::Error;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum DelegationOperation {
    Delegate {
        parent: String,
        child: String,
        budget: u64,
        tools: BTreeSet<String>,
    },
    Start {
        child: String,
    },
    Finish {
        child: String,
        success: bool,
        result: Value,
    },
    Charge {
        child: String,
        cost: u64,
    },
    FinishWithCost {
        child: String,
        success: bool,
        result: Value,
        cost: u64,
    },
    SettleCancelled {
        child: String,
        cost: u64,
    },
    Cancel {
        child: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DelegationCheckpoint {
    pub sequence: u64,
    pub tree: DelegationTree,
}

#[derive(Debug, Error)]
pub enum DelegationStoreError {
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error(transparent)]
    Tree(#[from] DelegationError),
    #[error("delegation operation conflict")]
    Conflict,
    #[error("invalid delegation checkpoint")]
    Invalid,
}

pub struct SqliteDelegationStore {
    ledger: SqliteLedger,
    scope: String,
}

fn aggregate(root: &str) -> Result<String, DelegationStoreError> {
    if root.trim().is_empty() || root.len() > 256 {
        return Err(DelegationStoreError::Invalid);
    }
    Ok(format!(
        "delegation:{}",
        blake3::hash(root.as_bytes()).to_hex()
    ))
}

impl SqliteDelegationStore {
    pub fn open(path: impl AsRef<Path>, scope: String) -> Result<Self, DelegationStoreError> {
        if scope.trim().is_empty() {
            return Err(DelegationStoreError::Invalid);
        }
        Ok(Self {
            ledger: SqliteLedger::open_persistent(path)?,
            scope,
        })
    }

    pub fn load(&self, root: &str) -> Result<Option<DelegationCheckpoint>, DelegationStoreError> {
        let Some(checkpoint) = self
            .ledger
            .latest_checkpoint(&self.scope, &aggregate(root)?)?
        else {
            return Ok(None);
        };
        let state: DelegationCheckpoint =
            serde_json::from_value(checkpoint.state).map_err(|_| DelegationStoreError::Invalid)?;
        if state.sequence != checkpoint.sequence || state.tree.node(root).is_none() {
            return Err(DelegationStoreError::Invalid);
        }
        Ok(Some(state))
    }

    pub fn create(
        &mut self,
        root: &str,
        tools: BTreeSet<String>,
        limits: DelegationLimits,
    ) -> Result<DelegationCheckpoint, DelegationStoreError> {
        let tree = DelegationTree::new(root.into(), tools, limits)?;
        let state = DelegationCheckpoint { sequence: 1, tree };
        let payload = json!({"create":state.tree});
        self.save(root, "create", 0, payload, &state)?;
        Ok(state)
    }

    /// Returns the stored output on retries. A new start output must be acted
    /// upon only once by the host, using the operation ID as its effect key.
    pub fn apply(
        &mut self,
        root: &str,
        operation_id: &str,
        expected_sequence: u64,
        operation: DelegationOperation,
    ) -> Result<(DelegationCheckpoint, Value, bool), DelegationStoreError> {
        if operation_id.is_empty() || operation_id.len() > 128 || operation_id == "create" {
            return Err(DelegationStoreError::Invalid);
        }
        let aggregate = aggregate(root)?;
        let mut cursor = 0;
        loop {
            let events = self.ledger.read(&self.scope, &aggregate, cursor, 1000)?;
            if events.is_empty() {
                break;
            }
            for event in events {
                cursor = event.sequence;
                if event.idempotency_key == operation_id {
                    if event.payload["operation"] != json!(operation) {
                        return Err(DelegationStoreError::Conflict);
                    }
                    let state = self.load(root)?.ok_or(DelegationStoreError::Invalid)?;
                    return Ok((state, event.payload["output"].clone(), false));
                }
            }
        }
        let mut state = self.load(root)?.ok_or(DelegationStoreError::Invalid)?;
        if state.sequence != expected_sequence {
            return Err(DelegationStoreError::Conflict);
        }
        let output = match &operation {
            DelegationOperation::Delegate {
                parent,
                child,
                budget,
                tools,
            } => {
                state.tree.delegate(parent, child, *budget, tools.clone())?;
                Value::Null
            }
            DelegationOperation::Start { child } => json!(state.tree.start(child)?),
            DelegationOperation::Finish {
                child,
                success,
                result,
            } => {
                state.tree.finish(child, *success, result)?;
                Value::Null
            }
            DelegationOperation::Charge { child, cost } => {
                state.tree.charge(child, *cost)?;
                Value::Null
            }
            DelegationOperation::FinishWithCost {
                child,
                success,
                result,
                cost,
            } => {
                state
                    .tree
                    .finish_with_cost(child, *success, result, *cost)?;
                Value::Null
            }
            DelegationOperation::SettleCancelled { child, cost } => {
                state.tree.settle_cancelled(child, *cost)?;
                Value::Null
            }
            DelegationOperation::Cancel { child } => json!(state.tree.cancel(child)?),
        };
        state.sequence = state
            .sequence
            .checked_add(1)
            .ok_or(DelegationStoreError::Invalid)?;
        self.save(
            root,
            operation_id,
            expected_sequence,
            json!({"operation":operation,"output":output}),
            &state,
        )?;
        Ok((state, output, true))
    }

    fn save(
        &mut self,
        root: &str,
        id: &str,
        expected: u64,
        payload: Value,
        state: &DelegationCheckpoint,
    ) -> Result<(), DelegationStoreError> {
        let aggregate = aggregate(root)?;
        let draft = EventDraft {
            scope: self.scope.clone(),
            event_id: format!("{aggregate}:{id}"),
            aggregate,
            idempotency_key: id.into(),
            event_type: "delegation_transition.v1".into(),
            payload,
            expected_version: expected,
        };
        let value = serde_json::to_value(state).map_err(|_| DelegationStoreError::Invalid)?;
        let saved =
            self.ledger
                .append_checkpointed_projected(draft, format!("delegation:{id}"), value)?;
        if saved.event.sequence != state.sequence {
            return Err(DelegationStoreError::Conflict);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_replays_start_without_reissuing_effect() {
        let path =
            std::env::temp_dir().join(format!("engine-delegation-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut store = SqliteDelegationStore::open(&path, "scope".into()).unwrap();
        let initial = store
            .create(
                "root",
                ["read".into()].into(),
                DelegationLimits {
                    max_children_running: 1,
                    max_depth: 2,
                    total_budget: 10,
                },
            )
            .unwrap();
        let (state, _, _) = store
            .apply(
                "root",
                "reserve",
                initial.sequence,
                DelegationOperation::Delegate {
                    parent: "root".into(),
                    child: "child".into(),
                    budget: 5,
                    tools: ["read".into()].into(),
                },
            )
            .unwrap();
        let (state, started, fresh) = store
            .apply(
                "root",
                "start",
                state.sequence,
                DelegationOperation::Start {
                    child: "child".into(),
                },
            )
            .unwrap();
        assert_eq!(started, json!(true));
        assert!(fresh);
        drop(store);
        let mut reopened = SqliteDelegationStore::open(&path, "scope".into()).unwrap();
        let (loaded, output, fresh) = reopened
            .apply(
                "root",
                "start",
                0,
                DelegationOperation::Start {
                    child: "child".into(),
                },
            )
            .unwrap();
        assert_eq!(loaded, state);
        assert_eq!(output, json!(true));
        assert!(!fresh);
        assert!(matches!(
            reopened.apply(
                "root",
                "start",
                state.sequence,
                DelegationOperation::Cancel {
                    child: "root".into()
                }
            ),
            Err(DelegationStoreError::Conflict)
        ));
        drop(reopened);
        let _ = std::fs::remove_file(path);
    }
}
