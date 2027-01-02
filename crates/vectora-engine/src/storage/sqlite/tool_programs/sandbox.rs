//! Linux process isolation for declarative tool programs.
use super::ProgramEffects;
use async_trait::async_trait;
use engine_harness::harness::{ProgramError, encoded_size};
use engine_workspace::{
    workspace::Workspace,
    workspace_sandbox::{SandboxPolicy, SandboxRequest},
};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf};

/// Trusted host configuration. The process receives a JSON envelope on stdin
/// containing the idempotency key and the program arguments.
pub struct SandboxTool {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub files: Vec<PathBuf>,
    pub policy: SandboxPolicy,
}

/// Check the current caller, tool, arguments and approval. This check can run
/// twice and must be safe to repeat without consuming an approval.
#[async_trait]
pub trait SandboxAuthorizer: Send + Sync {
    async fn permits(&self, tool: &str, arguments: &Value) -> bool;
}

/// Runs only configured executables in the workspace sandbox. There is no
/// fallback to an unsandboxed process if namespaces or prlimit are unavailable.
pub struct SandboxProgramEffects<A> {
    pub workspace: Workspace,
    pub tools: BTreeMap<String, SandboxTool>,
    pub authorizer: A,
}

#[async_trait]
impl<A: SandboxAuthorizer> ProgramEffects for SandboxProgramEffects<A> {
    async fn authorize(&self, tool: &str, arguments: &Value) -> bool {
        self.tools.contains_key(tool)
            && encoded_size(arguments, 16 * 1024 * 1024 - 512).is_ok()
            && self.authorizer.permits(tool, arguments).await
    }

    async fn invoke(
        &self,
        tool: &str,
        arguments: Value,
        idempotency_key: &str,
    ) -> Result<Value, ProgramError> {
        if idempotency_key.is_empty()
            || idempotency_key.len() > 256
            || !self.authorize(tool, &arguments).await
        {
            return Err(ProgramError::Denied);
        }
        let config = self.tools.get(tool).ok_or(ProgramError::Denied)?;
        let input = serde_json::to_vec(&serde_json::json!({
            "idempotency_key": idempotency_key, "arguments": arguments
        }))
        .map_err(|_| ProgramError::Invalid)?;
        let result = self
            .workspace
            .run_sandbox_with_input(
                SandboxRequest {
                    executable: config.executable.clone(),
                    arguments: config.arguments.clone(),
                    files: config.files.clone(),
                },
                &config.policy,
                Some(input),
            )
            .await
            .map_err(|_| ProgramError::Execution)?;
        if result.exit_code != Some(0) {
            return Err(ProgramError::Execution);
        }
        serde_json::from_slice(&result.stdout).map_err(|_| ProgramError::Execution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Deny;
    #[async_trait]
    impl SandboxAuthorizer for Deny {
        async fn permits(&self, _: &str, _: &Value) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn denies_direct_invocation_without_current_authorization() {
        let effects = SandboxProgramEffects {
            workspace: Workspace::open(std::path::Path::new("/tmp")).unwrap(),
            tools: BTreeMap::new(),
            authorizer: Deny,
        };
        assert!(matches!(
            effects
                .invoke("unknown", serde_json::json!({}), "key")
                .await,
            Err(ProgramError::Denied)
        ));
    }
    struct Allow;
    #[async_trait]
    impl SandboxAuthorizer for Allow {
        async fn permits(&self, tool: &str, _: &Value) -> bool {
            tool == "echo"
        }
    }

    #[tokio::test]
    #[ignore = "requires Linux bubblewrap, prlimit and user namespaces"]
    async fn executes_json_in_isolated_process() {
        let executable = PathBuf::from("/usr/bin/sh");
        let effects = SandboxProgramEffects {
            workspace: Workspace::open(std::path::Path::new("/tmp")).unwrap(),
            tools: [(
                "echo".into(),
                SandboxTool {
                    executable: executable.clone(),
                    arguments: vec!["-c".into(), "cat".into()],
                    files: vec![],
                    policy: SandboxPolicy {
                        executables: [executable].into(),
                        timeout_ms: 5000,
                        cpu_seconds: 2,
                        memory_bytes: 128 * 1024 * 1024,
                        output_bytes: 4096,
                    },
                },
            )]
            .into(),
            authorizer: Allow,
        };
        let result = effects
            .invoke("echo", serde_json::json!({"ok": true}), "key")
            .await
            .unwrap();
        assert_eq!(result["arguments"], serde_json::json!({"ok": true}));
        assert_eq!(result["idempotency_key"], "key");
    }
}
