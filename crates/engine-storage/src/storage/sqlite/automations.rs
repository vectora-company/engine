//! Durable automation jobs. Hosts execute claimed actions through their tool policy.
use super::{EventDraft, LedgerError, SqliteLedger};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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

/// Durable evidence for each action. A started action requires reconciliation
/// after a crash because its external effect may already have occurred.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionCheckpoint {
    Started { claim: String },
    Completed { result: Value },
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
    #[serde(default)]
    pub checkpoints: BTreeMap<usize, ActionCheckpoint>,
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
    /// Find due jobs and expired claims within one consumer scope. Expired
    /// claims are included so the dispatcher can mark them for recovery.
    pub fn due_automations(
        &self,
        scope: &str,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<JobRevision>, LedgerError> {
        if scope.trim().is_empty() || !(1..=1000).contains(&limit) {
            return Err(LedgerError::InvalidInput);
        }
        let mut query = self.connection.prepare(
            "SELECT DISTINCT aggregate_id FROM ve_ledger_events WHERE scope=?1 AND event_type='automation_job.v1' AND aggregate_id LIKE 'automation:%'",
        )?;
        let ids = query.query_map([scope], |row| row.get::<_, String>(0))?;
        let mut due = Vec::new();
        for id in ids {
            let aggregate = id?;
            let Some(id) = aggregate.strip_prefix("automation:") else {
                continue;
            };
            let Some(state) = self.automation(scope, id)? else {
                continue;
            };
            let eligible = match state.job.status {
                JobStatus::Scheduled => {
                    let mut ready =
                        state.job.due_ms <= now_ms && state.job.attempts < state.job.max_attempts;
                    for dep in &state.job.dependencies {
                        ready &= self
                            .automation(scope, dep)?
                            .is_some_and(|s| s.job.status == JobStatus::Completed);
                    }
                    ready
                }
                JobStatus::Running => state.job.lease_until_ms.is_some_and(|t| t <= now_ms),
                _ => false,
            };
            if eligible {
                due.push(state);
            }
        }
        due.sort_by(|a, b| (a.job.due_ms, &a.job.id).cmp(&(b.job.due_ms, &b.job.id)));
        due.truncate(limit);
        Ok(due)
    }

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
            || !job.checkpoints.is_empty()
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

    fn checkpoint_action(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        claim: &str,
        index: usize,
        checkpoint: ActionCheckpoint,
    ) -> Result<JobRevision, LedgerError> {
        let mut state = self
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if state.version != expected
            || state.job.status != JobStatus::Running
            || state.job.claim.as_deref() != Some(claim)
            || index >= state.job.recipe.actions.len()
        {
            return Err(LedgerError::VersionConflict);
        }
        let valid_transition = match (state.job.checkpoints.get(&index), &checkpoint) {
            (None, ActionCheckpoint::Started { .. }) => (0..index).all(|i| {
                matches!(
                    state.job.checkpoints.get(&i),
                    Some(ActionCheckpoint::Completed { .. })
                )
            }),
            (
                Some(ActionCheckpoint::Started { claim: owner }),
                ActionCheckpoint::Completed { .. },
            ) => owner == claim,
            _ => false,
        };
        if !valid_transition {
            return Err(LedgerError::VersionConflict);
        }
        let phase = match &checkpoint {
            ActionCheckpoint::Started { .. } => "start",
            ActionCheckpoint::Completed { .. } => "done",
        };
        state.job.checkpoints.insert(index, checkpoint);
        self.save_automation(
            scope,
            expected,
            &format!("action-{claim}-{index}-{phase}"),
            state.job,
        )
    }

    /// Resolve a single uncertain action after the host has verified its
    /// external outcome. None explicitly authorizes a safe retry.
    pub fn reconcile_automation_action(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        index: usize,
        completed: Option<Value>,
        retry_at_ms: u64,
    ) -> Result<JobRevision, LedgerError> {
        let mut state = self
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if state.version != expected
            || state.job.status != JobStatus::RecoveryRequired
            || !matches!(
                state.job.checkpoints.get(&index),
                Some(ActionCheckpoint::Started { .. })
            )
            || state.job.attempts >= state.job.max_attempts
        {
            return Err(LedgerError::VersionConflict);
        }
        match completed {
            Some(result) => {
                state
                    .job
                    .checkpoints
                    .insert(index, ActionCheckpoint::Completed { result });
            }
            None => {
                state.job.checkpoints.remove(&index);
            }
        }
        state.job.status = JobStatus::Scheduled;
        state.job.claim = None;
        state.job.lease_until_ms = None;
        state.job.due_ms = retry_at_ms;
        self.save_automation(
            scope,
            expected,
            &format!("reconcile-{expected}-{index}"),
            state.job,
        )
    }

    /// Resume after the host has confirmed a stopped job has no in-flight
    /// external action. A started action must be reconciled first.
    pub fn resume_automation(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        due_ms: u64,
    ) -> Result<JobRevision, LedgerError> {
        let mut state = self
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if state.version != expected
            || state.job.status != JobStatus::RecoveryRequired
            || state
                .job
                .checkpoints
                .values()
                .any(|c| matches!(c, ActionCheckpoint::Started { .. }))
            || state.job.attempts >= state.job.max_attempts
        {
            return Err(LedgerError::VersionConflict);
        }
        state.job.status = JobStatus::Scheduled;
        state.job.claim = None;
        state.job.lease_until_ms = None;
        state.job.due_ms = due_ms;
        self.save_automation(scope, expected, &format!("resume-{expected}"), state.job)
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
    async fn before_action(&self, job: &str, index: usize) -> bool;
    /// Authorize the exact action and its reserved budget under current host policy.
    async fn authorize_action(&self, context: &AutomationHookContext<'_>) -> bool {
        self.before_action(context.job, context.index).await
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

/// Immutable context for extension hooks. Hooks may restrict execution and observe
/// results, but cannot grant tool permissions or perform external effects.
pub struct AutomationHookContext<'a> {
    pub scope: &'a str,
    pub job: &'a str,
    pub recipe_revision: &'a str,
    pub index: usize,
    pub action: &'a RecipeAction,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HookDecision {
    Allow,
    Deny,
    Failed,
}

/// Hooks must be side-effect free. An interrupted hook can be invoked again
/// before its decision is persisted. Execution policy remains with the host.
#[async_trait::async_trait]
pub trait AutomationHook: Send + Sync {
    fn id(&self) -> &str;
    fn priority(&self) -> i32 {
        0
    }
    async fn before(&self, _context: &AutomationHookContext<'_>) -> HookDecision {
        HookDecision::Allow
    }
    async fn after(&self, _context: &AutomationHookContext<'_>, _result: &Value) -> HookDecision {
        HookDecision::Allow
    }
}

/// Stable order by priority and identifier. Duplicate identifiers are rejected.
pub struct AutomationHooks {
    hooks: Vec<std::sync::Arc<dyn AutomationHook>>,
    timeout: std::time::Duration,
}

impl Default for AutomationHooks {
    fn default() -> Self {
        Self {
            hooks: Vec::new(),
            timeout: std::time::Duration::from_secs(5),
        }
    }
}

impl AutomationHooks {
    pub fn new(mut hooks: Vec<std::sync::Arc<dyn AutomationHook>>) -> Result<Self, LedgerError> {
        if hooks.len() > 32 || hooks.iter().any(|hook| !valid(hook.id())) {
            return Err(LedgerError::InvalidInput);
        }
        let ids: BTreeSet<_> = hooks.iter().map(|hook| hook.id()).collect();
        if ids.len() != hooks.len() {
            return Err(LedgerError::InvalidInput);
        }
        hooks.sort_by(|a, b| (a.priority(), a.id()).cmp(&(b.priority(), b.id())));
        Ok(Self {
            hooks,
            ..Self::default()
        })
    }

    /// Bound each asynchronous hook. Timeouts are persisted as failures.
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Result<Self, LedgerError> {
        if timeout.is_zero() || timeout > std::time::Duration::from_secs(30) {
            return Err(LedgerError::InvalidInput);
        }
        self.timeout = timeout;
        Ok(self)
    }

    async fn bind(
        &self,
        ledger: &tokio::sync::Mutex<SqliteLedger>,
        scope: &str,
        job: &AutomationJob,
    ) -> Result<bool, LedgerError> {
        let entries: Vec<_> = self
            .hooks
            .iter()
            .map(|hook| (hook.priority(), hook.id()))
            .collect();
        let revision_id = blake3::hash(
            &serde_json::to_vec(&(&job.id, &job.recipe.revision))
                .map_err(|_| LedgerError::InvalidInput)?,
        )
        .to_hex();
        let aggregate = format!("automation-hooks:{revision_id}");
        let payload = serde_json::to_value((
            &job.recipe.revision,
            self.timeout.as_nanos().to_string(),
            entries,
        ))
        .map_err(|_| LedgerError::InvalidInput)?;
        let mut ledger = ledger.lock().await;
        let previous = ledger.read(scope, &aggregate, 0, 1)?;
        if let Some(event) = previous.first() {
            return Ok(event.payload == payload);
        }
        let id = blake3::hash(
            &serde_json::to_vec(&(scope, &aggregate)).map_err(|_| LedgerError::InvalidInput)?,
        )
        .to_hex()
        .to_string();
        ledger.append(EventDraft {
            scope: scope.into(),
            aggregate,
            event_id: id.clone(),
            idempotency_key: id,
            event_type: "automation_hook_set.v1".into(),
            payload,
            expected_version: 0,
        })?;
        Ok(true)
    }

    async fn run(
        &self,
        ledger: &tokio::sync::Mutex<SqliteLedger>,
        context: &AutomationHookContext<'_>,
        claim: &str,
        result: Option<&Value>,
        deadline: tokio::time::Instant,
    ) -> Result<bool, LedgerError> {
        let phase = if result.is_some() { "after" } else { "before" };
        // Before hooks are evaluated per claim. After hooks are tied to the
        // completed action and survive a later claim.
        let generation = if result.is_some() { "completed" } else { claim };
        for hook in &self.hooks {
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
            let digest = blake3::hash(
                &serde_json::to_vec(&(
                    context.scope,
                    context.job,
                    context.recipe_revision,
                    context.index,
                    phase,
                    generation,
                    hook.id(),
                ))
                .map_err(|_| LedgerError::InvalidInput)?,
            )
            .to_hex()
            .to_string();
            let aggregate = format!("automation-hook:{digest}");
            let previous = ledger.lock().await.read(context.scope, &aggregate, 0, 1)?;
            let decision = if let Some(event) = previous.first() {
                serde_json::from_value::<HookDecision>(event.payload["decision"].clone())
                    .map_err(|_| LedgerError::Storage)?
            } else {
                let started = tokio::time::Instant::now();
                let hook_deadline = deadline.min(started + self.timeout);
                let decision = tokio::time::timeout_at(hook_deadline, async {
                    match result {
                        Some(result) => hook.after(context, result).await,
                        None => hook.before(context).await,
                    }
                })
                .await
                .unwrap_or(HookDecision::Failed);
                if tokio::time::Instant::now() >= deadline {
                    return Ok(false);
                }
                let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                let timestamp_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .min(u64::MAX as u128) as u64;
                ledger.lock().await.append(EventDraft {
                    scope: context.scope.into(), aggregate: aggregate.clone(),
                    event_id: aggregate.clone(), idempotency_key: aggregate,
                    event_type: "automation_hook.v1".into(),
                    payload: serde_json::json!({"job":context.job,"revision":context.recipe_revision,
                        "index":context.index,"phase":phase,"hook":hook.id(),"decision":decision,
                        "elapsed_ms":elapsed_ms,"timestamp_ms":timestamp_ms}),
                    expected_version: 0,
                })?;
                decision
            };
            if decision != HookDecision::Allow {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// One dispatch result. Conflicts are expected when another worker claims a job.
#[derive(Debug)]
pub struct DispatchResult {
    pub id: String,
    pub result: Result<JobRevision, LedgerError>,
}

/// Dispatch one bounded batch. The host controls polling and supplies the clock,
/// executor policy and lease duration. Jobs are claimed before any effects run.
pub async fn dispatch_due_automations<E: AutomationExecutor>(
    ledger: &tokio::sync::Mutex<SqliteLedger>,
    scope: &str,
    now_ms: u64,
    lease_ms: u64,
    limit: usize,
    concurrency: usize,
    executor: &E,
) -> Result<Vec<DispatchResult>, LedgerError> {
    dispatch_due_automations_with_hooks(
        ledger,
        scope,
        AutomationDispatchOptions {
            now_ms,
            lease_ms,
            limit,
            concurrency,
        },
        executor,
        &AutomationHooks::default(),
    )
    .await
}

/// Limits and clock for one dispatch batch.
#[derive(Clone, Copy, Debug)]
pub struct AutomationDispatchOptions {
    pub now_ms: u64,
    pub lease_ms: u64,
    pub limit: usize,
    pub concurrency: usize,
}

pub async fn dispatch_due_automations_with_hooks<E: AutomationExecutor>(
    ledger: &tokio::sync::Mutex<SqliteLedger>,
    scope: &str,
    options: AutomationDispatchOptions,
    executor: &E,
    hooks: &AutomationHooks,
) -> Result<Vec<DispatchResult>, LedgerError> {
    let AutomationDispatchOptions {
        now_ms,
        lease_ms,
        limit,
        concurrency,
    } = options;
    use futures_util::{StreamExt, stream};
    if lease_ms == 0 || !(1..=32).contains(&concurrency) {
        return Err(LedgerError::InvalidInput);
    }
    let jobs = ledger.lock().await.due_automations(scope, now_ms, limit)?;
    let mut claims = Vec::with_capacity(jobs.len());
    for job in jobs {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| LedgerError::Storage)?;
        claims.push((job, blake3::hash(&bytes).to_hex().to_string()));
    }
    let results = stream::iter(claims.into_iter().map(|(job, claim)| async move {
        let id = job.job.id;
        let result = execute_automation_with_hooks(
            ledger,
            AutomationClaim {
                scope,
                id: &id,
                expected: job.version,
                claim: &claim,
                now_ms,
                lease_ms,
            },
            executor,
            hooks,
        )
        .await;
        DispatchResult { id, result }
    }))
    .buffer_unordered(concurrency)
    .collect()
    .await;
    Ok(results)
}

/// Run a claimed recipe. A crash or uncertain effect leaves the job requiring
/// reconciliation. Completed actions must be deduplicated by the host on retry.
pub async fn execute_automation<E: AutomationExecutor>(
    ledger: &tokio::sync::Mutex<SqliteLedger>,
    claim_request: AutomationClaim<'_>,
    executor: &E,
) -> Result<JobRevision, LedgerError> {
    execute_automation_with_hooks(ledger, claim_request, executor, &AutomationHooks::default())
        .await
}

pub async fn execute_automation_with_hooks<E: AutomationExecutor>(
    ledger: &tokio::sync::Mutex<SqliteLedger>,
    claim_request: AutomationClaim<'_>,
    executor: &E,
    hooks: &AutomationHooks,
) -> Result<JobRevision, LedgerError> {
    let AutomationClaim {
        scope,
        id,
        expected,
        claim,
        now_ms,
        lease_ms,
    } = claim_request;
    if lease_ms == 0 || lease_ms > 3_600_000 {
        return Err(LedgerError::InvalidInput);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(lease_ms);
    let mut state = ledger
        .lock()
        .await
        .claim_automation(scope, id, expected, claim, now_ms, lease_ms)?;
    if state.job.status != JobStatus::Running {
        return Ok(state);
    }
    if !hooks.bind(ledger, scope, &state.job).await? {
        return ledger.lock().await.finish_automation(
            scope,
            id,
            state.version,
            claim,
            AutomationFinish::Failed(serde_json::json!({"code":"hook_set_mismatch"})),
        );
    }
    let mut results = Vec::new();
    for index in 0..state.job.recipe.actions.len() {
        let action = state.job.recipe.actions[index].clone();
        let revision = state.job.recipe.revision.clone();
        let context = AutomationHookContext {
            scope,
            job: id,
            recipe_revision: &revision,
            index,
            action: &action,
        };
        if let Some(ActionCheckpoint::Completed { result }) = state.job.checkpoints.get(&index) {
            if !hooks
                .run(ledger, &context, claim, Some(result), deadline)
                .await?
            {
                return ledger.lock().await.finish_automation(
                    scope,
                    id,
                    state.version,
                    claim,
                    AutomationFinish::Failed(serde_json::json!({"code":"after_hook_failed"})),
                );
            }
            results.push(result.clone());
            continue;
        }
        if state.job.checkpoints.contains_key(&index) {
            return Err(LedgerError::VersionConflict);
        }
        let latest = ledger
            .lock()
            .await
            .automation(scope, id)?
            .ok_or(LedgerError::InvalidInput)?;
        if latest.version != state.version || latest.job.status != JobStatus::Running {
            return Err(LedgerError::VersionConflict);
        }
        if !tokio::time::timeout_at(deadline, executor.authorize_action(&context))
            .await
            .unwrap_or(false)
        {
            return ledger.lock().await.finish_automation(
                scope,
                id,
                state.version,
                claim,
                AutomationFinish::Failed(
                    serde_json::json!({"code":"executor_authorization_denied"}),
                ),
            );
        }
        if !hooks.run(ledger, &context, claim, None, deadline).await? {
            return ledger.lock().await.finish_automation(
                scope,
                id,
                state.version,
                claim,
                AutomationFinish::Failed(serde_json::json!({"code":"before_hook_denied"})),
            );
        }
        if tokio::time::Instant::now() >= deadline {
            return ledger.lock().await.finish_automation(
                scope,
                id,
                state.version,
                claim,
                AutomationFinish::Failed(serde_json::json!({"code":"lease_expired_before_action"})),
            );
        }
        state = ledger.lock().await.checkpoint_action(
            scope,
            id,
            state.version,
            claim,
            index,
            ActionCheckpoint::Started {
                claim: claim.into(),
            },
        )?;
        let outcome =
            tokio::time::timeout_at(deadline, executor.execute(id, claim, index, &action))
                .await
                .unwrap_or(ActionOutcome::Uncertain);
        match outcome {
            ActionOutcome::Completed(result) => {
                state = ledger.lock().await.checkpoint_action(
                    scope,
                    id,
                    state.version,
                    claim,
                    index,
                    ActionCheckpoint::Completed {
                        result: result.clone(),
                    },
                )?;
                if tokio::time::timeout_at(deadline, executor.after_action(id, index, &result))
                    .await
                    .is_err()
                {
                    return ledger
                        .lock()
                        .await
                        .cancel_automation(scope, id, state.version);
                }
                if !hooks
                    .run(ledger, &context, claim, Some(&result), deadline)
                    .await?
                {
                    return ledger.lock().await.finish_automation(
                        scope,
                        id,
                        state.version,
                        claim,
                        AutomationFinish::Failed(serde_json::json!({"code":"after_hook_failed"})),
                    );
                }
                results.push(result);
            }
            ActionOutcome::RetrySafe {
                result,
                retry_at_ms,
            } => {
                // The executor explicitly confirmed that this action is safe to repeat.
                let mut retry = state.job.clone();
                retry.checkpoints.remove(&index);
                retry.result = Some(result);
                retry.status = JobStatus::Scheduled;
                retry.claim = None;
                retry.lease_until_ms = None;
                retry.due_ms = retry_at_ms;
                if retry.attempts >= retry.max_attempts {
                    retry.status = JobStatus::Failed;
                }
                return ledger.lock().await.save_automation(
                    scope,
                    state.version,
                    &format!("retry-{claim}"),
                    retry,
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
            checkpoints: BTreeMap::new(),
        }
    }
    struct TestHook {
        id: &'static str,
        priority: i32,
        deny: bool,
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl AutomationHook for TestHook {
        fn id(&self) -> &str {
            self.id
        }
        fn priority(&self) -> i32 {
            self.priority
        }
        async fn before(&self, context: &AutomationHookContext<'_>) -> HookDecision {
            self.log
                .lock()
                .unwrap()
                .push(format!("before:{}:{}", self.id, context.index));
            if self.deny {
                HookDecision::Deny
            } else {
                HookDecision::Allow
            }
        }
        async fn after(&self, context: &AutomationHookContext<'_>, _: &Value) -> HookDecision {
            self.log
                .lock()
                .unwrap()
                .push(format!("after:{}:{}", self.id, context.index));
            HookDecision::Allow
        }
    }

    struct TestExecutor {
        calls: std::sync::atomic::AtomicUsize,
        uncertain: bool,
    }

    #[async_trait::async_trait]
    impl AutomationExecutor for TestExecutor {
        async fn before_action(&self, _: &str, _: usize) -> bool {
            true
        }
        async fn execute(&self, _: &str, _: &str, _: usize, _: &RecipeAction) -> ActionOutcome {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.uncertain {
                ActionOutcome::Uncertain
            } else {
                ActionOutcome::Completed(serde_json::json!({"ok":true}))
            }
        }
    }

    fn hook(
        id: &'static str,
        priority: i32,
        deny: bool,
        log: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) -> std::sync::Arc<dyn AutomationHook> {
        std::sync::Arc::new(TestHook {
            id,
            priority,
            deny,
            log: log.clone(),
        })
    }

    #[tokio::test]
    async fn hooks_are_ordered_audited_and_cannot_grant_execution() {
        let log = Default::default();
        assert!(
            AutomationHooks::new(vec![
                hook("same", 1, false, &log),
                hook("same", 2, false, &log)
            ])
            .is_err()
        );
        let hooks =
            AutomationHooks::new(vec![hook("z", 2, false, &log), hook("a", 1, false, &log)])
                .unwrap();
        let ledger = tokio::sync::Mutex::new(SqliteLedger::open(":memory:").unwrap());
        let revision = ledger
            .lock()
            .await
            .schedule_automation("scope", job("ordered"))
            .unwrap();
        let executor = TestExecutor {
            calls: 0.into(),
            uncertain: false,
        };
        let result = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "ordered",
                expected: revision.version,
                claim: "claim",
                now_ms: 10,
                lease_ms: 100,
            },
            &executor,
            &hooks,
        )
        .await
        .unwrap();
        assert_eq!(result.job.status, JobStatus::Completed);
        assert_eq!(
            *log.lock().unwrap(),
            ["before:a:0", "before:z:0", "after:a:0", "after:z:0"]
        );
        assert_eq!(executor.calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let denied = AutomationHooks::new(vec![hook("deny", 0, true, &log)]).unwrap();
        let revision = ledger
            .lock()
            .await
            .schedule_automation("scope", job("denied"))
            .unwrap();
        let result = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "denied",
                expected: revision.version,
                claim: "claim2",
                now_ms: 10,
                lease_ms: 100,
            },
            &executor,
            &denied,
        )
        .await
        .unwrap();
        assert_eq!(result.job.status, JobStatus::Failed);
        assert_eq!(executor.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reconciliation_runs_after_hook_without_repeating_effect() {
        let log = Default::default();
        let hooks = AutomationHooks::new(vec![hook("audit.v1", 0, false, &log)]).unwrap();
        let ledger = tokio::sync::Mutex::new(SqliteLedger::open(":memory:").unwrap());
        let revision = ledger
            .lock()
            .await
            .schedule_automation("scope", job("resume"))
            .unwrap();
        let executor = TestExecutor {
            calls: 0.into(),
            uncertain: true,
        };
        let stopped = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "resume",
                expected: revision.version,
                claim: "claim",
                now_ms: 10,
                lease_ms: 100,
            },
            &executor,
            &hooks,
        )
        .await
        .unwrap();
        assert_eq!(stopped.job.status, JobStatus::RecoveryRequired);
        let resumed = ledger
            .lock()
            .await
            .reconcile_automation_action(
                "scope",
                "resume",
                stopped.version,
                0,
                Some(serde_json::json!({"ok":true})),
                20,
            )
            .unwrap();
        let result = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "resume",
                expected: resumed.version,
                claim: "claim2",
                now_ms: 20,
                lease_ms: 100,
            },
            &executor,
            &hooks,
        )
        .await
        .unwrap();
        assert_eq!(result.job.status, JobStatus::Completed);
        assert_eq!(executor.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            *log.lock().unwrap(),
            ["before:audit.v1:0", "after:audit.v1:0"]
        );
    }

    struct SlowHook;
    #[async_trait::async_trait]
    impl AutomationHook for SlowHook {
        fn id(&self) -> &str {
            "slow.v1"
        }
        async fn before(&self, _: &AutomationHookContext<'_>) -> HookDecision {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            HookDecision::Allow
        }
    }

    struct SlowExecutor;
    #[async_trait::async_trait]
    impl AutomationExecutor for SlowExecutor {
        async fn before_action(&self, _: &str, _: usize) -> bool {
            true
        }
        async fn execute(&self, _: &str, _: &str, _: usize, _: &RecipeAction) -> ActionOutcome {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            ActionOutcome::Completed(Value::Null)
        }
    }

    #[tokio::test]
    async fn hook_timeout_fails_closed_and_effect_timeout_requires_reconciliation() {
        let ledger = tokio::sync::Mutex::new(SqliteLedger::open(":memory:").unwrap());
        let hooks = AutomationHooks::new(vec![std::sync::Arc::new(SlowHook)])
            .unwrap()
            .with_timeout(std::time::Duration::from_millis(1))
            .unwrap();
        assert!(
            AutomationHooks::default()
                .with_timeout(std::time::Duration::ZERO)
                .is_err()
        );
        let revision = ledger
            .lock()
            .await
            .schedule_automation("scope", job("slow-hook"))
            .unwrap();
        let result = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "slow-hook",
                expected: revision.version,
                claim: "claim",
                now_ms: 10,
                lease_ms: 1000,
            },
            &SlowExecutor,
            &hooks,
        )
        .await
        .unwrap();
        assert_eq!(result.job.status, JobStatus::Failed);
        assert!(result.job.checkpoints.is_empty());
        let revision = ledger
            .lock()
            .await
            .schedule_automation("scope", job("slow-effect"))
            .unwrap();
        let result = execute_automation(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "slow-effect",
                expected: revision.version,
                claim: "claim",
                now_ms: 10,
                lease_ms: 100,
            },
            &SlowExecutor,
        )
        .await
        .unwrap();
        assert_eq!(result.job.status, JobStatus::RecoveryRequired);
        assert!(matches!(
            result.job.checkpoints.get(&0),
            Some(ActionCheckpoint::Started { .. })
        ));
    }

    #[tokio::test]
    async fn changed_hook_set_cannot_resume_a_claim() {
        let log = Default::default();
        let hooks = AutomationHooks::new(vec![hook("policy.v1", 0, false, &log)]).unwrap();
        let ledger = tokio::sync::Mutex::new(SqliteLedger::open(":memory:").unwrap());
        let revision = ledger
            .lock()
            .await
            .schedule_automation("scope", job("changed"))
            .unwrap();
        let executor = TestExecutor {
            calls: 0.into(),
            uncertain: true,
        };
        let stopped = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "changed",
                expected: revision.version,
                claim: "claim",
                now_ms: 10,
                lease_ms: 100,
            },
            &executor,
            &hooks,
        )
        .await
        .unwrap();
        let resumed = ledger
            .lock()
            .await
            .reconcile_automation_action("scope", "changed", stopped.version, 0, None, 20)
            .unwrap();
        let result = execute_automation_with_hooks(
            &ledger,
            AutomationClaim {
                scope: "scope",
                id: "changed",
                expected: resumed.version,
                claim: "claim2",
                now_ms: 20,
                lease_ms: 100,
            },
            &executor,
            &AutomationHooks::default(),
        )
        .await
        .unwrap();
        assert_eq!(result.job.status, JobStatus::Failed);
        assert_eq!(executor.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn discovery_respects_scope_time_dependencies_and_expired_claims() {
        let mut ledger = SqliteLedger::open(":memory:").unwrap();
        let first = ledger.schedule_automation("a", job("first")).unwrap();
        let mut dependent = job("dependent");
        dependent.dependencies.insert("first".into());
        ledger.schedule_automation("a", dependent).unwrap();
        ledger.schedule_automation("b", job("other")).unwrap();
        assert!(ledger.due_automations("a", 9, 10).unwrap().is_empty());
        let due = ledger.due_automations("a", 10, 10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].job.id, "first");
        ledger
            .claim_automation("a", "first", first.version, "worker", 10, 10)
            .unwrap();
        assert!(ledger.due_automations("a", 19, 10).unwrap().is_empty());
        assert_eq!(ledger.due_automations("a", 20, 10).unwrap().len(), 1);
        assert!(ledger.due_automations("a", 20, 0).is_err());
    }
    #[test]
    fn uncertain_actions_require_explicit_reconciliation() {
        let mut ledger = SqliteLedger::open(":memory:").unwrap();
        let scheduled = ledger
            .schedule_automation("scope", job("checkpoint"))
            .unwrap();
        let running = ledger
            .claim_automation("scope", "checkpoint", scheduled.version, "claim", 10, 10)
            .unwrap();
        let started = ledger
            .checkpoint_action(
                "scope",
                "checkpoint",
                running.version,
                "claim",
                0,
                ActionCheckpoint::Started {
                    claim: "claim".into(),
                },
            )
            .unwrap();
        let stopped = ledger
            .cancel_automation("scope", "checkpoint", started.version)
            .unwrap();
        assert!(
            ledger
                .resume_automation("scope", "checkpoint", stopped.version, 20)
                .is_err()
        );
        let reconciled = ledger
            .reconcile_automation_action(
                "scope",
                "checkpoint",
                stopped.version,
                0,
                Some(serde_json::json!({"ok":true})),
                20,
            )
            .unwrap();
        assert!(matches!(
            reconciled.job.checkpoints.get(&0),
            Some(ActionCheckpoint::Completed { .. })
        ));
        assert_eq!(reconciled.job.status, JobStatus::Scheduled);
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
