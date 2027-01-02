//! Durable tool-program execution. Interrupted effects require host reconciliation.
use super::{EventDraft, SqliteLedger};
use async_trait::async_trait;
use engine_harness::harness::{
    ProgramError, ProgramHost, ProgramLimits, ProgramRecord, ToolProgram, encoded_size,
    execute_tool_program,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use tokio::sync::{Mutex, watch};

#[cfg(target_os = "linux")]
pub mod sandbox;

/// Trusted host policy and tool adapters. Authorization is checked before each step.
#[async_trait]
pub trait ProgramEffects: Send + Sync {
    async fn authorize(&self, tool: &str, arguments: &Value) -> bool;
    async fn invoke(
        &self,
        tool: &str,
        arguments: Value,
        idempotency_key: &str,
    ) -> Result<Value, ProgramError>;
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    digest: String,
    record: JournalRecord,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum JournalRecord {
    Started { index: usize, owner: String },
    Completed { index: usize, result: Value },
    Uncertain { index: usize },
    RetryAuthorized { index: usize },
}

#[derive(Default)]
struct Journal {
    version: u64,
    steps: BTreeMap<usize, JournalRecord>,
}

fn digest(program: &ToolProgram) -> Result<String, ProgramError> {
    let bytes = serde_json::to_vec(program).map_err(|_| ProgramError::Invalid)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

fn load(
    ledger: &SqliteLedger,
    scope: &str,
    program: &ToolProgram,
    hash: &str,
) -> Result<Journal, ProgramError> {
    if program.id.is_empty()
        || program.id.len() > 128
        || !program
            .id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err(ProgramError::Invalid);
    }
    let aggregate = format!("tool-program:{}", program.id);
    let mut journal = Journal::default();
    loop {
        let events = ledger
            .read(scope, &aggregate, journal.version, 1000)
            .map_err(|_| ProgramError::Recording)?;
        if events.is_empty() {
            break;
        }
        for event in events {
            let entry: Entry =
                serde_json::from_value(event.payload).map_err(|_| ProgramError::Recording)?;
            if entry.digest != hash {
                return Err(ProgramError::Invalid);
            }
            journal.version = event.sequence;
            let index = match &entry.record {
                JournalRecord::Started { index, .. }
                | JournalRecord::Completed { index, .. }
                | JournalRecord::Uncertain { index }
                | JournalRecord::RetryAuthorized { index } => *index,
            };
            if index >= program.steps.len() {
                return Err(ProgramError::Recording);
            }
            if matches!(entry.record, JournalRecord::RetryAuthorized { .. }) {
                journal.steps.remove(&index);
            } else {
                journal.steps.insert(index, entry.record);
            }
        }
    }
    Ok(journal)
}

fn append(
    ledger: &mut SqliteLedger,
    scope: &str,
    program: &str,
    hash: &str,
    journal: &mut Journal,
    record: JournalRecord,
    owner: &str,
) -> Result<(), ProgramError> {
    let entry = Entry {
        digest: hash.into(),
        record: record.clone(),
    };
    let aggregate = format!("tool-program:{program}");
    let key = blake3::hash(format!("{scope}:{aggregate}:{}:{owner}", journal.version).as_bytes())
        .to_hex()
        .to_string();
    let event = ledger
        .append(EventDraft {
            scope: scope.into(),
            aggregate,
            event_id: key.clone(),
            idempotency_key: key,
            event_type: "tool_program.v1".into(),
            payload: serde_json::to_value(entry).map_err(|_| ProgramError::Recording)?,
            expected_version: journal.version,
        })
        .map_err(|_| ProgramError::Recording)?;
    journal.version = event.sequence;
    let index = match &record {
        JournalRecord::Started { index, .. }
        | JournalRecord::Completed { index, .. }
        | JournalRecord::Uncertain { index }
        | JournalRecord::RetryAuthorized { index } => *index,
    };
    if matches!(record, JournalRecord::RetryAuthorized { .. }) {
        journal.steps.remove(&index);
    } else {
        journal.steps.insert(index, record);
    }
    Ok(())
}

struct JournalHost<'a, E> {
    ledger: &'a Mutex<SqliteLedger>,
    scope: &'a str,
    hash: String,
    owner: String,
    journal: Mutex<Journal>,
    effects: &'a E,
}

#[async_trait]
impl<E: ProgramEffects> ProgramHost for JournalHost<'_, E> {
    async fn authorize(&self, tool: &str, arguments: &Value) -> bool {
        self.effects.authorize(tool, arguments).await
    }
    async fn record(&self, program: &str, record: ProgramRecord) -> Result<(), ProgramError> {
        let mut journal = self.journal.lock().await;
        let next = match record {
            ProgramRecord::Started { index, .. } => match journal.steps.get(&index) {
                Some(JournalRecord::Completed { .. }) => return Ok(()),
                Some(_) => return Err(ProgramError::Uncertain(index)),
                None => JournalRecord::Started {
                    index,
                    owner: self.owner.clone(),
                },
            },
            ProgramRecord::Completed { index, result } => {
                if let Some(JournalRecord::Completed {
                    result: previous, ..
                }) = journal.steps.get(&index)
                {
                    return if previous == &result {
                        Ok(())
                    } else {
                        Err(ProgramError::Recording)
                    };
                }
                if !matches!(journal.steps.get(&index), Some(JournalRecord::Started { owner, .. }) if owner == &self.owner)
                {
                    return Err(ProgramError::Recording);
                }
                JournalRecord::Completed { index, result }
            }
            ProgramRecord::Uncertain { index } => {
                if !matches!(journal.steps.get(&index), Some(JournalRecord::Started { owner, .. }) if owner == &self.owner)
                {
                    return Err(ProgramError::Recording);
                }
                JournalRecord::Uncertain { index }
            }
        };
        append(
            &mut *self.ledger.lock().await,
            self.scope,
            program,
            &self.hash,
            &mut journal,
            next,
            &self.owner,
        )
    }
    async fn invoke(&self, tool: &str, arguments: Value, key: &str) -> Result<Value, ProgramError> {
        let index = key
            .rsplit_once(':')
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .ok_or(ProgramError::Invalid)?;
        if let Some(JournalRecord::Completed { result, .. }) =
            self.journal.lock().await.steps.get(&index)
        {
            return Ok(result.clone());
        }
        // The host may share an idempotency store across consumer scopes.
        let scoped_key = blake3::hash(
            &serde_json::to_vec(&(self.scope, &self.hash, key))
                .map_err(|_| ProgramError::Invalid)?,
        )
        .to_hex()
        .to_string();
        self.effects.invoke(tool, arguments, &scoped_key).await
    }
}

/// Resume completed steps from the journal. An interrupted step must be
/// reconciled by the host before another execution can proceed.
pub async fn execute_durable_tool_program<E: ProgramEffects>(
    ledger: &Mutex<SqliteLedger>,
    scope: &str,
    program: &ToolProgram,
    limits: ProgramLimits,
    effects: &E,
    cancelled: watch::Receiver<bool>,
) -> Result<Vec<Value>, ProgramError> {
    encoded_size(program, limits.max_bytes.min(16 * 1024 * 1024))?;
    let hash = digest(program)?;
    let journal = load(&*ledger.lock().await, scope, program, &hash)?;
    for (index, record) in &journal.steps {
        if !matches!(record, JournalRecord::Completed { .. }) {
            return Err(ProgramError::Uncertain(*index));
        }
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| ProgramError::Recording)?;
    let host = JournalHost {
        ledger,
        scope,
        hash,
        owner: blake3::hash(&random).to_hex().to_string(),
        journal: Mutex::new(journal),
        effects,
    };
    execute_tool_program(program, limits, &host, cancelled).await
}

/// Called only after the host has stopped the previous executor and verified
/// the external outcome. A still-running executor may have an in-flight effect.
/// None explicitly authorizes retry of the interrupted step.
pub async fn reconcile_tool_program_step(
    ledger: &Mutex<SqliteLedger>,
    scope: &str,
    program: &ToolProgram,
    index: usize,
    verified_result: Option<Value>,
) -> Result<(), ProgramError> {
    let hash = digest(program)?;
    let mut ledger = ledger.lock().await;
    let mut journal = load(&ledger, scope, program, &hash)?;
    if !matches!(
        journal.steps.get(&index),
        Some(JournalRecord::Started { .. } | JournalRecord::Uncertain { .. })
    ) {
        return Err(ProgramError::Invalid);
    }
    let record = match verified_result {
        Some(result) => JournalRecord::Completed { index, result },
        None => JournalRecord::RetryAuthorized { index },
    };
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| ProgramError::Recording)?;
    append(
        &mut ledger,
        scope,
        &program.id,
        &hash,
        &mut journal,
        record,
        blake3::hash(&random).to_hex().as_ref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_harness::harness::{ProgramStep, TOOL_PROGRAM_VERSION};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Effects {
        calls: AtomicUsize,
        fail: bool,
    }
    #[async_trait]
    impl ProgramEffects for Effects {
        async fn authorize(&self, _: &str, _: &Value) -> bool {
            true
        }
        async fn invoke(&self, _: &str, _: Value, _: &str) -> Result<Value, ProgramError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err(ProgramError::Recording)
            } else {
                Ok(json!({"ok":true}))
            }
        }
    }
    fn program() -> ToolProgram {
        ToolProgram {
            version: TOOL_PROGRAM_VERSION,
            id: "test".into(),
            steps: vec![ProgramStep {
                tool: "read".into(),
                arguments: json!({}),
                inputs: vec![],
            }],
        }
    }
    fn limits() -> ProgramLimits {
        ProgramLimits {
            max_steps: 10,
            max_bytes: 4096,
            timeout_ms: 1000,
        }
    }
    #[tokio::test]
    async fn completed_effects_are_replayed_without_reinvocation() {
        let ledger = Mutex::new(SqliteLedger::open(":memory:").unwrap());
        let effects = Effects {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        for _ in 0..2 {
            let (_cancel_tx, cancel) = watch::channel(false);
            let result = execute_durable_tool_program(
                &ledger,
                "scope",
                &program(),
                limits(),
                &effects,
                cancel,
            )
            .await
            .unwrap();
            assert_eq!(result, vec![json!({"ok":true})]);
        }
        assert_eq!(effects.calls.load(Ordering::SeqCst), 1);
        let mut changed = program();
        changed.steps[0].tool = "write".into();
        let (_cancel_tx, cancel) = watch::channel(false);
        assert!(matches!(
            execute_durable_tool_program(&ledger, "scope", &changed, limits(), &effects, cancel)
                .await,
            Err(ProgramError::Invalid)
        ));
    }
    #[tokio::test]
    async fn uncertain_effect_requires_explicit_reconciliation() {
        let ledger = Mutex::new(SqliteLedger::open(":memory:").unwrap());
        let effects = Effects {
            calls: AtomicUsize::new(0),
            fail: true,
        };
        let (_cancel_tx, cancel) = watch::channel(false);
        assert!(matches!(
            execute_durable_tool_program(&ledger, "scope", &program(), limits(), &effects, cancel)
                .await,
            Err(ProgramError::Uncertain(0))
        ));
        let (_cancel_tx, cancel) = watch::channel(false);
        assert!(matches!(
            execute_durable_tool_program(&ledger, "scope", &program(), limits(), &effects, cancel)
                .await,
            Err(ProgramError::Uncertain(0))
        ));
        reconcile_tool_program_step(&ledger, "scope", &program(), 0, Some(json!("verified")))
            .await
            .unwrap();
        let (_cancel_tx, cancel) = watch::channel(false);
        let result =
            execute_durable_tool_program(&ledger, "scope", &program(), limits(), &effects, cancel)
                .await
                .unwrap();
        assert_eq!(result, vec![json!("verified")]);
        assert_eq!(effects.calls.load(Ordering::SeqCst), 1);
    }
}
