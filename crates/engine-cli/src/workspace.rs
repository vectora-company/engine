//! Opt-in, read-only workspace tools.
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

use serde_json::{Value, json};
use vectora_engine::{
    chat::{ToolArguments, ToolCall},
    harness::{TOOL_CONTRACT_VERSION, ToolContract, ToolEffect, ToolIdempotency},
};

const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_ENTRIES: usize = 200;

pub(crate) struct Workspace(PathBuf);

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
    pub(crate) fn open(path: &Path) -> Result<Self, &'static str> {
        let root = path.canonicalize().map_err(|_| "workspace unavailable")?;
        if !root.is_dir() {
            return Err("workspace must be a directory");
        }
        Ok(Self(root))
    }

    fn resolve(&self, relative: &Path) -> Result<PathBuf, &'static str> {
        if !permitted(relative) {
            return Err("path denied");
        }
        let mut path = self.0.clone();
        for component in relative.components() {
            if let Component::Normal(name) = component {
                path.push(name);
                let metadata = fs::symlink_metadata(&path).map_err(|_| "path unavailable")?;
                if metadata.file_type().is_symlink() {
                    return Err("symbolic links are denied");
                }
            }
        }
        let resolved = path.canonicalize().map_err(|_| "path unavailable")?;
        let local = resolved.strip_prefix(&self.0).map_err(|_| "path denied")?;
        if !permitted(local) {
            return Err("path denied");
        }
        Ok(resolved)
    }

    pub(crate) fn execute(&self, call: &ToolCall) -> Result<String, &'static str> {
        let ToolArguments::Object { value } = &call.arguments else {
            return Err("invalid arguments");
        };
        let relative = value.get("path").and_then(Value::as_str).unwrap_or(".");
        let path = self.resolve(Path::new(relative))?;
        match call.name.as_str() {
            "workspace_read" => {
                if !path.is_file() {
                    return Err("expected a regular file");
                }
                let mut bytes = Vec::new();
                fs::File::open(path)
                    .map_err(|_| "file unavailable")?
                    .take(MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "file unavailable")?;
                if bytes.len() as u64 > MAX_FILE_BYTES {
                    return Err("file exceeds read limit");
                }
                String::from_utf8(bytes).map_err(|_| "file is not UTF-8")
            }
            "workspace_list" => {
                let mut entries = Vec::new();
                for entry in fs::read_dir(path).map_err(|_| "directory unavailable")? {
                    let entry = entry.map_err(|_| "directory unavailable")?;
                    let name = entry.file_name();
                    if !permitted(Path::new(&name)) {
                        continue;
                    }
                    let kind = entry.file_type().map_err(|_| "entry unavailable")?;
                    if kind.is_symlink() {
                        continue;
                    }
                    entries.push(json!({"name":name.to_string_lossy(), "directory":kind.is_dir()}));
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
}

pub(crate) fn is_tool(name: &str) -> bool {
    matches!(name, "workspace_read" | "workspace_list")
}

pub(crate) fn contracts() -> Vec<ToolContract> {
    [
        (
            "workspace_read",
            "Read a UTF-8 file within the workspace.",
            true,
        ),
        (
            "workspace_list",
            "List entries in a workspace directory.",
            false,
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

    #[test]
    fn reads_only_regular_files_inside_the_workspace() {
        let root = std::env::temp_dir().join(format!(
            "engine-cli-workspace-{}-{}",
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
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("hello.txt"), root.join("link")).unwrap();
            assert!(workspace.execute(&call("link")).is_err());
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
}
