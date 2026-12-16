//! Durable execution supervision for delegated runs.
use crate::{
    delegation::{DelegatedRun, DelegationStatus},
    storage::sqlite_delegation::{
        DelegationOperation, DelegationStoreError, SqliteDelegationStore,
    },
};
use async_trait::async_trait;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};
use thiserror::Error;
use tokio::sync::{Mutex, watch};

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
        let (success, result) = match outcome {
            ChildOutcome::Completed(value) => (true, value),
            ChildOutcome::Failed(value) => (false, value),
            ChildOutcome::Uncertain => return Err(SupervisorError::ReconciliationRequired),
        };
        store.apply(
            root,
            &format!("supervisor:finish:{child}"),
            state.sequence,
            DelegationOperation::Finish {
                child: child.into(),
                success,
                result: result.clone(),
            },
        )?;
        Ok(result)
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
