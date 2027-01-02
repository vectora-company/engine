//! Delegation state for a single execution tree. Persist each revision atomically.
use engine_core::{Capability, ModuleDescriptor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

fn is_zero(value: &u64) -> bool {
    *value == 0
}

pub const DELEGATION_CONTRACT_VERSION: u16 = 1;

/// Descritor do módulo `delegation` no registro da Engine.
///
/// `crate_name` é `None` enquanto o módulo vive na fachada
/// `vectora-engine`; muda quando o módulo mudar de crate.
/// Capacidade, operação concreta e teste de contrato:
/// - `delegation.tree-limits`: `DelegationTree, DelegationLimits, child_run_id`; teste `enforces_authority_and_cascades_cancel`.
/// - `delegation.cost-settlement`: `DelegationTree (liquidação de custo)`; teste `settles_actual_cost_without_reusing_uncertain_reservations`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "delegation",
    crate_name: None,
    capabilities: &[
        Capability::implemented("delegation.tree-limits", 1),
        Capability::implemented("delegation.cost-settlement", 1),
    ],
};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Total settled cost including descendants. None retains the reservation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_cost: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub own_cost: u64,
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
            result: None,
            settled_cost: None,
            own_cost: 0,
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
            .try_fold(0u64, |sum, n| {
                sum.checked_add(n.settled_cost.unwrap_or(n.budget))
            })
            .ok_or(DelegationError::Limit)?;
        if !tools.is_subset(&p.tools)
            || budget > p.budget.saturating_sub(reserved).saturating_sub(p.own_cost)
        {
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
                result: None,
                settled_cost: None,
                own_cost: 0,
            },
        );
        self.changed();
        Ok(())
    }

    /// Budget available for this run's own work after child reservations.
    pub fn remaining(&self, id: &str) -> Result<u64, DelegationError> {
        let node = self.nodes.get(id).ok_or(DelegationError::Missing)?;
        let reserved = self
            .nodes
            .values()
            .filter(|c| c.parent.as_deref() == Some(id))
            .try_fold(node.own_cost, |sum, c| {
                sum.checked_add(c.settled_cost.unwrap_or(c.budget))
            })
            .ok_or(DelegationError::Limit)?;
        node.budget
            .checked_sub(reserved)
            .ok_or(DelegationError::Authority)
    }

    /// Record host-measured work before admitting further effects.
    pub fn charge(&mut self, id: &str, cost: u64) -> Result<(), DelegationError> {
        if self.nodes.get(id).ok_or(DelegationError::Missing)?.status != DelegationStatus::Running {
            return Err(DelegationError::Transition);
        }
        if cost > self.remaining(id)? {
            return Err(DelegationError::Authority);
        }
        self.nodes.get_mut(id).unwrap().own_cost += cost;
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
        let budget = self.nodes.get(id).ok_or(DelegationError::Missing)?.budget;
        self.finish_with_cost(id, success, result, budget)
    }

    /// Settle the entire subtree's actual cost. Unused reservation becomes
    /// available to siblings; the host supplies its authenticated cost measure.
    pub fn finish_with_cost(
        &mut self,
        id: &str,
        success: bool,
        result: &Value,
        cost: u64,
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
        if n.status == status
            && n.result_digest.as_ref() == Some(&digest)
            && n.settled_cost == Some(cost)
        {
            return Ok(());
        }
        let children_cost = self
            .nodes
            .values()
            .filter(|c| c.parent.as_deref() == Some(id))
            .try_fold(n.own_cost, |sum, c| {
                sum.checked_add(c.settled_cost.unwrap_or(c.budget))
            })
            .ok_or(DelegationError::Limit)?;
        if cost > n.budget || cost < children_cost {
            return Err(DelegationError::Authority);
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
        n.result = Some(result.clone());
        n.settled_cost = Some(cost);
        self.changed();
        Ok(())
    }

    /// Release a cancelled running reservation only after the host reconciles
    /// its effects and cost. Pending children never started and settle at zero.
    pub fn settle_cancelled(&mut self, id: &str, cost: u64) -> Result<(), DelegationError> {
        let node = self.nodes.get(id).ok_or(DelegationError::Missing)?;
        if node.status != DelegationStatus::Cancelled || cost > node.budget {
            return Err(DelegationError::Transition);
        }
        let children_cost = self
            .nodes
            .values()
            .filter(|c| c.parent.as_deref() == Some(id))
            .try_fold(node.own_cost, |sum, c| {
                sum.checked_add(c.settled_cost.unwrap_or(c.budget))
            })
            .ok_or(DelegationError::Limit)?;
        if cost < children_cost || node.settled_cost.is_some_and(|prior| prior != cost) {
            return Err(DelegationError::Authority);
        }
        if node.settled_cost == Some(cost) {
            return Ok(());
        }
        self.nodes.get_mut(id).unwrap().settled_cost = Some(cost);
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
                if n.status == DelegationStatus::Pending {
                    n.settled_cost = Some(0);
                }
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
    fn settles_actual_cost_without_reusing_uncertain_reservations() {
        let tools: BTreeSet<_> = ["read".to_owned()].into();
        let mut tree = DelegationTree::new(
            "root".into(),
            tools.clone(),
            DelegationLimits {
                max_children_running: 2,
                max_depth: 3,
                total_budget: 100,
            },
        )
        .unwrap();
        tree.delegate("root", "a", 70, tools.clone()).unwrap();
        tree.start("a").unwrap();
        tree.charge("a", 10).unwrap();
        tree.delegate("a", "nested", 20, tools.clone()).unwrap();
        tree.cancel("nested").unwrap();
        tree.finish_with_cost("a", true, &serde_json::json!({"ok":true}), 10)
            .unwrap();
        assert_eq!(tree.remaining("root").unwrap(), 90);
        tree.delegate("root", "b", 90, tools.clone()).unwrap();
        tree.start("b").unwrap();
        tree.cancel("b").unwrap();
        assert_eq!(tree.remaining("root").unwrap(), 0);
        assert_eq!(
            tree.settle_cancelled("b", 91),
            Err(DelegationError::Transition)
        );
        tree.settle_cancelled("b", 25).unwrap();
        assert_eq!(tree.remaining("root").unwrap(), 65);
        assert_eq!(
            tree.settle_cancelled("b", 24),
            Err(DelegationError::Authority)
        );
        assert_eq!(
            tree.delegate("root", "bad", 66, tools),
            Err(DelegationError::Authority)
        );
    }

    #[test]
    fn own_cost_and_descendant_reservations_bound_settlement() {
        let mut tree = DelegationTree::new(
            "root".into(),
            BTreeSet::new(),
            DelegationLimits {
                max_children_running: 2,
                max_depth: 2,
                total_budget: 10,
            },
        )
        .unwrap();
        tree.delegate("root", "a", 8, BTreeSet::new()).unwrap();
        tree.start("a").unwrap();
        tree.charge("a", 3).unwrap();
        tree.delegate("a", "b", 5, BTreeSet::new()).unwrap();
        assert_eq!(tree.charge("a", 1), Err(DelegationError::Authority));
        assert_eq!(
            tree.finish_with_cost("a", true, &Value::Null, 7),
            Err(DelegationError::Authority)
        );
        tree.cancel("b").unwrap();
        tree.finish_with_cost("a", true, &Value::Null, 3).unwrap();
        assert_eq!(tree.remaining("root").unwrap(), 7);
    }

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
