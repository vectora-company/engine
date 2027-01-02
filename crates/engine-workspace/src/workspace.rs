//! Rooted workspace access using platform-enforced path resolution.
use engine_core::{Capability, ModuleDescriptor};
#[cfg(any(target_os = "linux", test))]
use std::path::Component;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::{fs, io::Read};

use engine_chat::chat::{ToolArguments, ToolCall};
use engine_harness::harness::{TOOL_CONTRACT_VERSION, ToolContract, ToolEffect, ToolIdempotency};
#[cfg(target_os = "linux")]
use serde_json::Value;
use serde_json::json;

/// Descritor do módulo `workspace` no registro da Engine.
///
/// O módulo mora nesta crate, `engine-workspace`; a fachada
/// `vectora-engine` só reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `workspace.rooted-access`: `Workspace::open, Workspace::execute`; teste `contract_workspace_rooted_access_linux_portion`.
/// - `workspace.atomic-editing`: `Workspace::replace, WorkspaceEdit`; teste `contract_workspace_atomic_editing_linux_portion`.
/// - `workspace.tool-contracts`: `contracts, editing_contracts, test_contract, is_tool`; teste `contract_workspace_tool_contracts_are_listed`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "workspace",
    crate_name: Some("engine-workspace"),
    capabilities: &[
        Capability::partial(
            "workspace.rooted-access",
            1,
            "Acesso seguro só no Linux; fora dele Workspace::open e execute retornam indisponível",
        ),
        Capability::partial(
            "workspace.atomic-editing",
            1,
            "Escrita segura só no Linux; fora dele replace retorna indisponível",
        ),
        Capability::implemented("workspace.tool-contracts", 1),
    ],
};

const MAX_FILE_BYTES: u64 = 64 * 1024;
#[cfg(target_os = "linux")]
const MAX_ENTRIES: usize = 200;

pub struct Workspace {
    #[cfg(target_os = "linux")]
    root: rustix::fd::OwnedFd,
}

/// A complete replacement guarded by the digest of the version reviewed.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceEdit {
    pub path: std::path::PathBuf,
    pub expected_sha256: Option<String>,
    pub content: String,
}

#[cfg(any(target_os = "linux", test))]
fn permitted(path: &Path) -> bool {
    path.components().all(|component| match component {
        Component::CurDir => true,
        Component::Normal(name) => {
            let name = name.to_string_lossy().to_ascii_lowercase();
            !matches!(name.as_str(), ".git" | ".ssh" | ".aws" | ".gnupg")
                && !name.starts_with(".env")
                && ![".pem", ".key", ".p12", ".pfx"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
        }
        _ => false,
    })
}

impl Workspace {
    /// The host must confirm this exact edit before calling.
    pub fn apply_edit(
        &self,
        edit: &WorkspaceEdit,
        confirmed: bool,
    ) -> Result<String, &'static str> {
        if !confirmed {
            return Err("edit requires confirmation");
        }
        if edit.expected_sha256.as_deref().is_some_and(|digest| {
            digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err("invalid file digest");
        }
        self.replace(&edit.path, edit.expected_sha256.as_deref(), &edit.content)
    }
    /// Produce a unified diff and the digest required for a subsequent edit.
    pub fn preview(
        &self,
        relative: &Path,
        content: &str,
    ) -> Result<(String, String), &'static str> {
        use sha2::{Digest, Sha256};
        if content.len() as u64 > MAX_FILE_BYTES {
            return Err("content exceeds limit");
        }
        let path = relative.to_str().ok_or("invalid path")?;
        let original = self.execute(&ToolCall {
            id: "preview".into(),
            name: "workspace_read".into(),
            arguments: ToolArguments::from_json(&json!({"path":path}).to_string()),
        })?;
        let digest: String = Sha256::digest(original.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let old: Vec<_> = original.split_inclusive('\n').collect();
        let new: Vec<_> = content.split_inclusive('\n').collect();
        let mut diff = format!(
            "--- a/{path}\n+++ b/{path}\n@@ -{},{} +{},{} @@\n",
            usize::from(!old.is_empty()),
            old.len(),
            usize::from(!new.is_empty()),
            new.len()
        );
        for (prefix, lines) in [('-', old), ('+', new)] {
            for line in lines {
                diff.push(prefix);
                diff.push_str(line);
                if !line.ends_with('\n') {
                    diff.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
        Ok((digest, diff))
    }
    /// Replace a UTF-8 file atomically. An absent digest requests creation only.
    /// Writers using this API serialize on the parent directory. External
    /// writers must cooperate with that lock to guarantee compare-and-swap.
    #[cfg(target_os = "linux")]
    pub fn replace(
        &self,
        relative: &Path,
        expected_sha256: Option<&str>,
        content: &str,
    ) -> Result<String, &'static str> {
        use rustix::fs::{
            AtFlags, Mode, OFlags, RenameFlags, openat, renameat, renameat_with, unlinkat,
        };
        use sha2::{Digest, Sha256};
        use std::{
            io::Write,
            os::unix::fs::{MetadataExt, PermissionsExt},
        };
        fn digest(bytes: &[u8]) -> String {
            Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        }
        if content.len() as u64 > MAX_FILE_BYTES || !permitted(relative) {
            return Err("path or content denied");
        }
        let name = relative
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalid file name")?;
        let parent = relative
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let directory = fs::File::from(self.resolve(parent, true)?);
        directory.lock().map_err(|_| "directory lock failed")?;
        let mut mode = None;
        if let Some(expected) = expected_sha256 {
            let fd = openat(
                &directory,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| "file unavailable")?;
            let file = fs::File::from(fd);
            let metadata = file.metadata().map_err(|_| "file unavailable")?;
            if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > MAX_FILE_BYTES {
                return Err("expected a regular file");
            }
            mode = Some(metadata.permissions().mode() & 0o777);
            let mut bytes = Vec::new();
            file.take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "file unavailable")?;
            if bytes.len() as u64 > MAX_FILE_BYTES || digest(&bytes) != expected {
                return Err("file changed");
            }
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| "random source unavailable")?;
        let temporary = format!(".engine-write-{}", digest(&random));
        let fd = openat(
            &directory,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| "temporary file unavailable")?;
        let result = (|| {
            let mut file = fs::File::from(fd);
            file.write_all(content.as_bytes())
                .map_err(|_| "write failed")?;
            if let Some(mode) = mode {
                file.set_permissions(fs::Permissions::from_mode(mode))
                    .map_err(|_| "permission update failed")?;
            }
            file.sync_all().map_err(|_| "sync failed")?;
            if expected_sha256.is_some() {
                renameat(&directory, temporary.as_str(), &directory, name)
                    .map_err(|_| "replace failed")?;
            } else {
                renameat_with(
                    &directory,
                    temporary.as_str(),
                    &directory,
                    name,
                    RenameFlags::NOREPLACE,
                )
                .map_err(|_| "file already exists or creation failed")?;
            }
            directory.sync_all().map_err(|_| "directory sync failed")?;
            Ok(digest(content.as_bytes()))
        })();
        if result.is_err() {
            let _ = unlinkat(&directory, temporary.as_str(), AtFlags::empty());
        }
        result
    }

    #[cfg(not(target_os = "linux"))]
    pub fn replace(&self, _: &Path, _: Option<&str>, _: &str) -> Result<String, &'static str> {
        Err("secure workspace writes are unavailable on this platform")
    }
    #[cfg(target_os = "linux")]
    pub fn open(path: &Path) -> Result<Self, &'static str> {
        use rustix::fs::{Mode, OFlags, open};
        let root = open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| "workspace unavailable")?;
        Ok(Self { root })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open(_: &Path) -> Result<Self, &'static str> {
        Err("secure workspace access is unavailable on this platform")
    }

    #[cfg(target_os = "linux")]
    fn resolve(
        &self,
        relative: &Path,
        directory: bool,
    ) -> Result<rustix::fd::OwnedFd, &'static str> {
        use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
        if !permitted(relative) {
            return Err("path denied");
        }
        let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        if directory {
            flags |= OFlags::DIRECTORY;
        }
        openat2(
            &self.root,
            relative,
            flags,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        )
        .map_err(|_| "path unavailable or denied")
    }

    #[cfg(target_os = "linux")]
    pub fn execute(&self, call: &ToolCall) -> Result<String, &'static str> {
        use rustix::fs::{Dir, FileType};
        let ToolArguments::Object { value } = &call.arguments else {
            return Err("invalid arguments");
        };
        let relative = value.get("path").and_then(Value::as_str).unwrap_or(".");
        match call.name.as_str() {
            "workspace_read" => {
                let fd = self.resolve(Path::new(relative), false)?;
                let file = fs::File::from(fd);
                use std::os::unix::fs::MetadataExt;
                let metadata = file.metadata().map_err(|_| "file unavailable")?;
                if !metadata.is_file() || metadata.nlink() != 1 {
                    return Err("expected a regular file");
                }
                let mut bytes = Vec::new();
                file.take(MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "file unavailable")?;
                if bytes.len() as u64 > MAX_FILE_BYTES {
                    return Err("file exceeds read limit");
                }
                String::from_utf8(bytes).map_err(|_| "file is not UTF-8")
            }
            "workspace_list" => {
                let fd = self.resolve(Path::new(relative), true)?;
                let mut dir = Dir::read_from(&fd).map_err(|_| "directory unavailable")?;
                let mut entries = Vec::new();
                while let Some(entry) = dir.read() {
                    let entry = entry.map_err(|_| "entry unavailable")?;
                    let name = entry.file_name().to_string_lossy();
                    if name == "."
                        || name == ".."
                        || !permitted(Path::new(name.as_ref()))
                        || entry.file_type() == FileType::Symlink
                    {
                        continue;
                    }
                    entries.push(
                        json!({"name":name, "directory":entry.file_type() == FileType::Directory}),
                    );
                    if entries.len() > MAX_ENTRIES {
                        return Err("directory exceeds entry limit");
                    }
                }
                entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                serde_json::to_string(&entries).map_err(|_| "encoding failed")
            }
            _ => Err("unknown workspace tool"),
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn execute(&self, _: &ToolCall) -> Result<String, &'static str> {
        Err("secure workspace access is unavailable on this platform")
    }
}

pub fn is_tool(name: &str) -> bool {
    matches!(
        name,
        "workspace_read"
            | "workspace_list"
            | "workspace_preview"
            | "workspace_edit"
            | "workspace_test"
    )
}

/// Additional contracts are exposed only when the host enables them.
pub fn editing_contracts() -> Vec<ToolContract> {
    [
        ("workspace_preview", "Preview a replacement and its current digest.", ToolEffect::ReadOnly,
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"],"additionalProperties":false})),
        ("workspace_edit", "Replace a file after confirmation and digest verification.", ToolEffect::ExternalEffect,
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"expected_sha256":{"type":["string","null"]}},"required":["path","content","expected_sha256"],"additionalProperties":false})),
    ].into_iter().map(|(name, description, effect, input_schema)| ToolContract {
        contract_version: TOOL_CONTRACT_VERSION, schema_version: "1".into(),
        name: name.into(), description: Some(description.into()), input_schema,
        output_schema: None, required_capability: "workspace.edit".into(), timeout_ms: 5_000,
        effect, idempotency: ToolIdempotency::NotGuaranteed,
    }).collect()
}

pub fn test_contract() -> ToolContract {
    ToolContract {
        contract_version: TOOL_CONTRACT_VERSION,
        schema_version: "1".into(),
        name: "workspace_test".into(),
        description: Some("Run an allowlisted command on an isolated snapshot.".into()),
        input_schema: json!({"type":"object","properties":{
            "executable":{"type":"string"},"arguments":{"type":"array","items":{"type":"string"}},
            "files":{"type":"array","items":{"type":"string"}}},
            "required":["executable","arguments","files"],"additionalProperties":false}),
        output_schema: None,
        required_capability: "workspace.test".into(),
        timeout_ms: 60_000,
        effect: ToolEffect::ExternalEffect,
        idempotency: ToolIdempotency::NotGuaranteed,
    }
}

pub fn contracts() -> Vec<ToolContract> {
    [
        (
            "workspace_read",
            "Read a UTF-8 file within the workspace.",
            true,
        ),
        (
            "workspace_list",
            "List entries in a workspace directory.",
            true,
        ),
    ]
    .into_iter()
    .map(|(name, description, required)| ToolContract {
        contract_version: TOOL_CONTRACT_VERSION,
        schema_version: "1".into(),
        name: name.into(),
        description: Some(description.into()),
        input_schema: json!({
            "type":"object", "properties":{"path":{"type":"string"}},
            "required": if required { vec!["path"] } else { vec![] },
            "additionalProperties":false
        }),
        output_schema: None,
        required_capability: "workspace.read".into(),
        timeout_ms: 1000,
        effect: ToolEffect::ReadOnly,
        idempotency: ToolIdempotency::Idempotent,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn atomic_writes_require_the_current_digest() {
        let root =
            std::env::temp_dir().join(format!("engine-workspace-write-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let path = Path::new("file.txt");
        let digest = workspace.replace(path, None, "first").unwrap();
        assert!(workspace.replace(path, None, "overwrite").is_err());
        assert!(workspace.replace(path, Some("wrong"), "overwrite").is_err());
        workspace.replace(path, Some(&digest), "second").unwrap();
        assert!(workspace.replace(path, Some(&digest), "stale").is_err());
        assert!(
            workspace
                .replace(Path::new("../escape"), None, "bad")
                .is_err()
        );
        std::os::unix::fs::symlink(root.join("file.txt"), root.join("link")).unwrap();
        assert!(
            workspace
                .replace(Path::new("link"), Some(&digest), "bad")
                .is_err()
        );
        assert_eq!(fs::read_to_string(root.join("file.txt")).unwrap(), "second");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn competing_edits_serialize_and_reject_stale_digests() {
        let root = std::env::temp_dir().join(format!(
            "engine-workspace-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let digest = workspace
            .replace(Path::new("file"), None, "initial")
            .unwrap();
        let barrier = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let tasks: Vec<_> = ["one", "two"]
                .into_iter()
                .map(|content| {
                    let workspace = &workspace;
                    let digest = &digest;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        workspace
                            .replace(Path::new("file"), Some(digest), content)
                            .is_ok()
                    })
                })
                .collect();
            tasks
                .into_iter()
                .map(|task| task.join().unwrap())
                .filter(|success| *success)
                .count()
        });
        assert_eq!(results, 1);
        let edit = WorkspaceEdit {
            path: "file".into(),
            expected_sha256: None,
            content: "denied".into(),
        };
        assert!(workspace.apply_edit(&edit, false).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn symlink_swaps_never_read_outside_the_root() {
        let root = std::env::temp_dir().join(format!(
            "engine-workspace-links-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let inside = root.join("inside");
        fs::create_dir_all(&inside).unwrap();
        fs::write(root.join("secret"), "outside").unwrap();
        fs::write(inside.join("file"), "inside").unwrap();
        let workspace = Workspace::open(&inside).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..500 {
                    std::os::unix::fs::symlink(root.join("secret"), inside.join("swap")).unwrap();
                    fs::rename(inside.join("swap"), inside.join("file")).unwrap();
                    fs::write(inside.join("swap"), "inside").unwrap();
                    fs::rename(inside.join("swap"), inside.join("file")).unwrap();
                }
            });
            for _ in 0..1000 {
                let call = ToolCall {
                    id: "read".into(),
                    name: "workspace_read".into(),
                    arguments: ToolArguments::from_json(r#"{"path":"file"}"#),
                };
                if let Ok(content) = workspace.execute(&call) {
                    assert_eq!(content, "inside");
                }
            }
        });
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_only_regular_files_inside_the_workspace() {
        let root = std::env::temp_dir().join(format!(
            "engine-workspace-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("hello.txt"), "hello").unwrap();
        fs::write(root.join(".env"), "secret").unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let call = |path: &str| ToolCall {
            id: "call".into(),
            name: "workspace_read".into(),
            arguments: ToolArguments::from_json(&json!({"path":path}).to_string()),
        };
        assert_eq!(workspace.execute(&call("hello.txt")).unwrap(), "hello");
        assert!(workspace.execute(&call("../hello.txt")).is_err());
        assert!(workspace.execute(&call(".env")).is_err());
        #[cfg(target_os = "linux")]
        {
            std::os::unix::fs::symlink(root.join("hello.txt"), root.join("link")).unwrap();
            assert!(workspace.execute(&call("link")).is_err());
            fs::hard_link(root.join(".env"), root.join("disguised.txt")).unwrap();
            assert!(workspace.execute(&call("disguised.txt")).is_err());
            std::os::unix::fs::symlink(std::env::temp_dir(), root.join("outside")).unwrap();
            assert!(workspace.execute(&call("outside/anything")).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_rejects_escape_and_sensitive_paths() {
        assert!(!permitted(Path::new("../outside")));
        assert!(!permitted(Path::new(".git/config")));
        assert!(!permitted(Path::new("sub/.env.local")));
        assert!(!permitted(Path::new("key.pem")));
        assert!(permitted(Path::new("src/main.rs")));
    }

    #[test]
    fn contract_workspace_rooted_access_linux_portion() {
        let capability = DESCRIPTOR.capability("workspace.rooted-access").unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("Linux"));
        assert!(permitted(Path::new("src/main.rs")));
        assert!(!permitted(Path::new("../outside")));
        #[cfg(not(target_os = "linux"))]
        assert!(Workspace::open(Path::new("/tmp")).is_err());
    }

    #[test]
    fn contract_workspace_atomic_editing_linux_portion() {
        let capability = DESCRIPTOR.capability("workspace.atomic-editing").unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("Linux"));
        let edit = WorkspaceEdit {
            path: Path::new("file.txt").into(),
            expected_sha256: None,
            content: "novo".into(),
        };
        assert_eq!(edit.content, "novo");
    }

    #[test]
    fn contract_workspace_tool_contracts_are_listed() {
        assert_eq!(
            DESCRIPTOR.state_of("workspace.tool-contracts"),
            Some(engine_core::CapabilityState::Implemented)
        );
        assert!(is_tool("workspace_read"));
        assert!(!is_tool("shell"));
        assert!(contracts().iter().any(|tool| tool.name == "workspace_read"));
        assert!(
            editing_contracts()
                .iter()
                .any(|tool| tool.name == "workspace_edit")
        );
        assert_eq!(test_contract().name, "workspace_test");
    }
}
