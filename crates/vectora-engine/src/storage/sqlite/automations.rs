//! Durable automation jobs. Hosts execute claimed actions through their tool policy.
use super::{EventDraft, LedgerError, SqliteLedger};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RecipeAction {
    pub tool: String,
    pub arguments: Value,
    pub budget: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AutomationRecipe {
    pub revision: String,
    pub actions: Vec<RecipeAction>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Scheduled,
    Running,
    RecoveryRequired,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AutomationJob {
    pub id: String,
    pub recipe: AutomationRecipe,
    pub dependencies: BTreeSet<String>,
    pub due_ms: u64,
    pub max_attempts: u32,
    pub attempts: u32,
    pub budget: u64,
    pub status: JobStatus,
    pub claim: Option<String>,
    pub lease_until_ms: Option<u64>,
    pub result: Option<Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct JobRevision {
    pub version: u64,
    pub job: AutomationJob,
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
fn aggregate(id: &str) -> String {
    format!("automation:{id}")
}

/// Outcome accepted by the durable job state machine.
pub enum AutomationFinish {
    Completed(Value),
    Failed(Value),
    RetrySafe { result: Value, retry_at_ms: u64 },
}

/// A host-issued claim for one scheduled job revision.
pub struct AutomationClaim<'a> {
    pub scope: &'a str,
    pub id: &'a str,
    pub expected: u64,
    pub claim: &'a str,
    pub now_ms: u64,
    pub lease_ms: u64,
}

impl SqliteLedger {
    pub fn automation(&self, scope: &str, id: &str) -> Result<Option<JobRevision>, LedgerError> {
        if !valid(id) {
            return Err(LedgerError::InvalidInput);
        }
        let mut cursor = 0;
        let mut latest = None;
        loop {
            let page = self.read(scope, &aggregate(id), cursor, 1000)?;
            if page.is_empty() {
                break;
            }
            for event in page {
                cursor = event.sequence;
                let job =
                    serde_json::from_value(event.payload).map_err(|_| LedgerError::Storage)?;
                latest = Some(JobRevision {
                    version: cursor,
                    job,
                });
            }
        }
        Ok(latest)
    }

    fn save_automation(
        &mut self,
        scope: &str,
        expected: u64,
        operation: &str,
        job: AutomationJob,
    ) -> Result<JobRevision, LedgerError> {
        if !valid(operation) {
            return Err(LedgerError::InvalidInput);
        }
        let id = aggregate(&job.id);
        let key = blake3::hash(
            &serde_json::to_vec(&(scope, &id, operation)).map_err(|_| LedgerError::InvalidInput)?,
        )
        .to_hex()
        .to_string();
        let event = self.append(EventDraft {
            scope: scope.into(),
            aggregate: id,
            event_id: key.clone(),
            idempotency_key: key,
            event_type: "automation_job.v1".into(),
            payload: serde_json::to_value(&job).map_err(|_| LedgerError::InvalidInput)?,
            expected_version: expected,
        })?;
        Ok(JobRevision {
            version: event.sequence,
            job,
        })
    }

    pub fn schedule_automation(
        &mut self,
        scope: &str,
        job: AutomationJob,
    ) -> Result<JobRevision, LedgerError> {
        let cost = job
            .recipe
            .actions
            .iter()
            .try_fold(0u64, |n, a| n.checked_add(a.budget));
        if !valid(&job.id)
            || !valid(&job.recipe.revision)
            || job.recipe.actions.is_empty()
            || job.recipe.actions.len() > 256
            || job
                .recipe
                .actions
                .iter()
                .any(|a| !valid(&a.tool) || a.budget == 0)
            || cost.is_none_or(|n| n > job.budget)
            || job.max_attempts == 0
            || job.dependencies.contains(&job.id)
            || job.dependencies.iter().any(|d| !valid(d))
            || job.status != JobStatus::Scheduled
            || job.attempts != 0
            || job.claim.is_some()
            || job.lease_until_ms.is_some()
            || job.result.is_some()
        {
            return Err(LedgerError::InvalidInput);
        }
        for dependency in &job.dependencies {
            if self.automation(scope, dependency)?.is_none() {
                return Err(LedgerError::InvalidInput);
            }
        }
        self.save_automation(scope, 0, "create", job)
    }

    /// Claims once. Expired claims become recovery-required and are never rerun implicitly.
    pub fn claim_automation(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        claim: &str,
        now_ms: u64,
        lease_ms: u64,
    ) -> Result<JobRevision, LedgerError> {
        if !valid(claim) || claim.len() > 100 || lease_ms == 0 {
            return Err(LedgerError::InvalidInput);
        }
        let mut state = self
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if state.version != expected {
            return Err(LedgerError::VersionConflict);
        }
        if state.job.status == JobStatus::Running
            && state.job.lease_until_ms.is_some_and(|t| t <= now_ms)
        {
            state.job.status = JobStatus::RecoveryRequired;
            return self.save_automation(scope, expected, &format!("expire-{claim}"), state.job);
        }
        if state.job.status != JobStatus::Scheduled
            || state.job.due_ms > now_ms
            || state.job.attempts >= state.job.max_attempts
        {
            return Err(LedgerError::VersionConflict);
        }
        for dep in &state.job.dependencies {
            if self
                .automation(scope, dep)?
                .is_none_or(|s| s.job.status != JobStatus::Completed)
            {
                return Err(LedgerError::VersionConflict);
            }
        }
        state.job.status = JobStatus::Running;
        state.job.attempts += 1;
        state.job.claim = Some(claim.into());
        state.job.lease_until_ms = Some(now_ms.saturating_add(lease_ms));
        self.save_automation(scope, expected, &format!("claim-{claim}"), state.job)
    }

    /// Retry is explicit and permitted only after the host confirms effects are safe.
    pub fn finish_automation(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        claim: &str,
        outcome: AutomationFinish,
    ) -> Result<JobRevision, LedgerError> {
        if !valid(claim) {
            return Err(LedgerError::InvalidInput);
        }
        let mut state = self
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if state.version != expected
            || state.job.claim.as_deref() != Some(claim)
            || !matches!(
                state.job.status,
                JobStatus::Running | JobStatus::RecoveryRequired
            )
        {
            return Err(LedgerError::VersionConflict);
        }
        let result = match outcome {
            AutomationFinish::Completed(result) => {
                state.job.status = JobStatus::Completed;
                result
            }
            AutomationFinish::RetrySafe {
                result,
                retry_at_ms,
            } if state.job.attempts < state.job.max_attempts => {
                state.job.due_ms = retry_at_ms;
                state.job.status = JobStatus::Scheduled;
                result
            }
            AutomationFinish::RetrySafe { result, .. } | AutomationFinish::Failed(result) => {
                state.job.status = JobStatus::Failed;
                result
            }
        };
        state.job.result = Some(result);
        state.job.claim = None;
        state.job.lease_until_ms = None;
        self.save_automation(scope, expected, &format!("finish-{claim}"), state.job)
    }

    pub fn cancel_automation(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
    ) -> Result<JobRevision, LedgerError> {
        let mut state = self
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if state.version != expected {
            return Err(LedgerError::VersionConflict);
        }
        state.job.status = match state.job.status {
            JobStatus::Scheduled => JobStatus::Cancelled,
            JobStatus::Running => JobStatus::RecoveryRequired,
            _ => return Err(LedgerError::VersionConflict),
        };
        self.save_automation(scope, expected, &format!("cancel-{expected}"), state.job)
    }
}

/// A host must authorize every action against its current policy before effects.
/// The claim and action index form the stable idempotency key.
#[async_trait::async_trait]
pub trait AutomationExecutor: Send + Sync {
    async fn before_action(&self, _job: &str, _index: usize) -> bool {
        true
    }
    async fn execute(
        &self,
        job: &str,
        claim: &str,
        index: usize,
        action: &RecipeAction,
    ) -> ActionOutcome;
    async fn after_action(&self, _job: &str, _index: usize, _result: &Value) {}
}

pub enum ActionOutcome {
    Completed(Value),
    /// The host has verified that retrying the whole recipe is safe.
    RetrySafe {
        result: Value,
        retry_at_ms: u64,
    },
    Failed(Value),
    Uncertain,
}

/// Run a claimed recipe. A crash or uncertain effect leaves the job requiring
/// reconciliation. Completed actions must be deduplicated by the host on retry.
pub async fn execute_automation<E: AutomationExecutor>(
    ledger: &tokio::sync::Mutex<SqliteLedger>,
    claim_request: AutomationClaim<'_>,
    executor: &E,
) -> Result<JobRevision, LedgerError> {
    let AutomationClaim {
        scope,
        id,
        expected,
        claim,
        now_ms,
        lease_ms,
    } = claim_request;
    let mut state = ledger
        .lock()
        .await
        .claim_automation(scope, id, expected, claim, now_ms, lease_ms)?;
    if state.job.status != JobStatus::Running {
        return Ok(state);
    }
    let mut results = Vec::new();
    for (index, action) in state.job.recipe.actions.iter().enumerate() {
        let latest = ledger
            .lock()
            .await
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if latest.version != state.version || latest.job.status != JobStatus::Running {
            return Err(LedgerError::VersionConflict);
        }
        if !executor.before_action(id, index).await {
            return ledger.lock().await.finish_automation(
                scope,
                id,
                state.version,
                claim,
                AutomationFinish::Failed(serde_json::json!({"code":"hook_denied"})),
            );
        }
        match executor.execute(id, claim, index, action).await {
            ActionOutcome::Completed(result) => {
                executor.after_action(id, index, &result).await;
                results.push(result);
            }
            ActionOutcome::RetrySafe {
                result,
                retry_at_ms,
            } => {
                return ledger.lock().await.finish_automation(
                    scope,
                    id,
                    state.version,
                    claim,
                    AutomationFinish::RetrySafe {
                        result,
                        retry_at_ms,
                    },
                );
            }
            ActionOutcome::Failed(result) => {
                return ledger.lock().await.finish_automation(
                    scope,
                    id,
                    state.version,
                    claim,
                    AutomationFinish::Failed(result),
                );
            }
            ActionOutcome::Uncertain => {
                return ledger
                    .lock()
                    .await
                    .cancel_automation(scope, id, state.version);
            }
        }
    }
    state = ledger.lock().await.finish_automation(
        scope,
        id,
        state.version,
        claim,
        AutomationFinish::Completed(Value::Array(results)),
    )?;
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job(id: &str) -> AutomationJob {
        AutomationJob {
            id: id.into(),
            recipe: AutomationRecipe {
                revision: "r1".into(),
                actions: vec![RecipeAction {
                    tool: "read".into(),
                    arguments: serde_json::json!({}),
                    budget: 1,
                }],
            },
            dependencies: BTreeSet::new(),
            due_ms: 10,
            max_attempts: 2,
            attempts: 0,
            budget: 2,
            status: JobStatus::Scheduled,
            claim: None,
            lease_until_ms: None,
            result: None,
        }
    }
    #[test]
    fn dependency_and_expired_claim_require_reconciliation() {
        let path = std::env::temp_dir().join(format!(
            "engine-jobs-{}-{}.sqlite3",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut ledger = SqliteLedger::open_persistent(&path).unwrap();
        let first = ledger.schedule_automation("a", job("first")).unwrap();
        let mut second = job("second");
        second.dependencies.insert("first".into());
        let second = ledger.schedule_automation("a", second).unwrap();
        assert!(
            ledger
                .claim_automation("a", "second", second.version, "c2", 10, 10)
                .is_err()
        );
        let running = ledger
            .claim_automation("a", "first", first.version, "c1", 10, 10)
            .unwrap();
        let expired = ledger
            .claim_automation("a", "first", running.version, "c3", 20, 10)
            .unwrap();
        assert_eq!(expired.job.status, JobStatus::RecoveryRequired);
        assert!(
            ledger
                .claim_automation("a", "first", expired.version, "c4", 30, 10)
                .is_err()
        );
        drop(ledger);
        let _ = std::fs::remove_file(path);
    }
}
