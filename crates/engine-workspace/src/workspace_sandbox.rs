//! Explicitly authorized Linux sandbox for running tests on a private snapshot.
//! The caller supplies the executable allowlist and limits from trusted policy.
use engine_core::{Capability, ModuleDescriptor};
use std::{collections::BTreeSet, path::PathBuf};

/// Descritor do módulo `workspace_sandbox` no registro da Engine.
///
/// O módulo mora nesta crate, `engine-workspace`; a fachada
/// `vectora-engine` só reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `workspace_sandbox.snapshot-execution`: `Workspace::run_sandbox, run_sandbox_with_input`; teste `contract_workspace_sandbox_snapshot_execution_linux_portion`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "workspace_sandbox",
    crate_name: Some("engine-workspace"),
    capabilities: &[Capability::partial(
        "workspace_sandbox.snapshot-execution",
        1,
        "Só no Linux, com bubblewrap e executável na allowlist do host; fora do Linux a operação retorna indisponível",
    )],
};

pub struct SandboxPolicy {
    pub executables: BTreeSet<PathBuf>,
    pub timeout_ms: u64,
    pub cpu_seconds: u64,
    pub memory_bytes: u64,
    pub output_bytes: usize,
}

pub struct SandboxRequest {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    /// Files copied into the sandbox. Changes are discarded after execution.
    pub files: Vec<PathBuf>,
}

pub struct SandboxResult {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("sandbox request denied or invalid")]
    Denied,
    #[error("sandbox unavailable")]
    Unavailable,
    #[error("sandbox exceeded its time limit")]
    Timeout,
    #[error("sandbox exceeded its output limit")]
    OutputLimit,
    #[error("snapshot file unavailable")]
    Snapshot,
}

#[cfg(target_os = "linux")]
struct Snapshot(PathBuf);
#[cfg(target_os = "linux")]
impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "linux")]
impl crate::workspace::Workspace {
    /// Run an allowlisted executable in a network-isolated bubblewrap namespace.
    /// Dropping the future terminates the sandbox. Only requested files are copied.
    pub async fn run_sandbox(
        &self,
        request: SandboxRequest,
        policy: &SandboxPolicy,
    ) -> Result<SandboxResult, SandboxError> {
        self.run_sandbox_with_input(request, policy, None).await
    }

    /// Pass bounded input over stdin so credentials and arguments do not
    /// appear in the process command line.
    pub async fn run_sandbox_with_input(
        &self,
        request: SandboxRequest,
        policy: &SandboxPolicy,
        input: Option<Vec<u8>>,
    ) -> Result<SandboxResult, SandboxError> {
        if input
            .as_ref()
            .is_some_and(|bytes| bytes.len() > 16 * 1024 * 1024)
        {
            return Err(SandboxError::Denied);
        }
        use engine_chat::chat::{ToolArguments, ToolCall};
        use std::{os::unix::fs::DirBuilderExt, process::Stdio, time::Duration};
        use tokio::io::AsyncReadExt;
        if !policy.executables.contains(&request.executable)
            || !request.executable.starts_with("/usr/bin")
            || request
                .executable
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || policy.timeout_ms == 0
            || policy.timeout_ms > 300_000
            || policy.cpu_seconds == 0
            || policy.cpu_seconds > 300
            || !(16 * 1024 * 1024..=4 * 1024 * 1024 * 1024).contains(&policy.memory_bytes)
            || policy.output_bytes == 0
            || policy.output_bytes > 4 * 1024 * 1024
            || request.files.len() > 256
            || request.arguments.len() > 256
            || request
                .arguments
                .iter()
                .any(|a| a.len() > 4096 || a.contains('\0'))
        {
            return Err(SandboxError::Denied);
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| SandboxError::Unavailable)?;
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("engine-sandbox-{suffix}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| SandboxError::Unavailable)?;
        let snapshot = Snapshot(path);
        let mut total = 0usize;
        let mut seen = BTreeSet::new();
        for relative in &request.files {
            let name = relative.to_str().ok_or(SandboxError::Snapshot)?;
            if !seen.insert(relative.clone()) {
                return Err(SandboxError::Denied);
            }
            let content = self
                .execute(&ToolCall {
                    id: "snapshot".into(),
                    name: "workspace_read".into(),
                    arguments: ToolArguments::from_json(
                        &serde_json::json!({"path":name}).to_string(),
                    ),
                })
                .map_err(|_| SandboxError::Snapshot)?;
            total = total
                .checked_add(content.len())
                .ok_or(SandboxError::Snapshot)?;
            if total > 8 * 1024 * 1024 {
                return Err(SandboxError::Snapshot);
            }
            let destination = snapshot.0.join(relative);
            let parent = destination.parent().ok_or(SandboxError::Snapshot)?;
            std::fs::create_dir_all(parent).map_err(|_| SandboxError::Snapshot)?;
            std::fs::write(destination, content).map_err(|_| SandboxError::Snapshot)?;
        }
        let mut child = tokio::process::Command::new("/usr/bin/bwrap")
            .env_clear()
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "usr/bin",
                "/bin",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--setenv",
                "PATH",
                "/usr/bin:/bin",
                "--setenv",
                "HOME",
                "/tmp",
                "--bind",
            ])
            .arg(&snapshot.0)
            .args(["/workspace", "--chdir", "/workspace", "/usr/bin/prlimit"])
            .arg(format!("--as={}", policy.memory_bytes))
            .arg(format!("--cpu={}", policy.cpu_seconds))
            .arg("--")
            .arg(&request.executable)
            .args(&request.arguments)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| SandboxError::Unavailable)?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or(SandboxError::Unavailable)?;
        let stderr = child.stderr.take().ok_or(SandboxError::Unavailable)?;
        let limit = policy.output_bytes;
        let collect = |reader: Box<dyn tokio::io::AsyncRead + Unpin + Send>| async move {
            let mut bytes = Vec::new();
            reader
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| SandboxError::Unavailable)?;
            if bytes.len() > limit {
                return Err(SandboxError::OutputLimit);
            }
            Ok(bytes)
        };
        let result = tokio::time::timeout(Duration::from_millis(policy.timeout_ms), async {
            let (stdout, stderr, status, ()) = tokio::try_join!(
                collect(Box::new(stdout)),
                collect(Box::new(stderr)),
                async { child.wait().await.map_err(|_| SandboxError::Unavailable) },
                async move {
                    use tokio::io::AsyncWriteExt;
                    if let (Some(mut stdin), Some(input)) = (stdin, input) {
                        stdin
                            .write_all(&input)
                            .await
                            .map_err(|_| SandboxError::Unavailable)?;
                    }
                    Ok(())
                }
            )?;
            Ok(SandboxResult {
                exit_code: status.code(),
                stdout,
                stderr,
            })
        })
        .await;
        match result {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(error)) => {
                let _ = child.kill().await;
                Err(error)
            }
            Err(_) => {
                let _ = child.kill().await;
                Err(SandboxError::Timeout)
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl crate::workspace::Workspace {
    pub async fn run_sandbox(
        &self,
        _request: SandboxRequest,
        _policy: &SandboxPolicy,
    ) -> Result<SandboxResult, SandboxError> {
        Err(SandboxError::Unavailable)
    }

    pub async fn run_sandbox_with_input(
        &self,
        _request: SandboxRequest,
        _policy: &SandboxPolicy,
        _input: Option<Vec<u8>>,
    ) -> Result<SandboxResult, SandboxError> {
        Err(SandboxError::Unavailable)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    fn policy() -> SandboxPolicy {
        SandboxPolicy {
            executables: [PathBuf::from("/usr/bin/cat")].into_iter().collect(),
            timeout_ms: 5000,
            cpu_seconds: 2,
            memory_bytes: 128 * 1024 * 1024,
            output_bytes: 4096,
        }
    }
    #[tokio::test]
    async fn denies_unlisted_executables() {
        let workspace = Workspace::open(std::path::Path::new("/tmp")).unwrap();
        let result = workspace
            .run_sandbox(
                SandboxRequest {
                    executable: "/usr/bin/sh".into(),
                    arguments: vec![],
                    files: vec![],
                },
                &policy(),
            )
            .await;
        assert!(matches!(result, Err(SandboxError::Denied)));
    }
    #[tokio::test]
    #[ignore = "requires Linux bubblewrap, prlimit and user namespaces"]
    async fn runs_on_private_snapshot() {
        let root = std::env::temp_dir().join(format!("engine-sandbox-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("test.txt"), "hello").unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let result = workspace
            .run_sandbox(
                SandboxRequest {
                    executable: "/usr/bin/cat".into(),
                    arguments: vec!["test.txt".into()],
                    files: vec!["test.txt".into()],
                },
                &policy(),
            )
            .await
            .unwrap();
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.stdout, b"hello");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    #[ignore = "requires Linux bubblewrap, prlimit and user namespaces"]
    async fn sandbox_enforces_timeout_and_output_limits() {
        let root =
            std::env::temp_dir().join(format!("engine-sandbox-limits-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("input"), "more than ten bytes").unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let mut limits = policy();
        limits.executables.insert("/usr/bin/sleep".into());
        limits.timeout_ms = 100;
        let result = workspace
            .run_sandbox(
                SandboxRequest {
                    executable: "/usr/bin/sleep".into(),
                    arguments: vec!["5".into()],
                    files: vec![],
                },
                &limits,
            )
            .await;
        assert!(matches!(result, Err(SandboxError::Timeout)));
        limits.timeout_ms = 5000;
        limits.output_bytes = 4;
        let result = workspace
            .run_sandbox(
                SandboxRequest {
                    executable: "/usr/bin/cat".into(),
                    arguments: vec!["input".into()],
                    files: vec!["input".into()],
                },
                &limits,
            )
            .await;
        assert!(matches!(result, Err(SandboxError::OutputLimit)));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;

    #[test]
    fn contract_workspace_sandbox_snapshot_execution_linux_portion() {
        let capability = DESCRIPTOR
            .capability("workspace_sandbox.snapshot-execution")
            .unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("Linux"));
        assert!(matches!(
            SandboxError::Unavailable.to_string().as_str(),
            "sandbox unavailable"
        ));
    }
}
