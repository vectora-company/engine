//! Shared workspace tools.
pub(crate) use engine_workspace::workspace::{Workspace, contracts, is_tool};

/// Explicit operator-initiated writes. Model tools remain read-only by default.
pub(crate) async fn command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.first().map(String::as_str) == Some("test") {
        #[cfg(target_os = "linux")]
        {
            use engine_workspace::workspace_sandbox::{SandboxPolicy, SandboxRequest};
            let root = args.get(1).ok_or("workspace test requires a root")?;
            let executable = std::path::PathBuf::from(
                args.get(2).ok_or("workspace test requires an executable")?,
            );
            if args.get(3).map(String::as_str) != Some("--confirm") {
                return Err("workspace test requires --confirm".into());
            }
            let split = args
                .iter()
                .position(|v| v == "--")
                .ok_or("separate files and arguments with --")?;
            if split < 4 {
                return Err("invalid workspace test arguments".into());
            }
            let workspace = Workspace::open(std::path::Path::new(root))?;
            let policy = SandboxPolicy {
                executables: [executable.clone()].into_iter().collect(),
                timeout_ms: 60_000,
                cpu_seconds: 30,
                memory_bytes: 1024 * 1024 * 1024,
                output_bytes: 1024 * 1024,
            };
            let result = workspace
                .run_sandbox(
                    SandboxRequest {
                        executable,
                        files: args[4..split]
                            .iter()
                            .map(std::path::PathBuf::from)
                            .collect(),
                        arguments: args[split + 1..].to_vec(),
                    },
                    &policy,
                )
                .await?;
            use std::io::Write;
            std::io::stdout().write_all(&result.stdout)?;
            std::io::stderr().write_all(&result.stderr)?;
            if result.exit_code != Some(0) {
                return Err("sandbox command failed".into());
            }
            return Ok(());
        }
        #[cfg(not(target_os = "linux"))]
        return Err("sandbox unavailable on this platform".into());
    }
    if let [operation, root, path, source] = args
        && operation == "preview"
    {
        let content = std::fs::read_to_string(source)?;
        let workspace = Workspace::open(std::path::Path::new(root))?;
        let (digest, diff) = workspace.preview(std::path::Path::new(path), &content)?;
        eprintln!("sha256: {digest}");
        print!("{diff}");
        return Ok(());
    }
    let [operation, root, path, expected, source, confirm] = args else {
        return Err(
            "use workspace replace <root> <relative-path> <sha256|new> <content-file> --confirm"
                .into(),
        );
    };
    if operation != "replace" || confirm != "--confirm" {
        return Err("workspace write requires explicit --confirm".into());
    }
    let content = std::fs::read_to_string(source)?;
    let workspace = Workspace::open(std::path::Path::new(root))?;
    let digest = workspace.replace(
        std::path::Path::new(path),
        (expected != "new").then_some(expected.as_str()),
        &content,
    )?;
    println!("{digest}");
    Ok(())
}
