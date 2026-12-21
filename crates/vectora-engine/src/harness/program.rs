//! Bounded declarative tool programs. Only the host can authorize or execute effects.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::watch;

pub const TOOL_PROGRAM_VERSION: u16 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolProgram {
    pub version: u16,
    pub id: String,
    pub steps: Vec<ProgramStep>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramStep {
    pub tool: String,
    pub arguments: Value,
    /// Replace a top-level argument with a JSON pointer into an earlier result.
    #[serde(default)]
    pub inputs: Vec<ProgramInput>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramInput {
    pub argument: String,
    pub step: usize,
    pub pointer: String,
}

#[derive(Clone, Copy, Debug)]
pub struct ProgramLimits {
    pub max_steps: usize,
    pub max_bytes: usize,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProgramRecord {
    Started {
        index: usize,
        idempotency_key: String,
    },
    Completed {
        index: usize,
        result: Value,
    },
    Uncertain {
        index: usize,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ProgramError {
    #[error("invalid program or limits")]
    Invalid,
    #[error("program limit exceeded")]
    Limit,
    #[error("program cancelled")]
    Cancelled,
    #[error("tool authorization denied")]
    Denied,
    #[error("host recording failed")]
    Recording,
    #[error("tool execution failed")]
    Execution,
    #[error("tool effect requires reconciliation at step {0}")]
    Uncertain(usize),
}

/// Count encoded bytes without allocating a second copy of potentially large values.
pub(crate) fn encoded_size<T: Serialize + ?Sized>(
    value: &T,
    limit: usize,
) -> Result<usize, ProgramError> {
    struct Counter {
        remaining: usize,
    }
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.remaining = self
                .remaining
                .checked_sub(bytes.len())
                .ok_or_else(|| std::io::Error::other("size limit"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter { remaining: limit };
    serde_json::to_writer(&mut counter, value).map_err(|_| ProgramError::Limit)?;
    Ok(limit - counter.remaining)
}

/// Implementations must check current identity, resource policy and approval for
/// each invocation. The host durably records Started before allowing an effect,
/// and reconciles unfinished records before resuming a program.
#[async_trait::async_trait]
pub trait ProgramHost: Send + Sync {
    async fn authorize(&self, tool: &str, arguments: &Value) -> bool;
    async fn record(&self, program: &str, record: ProgramRecord) -> Result<(), ProgramError>;
    async fn invoke(
        &self,
        tool: &str,
        arguments: Value,
        idempotency_key: &str,
    ) -> Result<Value, ProgramError>;
}

/// Execute a finite sequence. An interrupted invocation is recorded as uncertain;
/// it must be reconciled by the host before retrying.
pub async fn execute_tool_program<H: ProgramHost>(
    program: &ToolProgram,
    limits: ProgramLimits,
    host: &H,
    mut cancelled: watch::Receiver<bool>,
) -> Result<Vec<Value>, ProgramError> {
    if program.version != TOOL_PROGRAM_VERSION
        || program.id.is_empty()
        || program.id.len() > 128
        || !program
            .id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        || limits.max_steps == 0
        || limits.max_steps > 1024
        || limits.max_bytes == 0
        || limits.max_bytes > 16 * 1024 * 1024
        || limits.timeout_ms == 0
        || limits.timeout_ms > 1_800_000
        || program.steps.is_empty()
        || program.steps.len() > limits.max_steps
        || encoded_size(program, limits.max_bytes).is_err()
    {
        return Err(ProgramError::Invalid);
    }
    for (index, step) in program.steps.iter().enumerate() {
        let mut names = std::collections::HashSet::new();
        if step.tool.is_empty()
            || !step.arguments.is_object()
            || step.inputs.iter().any(|input| {
                input.step >= index
                    || input.argument.is_empty()
                    || !input.pointer.starts_with('/')
                    || !names.insert(&input.argument)
            })
        {
            return Err(ProgramError::Invalid);
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(limits.timeout_ms);
    let mut results: Vec<Value> = Vec::new();
    let mut used = 0usize;
    for (index, step) in program.steps.iter().enumerate() {
        if *cancelled.borrow() {
            return Err(ProgramError::Cancelled);
        }
        let mut arguments = step.arguments.clone();
        let mut argument_bytes = encoded_size(&arguments, limits.max_bytes)?;
        for input in &step.inputs {
            let value = results[input.step]
                .pointer(&input.pointer)
                .ok_or(ProgramError::Invalid)?;
            argument_bytes = argument_bytes
                .checked_add(encoded_size(value, limits.max_bytes)?)
                .ok_or(ProgramError::Limit)?;
            if argument_bytes > limits.max_bytes {
                return Err(ProgramError::Limit);
            }
            arguments
                .as_object_mut()
                .ok_or(ProgramError::Invalid)?
                .insert(input.argument.clone(), value.clone());
        }
        if serde_json::to_vec(&arguments)
            .map_err(|_| ProgramError::Invalid)?
            .len()
            > limits.max_bytes
        {
            return Err(ProgramError::Limit);
        }
        let authorized = tokio::select! {
            _ = cancelled.changed() => return Err(ProgramError::Cancelled),
            _ = tokio::time::sleep_until(deadline) => return Err(ProgramError::Limit),
            result = host.authorize(&step.tool, &arguments) => result,
        };
        if !authorized {
            return Err(ProgramError::Denied);
        }
        let key = format!("{}:{index}", program.id);
        // A timed-out write may have committed. Never invoke after an
        // unconfirmed Started record.
        let started = tokio::select! {
            biased;
            _ = cancelled.changed() => false,
            _ = tokio::time::sleep_until(deadline) => false,
            result = host.record(&program.id, ProgramRecord::Started {
                index, idempotency_key: key.clone(),
            }) => { result?; true },
        };
        if !started {
            return Err(ProgramError::Uncertain(index));
        }
        if *cancelled.borrow() || tokio::time::Instant::now() >= deadline {
            return Err(ProgramError::Uncertain(index));
        }
        let outcome = tokio::select! {
            _ = cancelled.changed() => None,
            _ = tokio::time::sleep_until(deadline) => None,
            result = host.invoke(&step.tool, arguments, &key) => result.ok(),
        };
        let Some(result) = outcome else {
            let _ = tokio::time::timeout(
                Duration::from_secs(1),
                host.record(&program.id, ProgramRecord::Uncertain { index }),
            )
            .await;
            return Err(ProgramError::Uncertain(index));
        };
        let size = match encoded_size(&result, limits.max_bytes - used) {
            Ok(size) => size,
            Err(_) => {
                // Started remains durable even if recording the uncertainty fails.
                let _ = tokio::time::timeout(
                    Duration::from_secs(1),
                    host.record(&program.id, ProgramRecord::Uncertain { index }),
                )
                .await;
                return Err(ProgramError::Uncertain(index));
            }
        };
        used += size;
        let completed = tokio::select! {
            biased;
            _ = cancelled.changed() => false,
            _ = tokio::time::sleep_until(deadline) => false,
            result = host.record(&program.id, ProgramRecord::Completed {
                index, result: result.clone(),
            }) => result.is_ok(),
        };
        if !completed {
            return Err(ProgramError::Uncertain(index));
        }
        results.push(result);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Host {
        calls: Mutex<Vec<String>>,
        records: Mutex<Vec<ProgramRecord>>,
    }
    #[async_trait::async_trait]
    impl ProgramHost for Host {
        async fn authorize(&self, tool: &str, _: &Value) -> bool {
            tool != "denied"
        }
        async fn record(&self, _: &str, record: ProgramRecord) -> Result<(), ProgramError> {
            self.records.lock().unwrap().push(record);
            Ok(())
        }
        async fn invoke(
            &self,
            tool: &str,
            arguments: Value,
            key: &str,
        ) -> Result<Value, ProgramError> {
            self.calls.lock().unwrap().push(key.into());
            if tool == "crash" {
                return Err(ProgramError::Invalid);
            }
            Ok(arguments)
        }
    }
    fn program(tools: &[&str]) -> ToolProgram {
        ToolProgram {
            version: TOOL_PROGRAM_VERSION,
            id: "test".into(),
            steps: tools
                .iter()
                .map(|tool| ProgramStep {
                    tool: (*tool).into(),
                    arguments: json!({"value":1}),
                    inputs: vec![],
                })
                .collect(),
        }
    }
    fn limits() -> ProgramLimits {
        ProgramLimits {
            max_steps: 8,
            max_bytes: 4096,
            timeout_ms: 1000,
        }
    }
    #[tokio::test]
    async fn authorizes_each_step_and_passes_prior_results() {
        let host = Host::default();
        let (_cancel, rx) = watch::channel(false);
        let mut p = program(&["read", "write", "denied"]);
        p.steps[1].inputs.push(ProgramInput {
            argument: "previous".into(),
            step: 0,
            pointer: "/value".into(),
        });
        assert!(matches!(
            execute_tool_program(&p, limits(), &host, rx).await,
            Err(ProgramError::Denied)
        ));
        assert_eq!(host.calls.lock().unwrap().len(), 2);
        let records = host.records.lock().unwrap();
        assert!(
            matches!(&records[3], ProgramRecord::Completed { result, .. } if result["previous"] == 1)
        );
    }
    #[tokio::test]
    async fn failed_effect_requires_reconciliation_and_invalid_forward_refs_are_rejected() {
        let host = Host::default();
        let (_cancel, rx) = watch::channel(false);
        assert!(matches!(
            execute_tool_program(&program(&["crash"]), limits(), &host, rx).await,
            Err(ProgramError::Uncertain(0))
        ));
        assert!(matches!(
            host.records.lock().unwrap().last(),
            Some(ProgramRecord::Uncertain { index: 0 })
        ));
        let mut p = program(&["read"]);
        p.steps[0].inputs.push(ProgramInput {
            argument: "x".into(),
            step: 0,
            pointer: "/value".into(),
        });
        let (_cancel, rx) = watch::channel(false);
        assert!(matches!(
            execute_tool_program(&p, limits(), &host, rx).await,
            Err(ProgramError::Invalid)
        ));
    }
    struct SlowHost;
    #[async_trait::async_trait]
    impl ProgramHost for SlowHost {
        async fn authorize(&self, _: &str, _: &Value) -> bool {
            true
        }
        async fn record(&self, _: &str, _: ProgramRecord) -> Result<(), ProgramError> {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(())
        }
        async fn invoke(&self, _: &str, _: Value, _: &str) -> Result<Value, ProgramError> {
            panic!("effect must not run before durable recording")
        }
    }

    #[tokio::test]
    async fn stalled_record_never_starts_an_effect() {
        let (_cancel, rx) = watch::channel(false);
        let mut limits = limits();
        limits.timeout_ms = 20;
        assert!(matches!(
            execute_tool_program(&program(&["write"]), limits, &SlowHost, rx).await,
            Err(ProgramError::Uncertain(0))
        ));
    }

    #[test]
    fn encoded_size_enforces_exact_limit() {
        let value = json!({"x":"abc"});
        let len = serde_json::to_vec(&value).unwrap().len();
        assert_eq!(encoded_size(&value, len).unwrap(), len);
        assert!(matches!(
            encoded_size(&value, len - 1),
            Err(ProgramError::Limit)
        ));
    }
}
