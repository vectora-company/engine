//! Delegation state for a single execution tree. Persist each revision atomically.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const DELEGATION_CONTRACT_VERSION: u16 = 1;

/// Stable identity for a child run across retries and server restarts.
pub fn child_run_id(root: &str, child: &str) -> String {
    let encoded = serde_json::to_vec(&(root, child)).expect("strings are JSON serializable");
    format!("delegated:{}", blake3::hash(&encoded).to_hex())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DelegationLimits {
    pub max_children_running: usize,
    pub max_depth: usize,
    pub total_budget: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DelegatedRun {
    pub id: String,
    pub parent: Option<String>,
    pub depth: usize,
    pub budget: u64,
    pub tools: BTreeSet<String>,
    pub status: DelegationStatus,
    pub result_digest: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DelegationStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DelegationTree {
    contract_version: u16,
    revision: u64,
    limits: DelegationLimits,
    nodes: BTreeMap<String, DelegatedRun>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DelegationError {
    #[error("invalid delegation")]
    Invalid,
    #[error("delegation limit reached")]
    Limit,
    #[error("tool or budget exceeds parent authority")]
    Authority,
    #[error("unknown run")]
    Missing,
    #[error("invalid or conflicting transition")]
    Transition,
}

impl DelegationTree {
    pub fn new(
        root: String,
        tools: BTreeSet<String>,
        limits: DelegationLimits,
    ) -> Result<Self, DelegationError> {
        if root.trim().is_empty() || limits.max_children_running == 0 || limits.total_budget == 0 {
            return Err(DelegationError::Invalid);
        }
        let node = DelegatedRun {
            id: root.clone(),
            parent: None,
            depth: 0,
            budget: limits.total_budget,
            tools,
            status: DelegationStatus::Running,
            result_digest: None,
        };
        Ok(Self {
            contract_version: 1,
            revision: 0,
            limits,
            nodes: [(root, node)].into(),
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn node(&self, id: &str) -> Option<&DelegatedRun> {
        self.nodes.get(id)
    }
    fn changed(&mut self) {
        self.revision += 1;
    }

    /// Reservation is idempotent for the same child identity and specification.
    pub fn delegate(
        &mut self,
        parent: &str,
        id: &str,
        budget: u64,
        tools: BTreeSet<String>,
    ) -> Result<(), DelegationError> {
        if id.trim().is_empty() || id.len() > 96 || id.chars().any(char::is_control) || budget == 0
        {
            return Err(DelegationError::Invalid);
        }
        if let Some(existing) = self.nodes.get(id) {
            return if existing.parent.as_deref() == Some(parent)
                && existing.budget == budget
                && existing.tools == tools
            {
                Ok(())
            } else {
                Err(DelegationError::Transition)
            };
        }
        let p = self.nodes.get(parent).ok_or(DelegationError::Missing)?;
        if p.status != DelegationStatus::Running {
            return Err(DelegationError::Transition);
        }
        if p.depth >= self.limits.max_depth || self.nodes.len() >= 4096 {
            return Err(DelegationError::Limit);
        }
        let reserved = self
            .nodes
            .values()
            .filter(|n| n.parent.as_deref() == Some(parent))
            .try_fold(0u64, |sum, n| sum.checked_add(n.budget))
            .ok_or(DelegationError::Limit)?;
        if !tools.is_subset(&p.tools) || budget > p.budget.saturating_sub(reserved) {
            return Err(DelegationError::Authority);
        }
        let depth = p.depth + 1;
        self.nodes.insert(
            id.into(),
            DelegatedRun {
                id: id.into(),
                parent: Some(parent.into()),
                depth,
                budget,
                tools,
                status: DelegationStatus::Pending,
                result_digest: None,
            },
        );
        self.changed();
        Ok(())
    }

    pub fn start(&mut self, id: &str) -> Result<bool, DelegationError> {
        let node = self.nodes.get(id).ok_or(DelegationError::Missing)?;
        if node.status == DelegationStatus::Running {
            return Ok(false);
        }
        if node.status != DelegationStatus::Pending {
            return Err(DelegationError::Transition);
        }
        let running = self
            .nodes
            .values()
            .filter(|n| n.parent.is_some() && n.status == DelegationStatus::Running)
            .count();
        if running >= self.limits.max_children_running {
            return Err(DelegationError::Limit);
        }
        self.nodes.get_mut(id).unwrap().status = DelegationStatus::Running;
        self.changed();
        Ok(true)
    }

    pub fn finish(
        &mut self,
        id: &str,
        success: bool,
        result: &Value,
    ) -> Result<(), DelegationError> {
        let digest =
            blake3::hash(&serde_json::to_vec(result).map_err(|_| DelegationError::Invalid)?)
                .to_hex()
                .to_string();
        let status = if success {
            DelegationStatus::Completed
        } else {
            DelegationStatus::Failed
        };
        let n = self.nodes.get(id).ok_or(DelegationError::Missing)?;
        if n.status == status && n.result_digest.as_ref() == Some(&digest) {
            return Ok(());
        }
        if n.status != DelegationStatus::Running
            || self.nodes.values().any(|c| {
                c.parent.as_deref() == Some(id)
                    && matches!(
                        c.status,
                        DelegationStatus::Pending | DelegationStatus::Running
                    )
            })
        {
            return Err(DelegationError::Transition);
        }
        let n = self.nodes.get_mut(id).unwrap();
        n.status = status;
        n.result_digest = Some(digest);
        self.changed();
        Ok(())
    }

    pub fn cancel(&mut self, id: &str) -> Result<Vec<String>, DelegationError> {
        if !self.nodes.contains_key(id) {
            return Err(DelegationError::Missing);
        }
        let mut stack = vec![id.to_owned()];
        let mut cancelled = Vec::new();
        while let Some(current) = stack.pop() {
            stack.extend(
                self.nodes
                    .values()
                    .filter(|n| n.parent.as_deref() == Some(&current))
                    .map(|n| n.id.clone()),
            );
            let n = self.nodes.get_mut(&current).unwrap();
            if matches!(
                n.status,
                DelegationStatus::Pending | DelegationStatus::Running
            ) {
                n.status = DelegationStatus::Cancelled;
                cancelled.push(current);
            }
        }
        if !cancelled.is_empty() {
            self.changed();
        }
        Ok(cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enforces_authority_and_cascades_cancel() {
        let tools: BTreeSet<_> = ["read".to_owned()].into();
        let mut tree = DelegationTree::new(
            "root".into(),
            tools.clone(),
            DelegationLimits {
                max_children_running: 1,
                max_depth: 2,
                total_budget: 10,
            },
        )
        .unwrap();
        tree.delegate("root", "child", 5, tools.clone()).unwrap();
        assert!(tree.start("child").unwrap());
        assert!(!tree.start("child").unwrap());
        tree.delegate("child", "grandchild", 2, tools.clone())
            .unwrap();
        assert_eq!(tree.start("grandchild"), Err(DelegationError::Limit));
        assert_eq!(
            tree.delegate("root", "bad", 6, tools),
            Err(DelegationError::Authority)
        );
        assert_eq!(tree.cancel("root").unwrap().len(), 3);
        assert!(tree.cancel("root").unwrap().is_empty());
    }
}
