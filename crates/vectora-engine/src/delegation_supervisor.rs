//! Durable execution supervision for delegated runs.
use crate::{
    delegation::{DelegatedRun, DelegationStatus},
    storage::sqlite_delegation::{
        DelegationOperation, DelegationStoreError, SqliteDelegationStore,
    },
};
use async_trait::async_trait;
use engine_core::{Capability, ModuleDescriptor};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};
use thiserror::Error;
use tokio::sync::{Mutex, watch};

/// Descritor do módulo `delegation_supervisor` no registro da Engine.
///
/// `crate_name` é `None` enquanto o módulo vive na fachada
/// `vectora-engine`; muda quando o módulo mudar de crate.
/// Capacidade, operação concreta e teste de contrato:
/// - `delegation_supervisor.durable-supervision`: `DelegationSupervisor`; teste `durable_start_prevents_duplicate_execution`.
/// - `delegation_supervisor.reconciliation`: `DelegationSupervisor (reconciliação explícita)`; teste `uncertain_execution_requires_explicit_reconciliation`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "delegation_supervisor",
    crate_name: None,
    capabilities: &[
        Capability::implemented("delegation_supervisor.durable-supervision", 1),
        Capability::implemented("delegation_supervisor.reconciliation", 1),
    ],
};

/// The host executes only the capabilities and budget present in the reservation.
/// It must propagate cancellation to its actual child run and report uncertain effects.
#[async_trait]
pub trait ChildRunExecutor: Send + Sync {
    async fn execute(
        &self,
        child: DelegatedRun,
        cancellation: watch::Receiver<bool>,
    ) -> ChildOutcome;
}

pub enum ChildOutcome {
    Completed(Value),
    Failed(Value),
    CompletedWithCost(Value, u64),
    FailedWithCost(Value, u64),
    Uncertain,
}

#[derive(Debug, Error)]
pub enum SupervisorError {
    #[error(transparent)]
    Store(#[from] DelegationStoreError),
    #[error("child reservation is unavailable or already started")]
    Unavailable,
    #[error("child execution requires reconciliation")]
    ReconciliationRequired,
}

/// A start is persisted before invoking the executor. A crash after that point
/// requires reconciliation; the supervisor never automatically repeats the effect.
pub struct DelegationSupervisor<E> {
    store: Arc<Mutex<SqliteDelegationStore>>,
    executor: E,
    active: Mutex<HashMap<(String, String), watch::Sender<bool>>>,
}

impl<E: ChildRunExecutor> DelegationSupervisor<E> {
    pub fn new(store: Arc<Mutex<SqliteDelegationStore>>, executor: E) -> Self {
        Self {
            store,
            executor,
            active: Mutex::new(HashMap::new()),
        }
    }

    pub async fn reserve(
        &self,
        root: &str,
        parent: &str,
        child: &str,
        budget: u64,
        tools: BTreeSet<String>,
    ) -> Result<(), SupervisorError> {
        if child.len() > 96 || child.is_empty() {
            return Err(SupervisorError::Unavailable);
        }
        let mut store = self.store.lock().await;
        let state = store.load(root)?.ok_or(SupervisorError::Unavailable)?;
        store.apply(
            root,
            &format!("supervisor:reserve:{child}"),
            state.sequence,
            DelegationOperation::Delegate {
                parent: parent.into(),
                child: child.into(),
                budget,
                tools,
            },
        )?;
        Ok(())
    }

    pub async fn run(&self, root: &str, child: &str) -> Result<Value, SupervisorError> {
        let key = (root.to_owned(), child.to_owned());
        let (sender, receiver) = watch::channel(false);
        let reservation = {
            let mut active = self.active.lock().await;
            let mut store = self.store.lock().await;
            let state = store.load(root)?.ok_or(SupervisorError::Unavailable)?;
            let node = state.tree.node(child).ok_or(SupervisorError::Unavailable)?;
            if node.status != DelegationStatus::Pending {
                return Err(SupervisorError::ReconciliationRequired);
            }
            let (state, _, fresh) = store.apply(
                root,
                &format!("supervisor:start:{child}"),
                state.sequence,
                DelegationOperation::Start {
                    child: child.into(),
                },
            )?;
            if !fresh {
                return Err(SupervisorError::ReconciliationRequired);
            }
            let node = state
                .tree
                .node(child)
                .ok_or(SupervisorError::Unavailable)?
                .clone();
            active.insert(key.clone(), sender);
            node
        };
        let outcome = self.executor.execute(reservation, receiver).await;
        self.active.lock().await.remove(&key);
        let mut store = self.store.lock().await;
        let state = store.load(root)?.ok_or(SupervisorError::Unavailable)?;
        if state
            .tree
            .node(child)
            .is_some_and(|n| n.status == DelegationStatus::Cancelled)
        {
            return Err(SupervisorError::Unavailable);
        }
        let (success, result, cost) = match outcome {
            ChildOutcome::Completed(value) => (true, value, None),
            ChildOutcome::Failed(value) => (false, value, None),
            ChildOutcome::CompletedWithCost(value, cost) => (true, value, Some(cost)),
            ChildOutcome::FailedWithCost(value, cost) => (false, value, Some(cost)),
            ChildOutcome::Uncertain => return Err(SupervisorError::ReconciliationRequired),
        };
        let operation = match cost {
            Some(cost) => DelegationOperation::FinishWithCost {
                child: child.into(),
                success,
                result: result.clone(),
                cost,
            },
            None => DelegationOperation::Finish {
                child: child.into(),
                success,
                result: result.clone(),
            },
        };
        store.apply(
            root,
            &format!("supervisor:finish:{child}"),
            state.sequence,
            operation,
        )?;
        Ok(result)
    }

    /// Record an externally verified outcome after a crash or uncertain effect.
    /// An active executor must finish or be stopped before reconciliation.
    pub async fn reconcile(
        &self,
        root: &str,
        child: &str,
        success: bool,
        result: Value,
        cost: u64,
    ) -> Result<(), SupervisorError> {
        let active = self.active.lock().await;
        if active.contains_key(&(root.into(), child.into())) {
            return Err(SupervisorError::ReconciliationRequired);
        }
        let mut store = self.store.lock().await;
        let state = store.load(root)?.ok_or(SupervisorError::Unavailable)?;
        store.apply(
            root,
            &format!("supervisor:finish:{child}"),
            state.sequence,
            DelegationOperation::FinishWithCost {
                child: child.into(),
                success,
                result,
                cost,
            },
        )?;
        Ok(())
    }

    /// Release a cancelled reservation after verifying that its effects stopped.
    pub async fn settle_cancelled(
        &self,
        root: &str,
        child: &str,
        cost: u64,
    ) -> Result<(), SupervisorError> {
        let active = self.active.lock().await;
        if active.contains_key(&(root.into(), child.into())) {
            return Err(SupervisorError::ReconciliationRequired);
        }
        let mut store = self.store.lock().await;
        let state = store.load(root)?.ok_or(SupervisorError::Unavailable)?;
        store.apply(
            root,
            &format!("supervisor:settle:{child}"),
            state.sequence,
            DelegationOperation::SettleCancelled {
                child: child.into(),
                cost,
            },
        )?;
        Ok(())
    }

    pub async fn cancel(&self, root: &str, child: &str) -> Result<(), SupervisorError> {
        let active = self.active.lock().await;
        let mut store = self.store.lock().await;
        let state = store.load(root)?.ok_or(SupervisorError::Unavailable)?;
        let (_, cancelled, _) = store.apply(
            root,
            &format!("supervisor:cancel:{child}"),
            state.sequence,
            DelegationOperation::Cancel {
                child: child.into(),
            },
        )?;
        if let Some(ids) = cancelled.as_array() {
            for id in ids.iter().filter_map(Value::as_str) {
                if let Some(sender) = active.get(&(root.into(), id.into())) {
                    let _ = sender.send(true);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delegation::DelegationLimits;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Executor(AtomicUsize);
    #[async_trait]
    impl ChildRunExecutor for Executor {
        async fn execute(&self, child: DelegatedRun, _: watch::Receiver<bool>) -> ChildOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            ChildOutcome::Completed(serde_json::json!({"child":child.id}))
        }
    }

    struct UncertainExecutor;
    #[async_trait]
    impl ChildRunExecutor for UncertainExecutor {
        async fn execute(&self, _: DelegatedRun, _: watch::Receiver<bool>) -> ChildOutcome {
            ChildOutcome::Uncertain
        }
    }

    #[tokio::test]
    async fn uncertain_execution_requires_explicit_reconciliation() {
        let path = std::env::temp_dir().join(format!(
            "engine-supervisor-uncertain-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut store = SqliteDelegationStore::open(&path, "scope".into()).unwrap();
        store
            .create(
                "root",
                BTreeSet::new(),
                DelegationLimits {
                    max_children_running: 1,
                    max_depth: 1,
                    total_budget: 100,
                },
            )
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let supervisor = DelegationSupervisor::new(store.clone(), UncertainExecutor);
        supervisor
            .reserve("root", "root", "child", 60, BTreeSet::new())
            .await
            .unwrap();
        assert!(matches!(
            supervisor.run("root", "child").await,
            Err(SupervisorError::ReconciliationRequired)
        ));
        assert_eq!(
            store
                .lock()
                .await
                .load("root")
                .unwrap()
                .unwrap()
                .tree
                .remaining("root")
                .unwrap(),
            40
        );
        supervisor
            .reconcile("root", "child", true, serde_json::json!({"ok":true}), 12)
            .await
            .unwrap();
        supervisor
            .reconcile("root", "child", true, serde_json::json!({"ok":true}), 12)
            .await
            .unwrap();
        assert_eq!(
            store
                .lock()
                .await
                .load("root")
                .unwrap()
                .unwrap()
                .tree
                .remaining("root")
                .unwrap(),
            88
        );
        assert!(
            supervisor
                .reconcile("root", "child", false, Value::Null, 12)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn durable_start_prevents_duplicate_execution() {
        let path =
            std::env::temp_dir().join(format!("engine-supervisor-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut store = SqliteDelegationStore::open(&path, "scope".into()).unwrap();
        store
            .create(
                "root",
                ["read".into()].into(),
                DelegationLimits {
                    max_children_running: 2,
                    max_depth: 2,
                    total_budget: 100,
                },
            )
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let supervisor = DelegationSupervisor::new(store.clone(), Executor(AtomicUsize::new(0)));
        supervisor
            .reserve("root", "root", "child", 20, ["read".into()].into())
            .await
            .unwrap();
        assert_eq!(
            supervisor.run("root", "child").await.unwrap(),
            serde_json::json!({"child":"child"})
        );
        assert!(matches!(
            supervisor.run("root", "child").await,
            Err(SupervisorError::ReconciliationRequired)
        ));
        assert_eq!(supervisor.executor.0.load(Ordering::SeqCst), 1);
        drop(supervisor);
        drop(store);
        let _ = std::fs::remove_file(path);
    }
}
