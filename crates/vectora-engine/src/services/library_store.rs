//! Immutable, scoped cache of verified Library artifacts. The host chooses a
//! private directory and explicitly activates resources through its registries.
use super::{LibraryEntry, LibraryVersion, ServicesError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 25 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstalledArtifact {
    pub scope: String,
    pub entry: LibraryEntry,
    pub version: LibraryVersion,
}

pub struct LibraryStore {
    root: PathBuf,
}

fn hash(value: &[u8]) -> String {
    Sha256::digest(value)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
impl LibraryStore {
    /// The root must be private to the host and shared only with trusted writers.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, ServicesError> {
        fs::create_dir_all(root.as_ref()).map_err(|_| ServicesError::Transport)?;
        Ok(Self {
            root: root.as_ref().to_owned(),
        })
    }
    fn scope_dir(&self, scope: &str) -> Result<PathBuf, ServicesError> {
        if scope.trim().is_empty() || scope.len() > 256 || scope.chars().any(char::is_control) {
            return Err(ServicesError::Invalid);
        }
        Ok(self.root.join(hash(scope.as_bytes())))
    }
    /// Publish a verified artifact without executing installation commands.
    pub fn install(
        &self,
        scope: &str,
        entry: &LibraryEntry,
        version: &LibraryVersion,
        bytes: &[u8],
    ) -> Result<InstalledArtifact, ServicesError> {
        let expected = version
            .checksum
            .as_deref()
            .ok_or(ServicesError::Checksum)?
            .to_ascii_lowercase();
        if entry.id.is_empty()
            || version.id.is_empty()
            || version.version.is_empty()
            || version.status != "ready"
            || !valid_digest(&expected)
            || bytes.len() > MAX_BYTES
            || version
                .size_bytes
                .is_some_and(|size| size != bytes.len() as u64)
            || hash(bytes) != expected
        {
            return Err(ServicesError::Checksum);
        }
        let dir = self.scope_dir(scope)?;
        fs::create_dir_all(&dir).map_err(|_| ServicesError::Transport)?;
        let key = hash(
            &serde_json::to_vec(&(entry.kind, &entry.id, &version.id))
                .map_err(|_| ServicesError::Invalid)?,
        );
        let destination = dir.join(key);
        let artifact = InstalledArtifact {
            scope: scope.into(),
            entry: entry.clone(),
            version: version.clone(),
        };
        if destination.exists() {
            let current = self.read(scope, &destination)?;
            if current
                .version
                .checksum
                .as_deref()
                .map(str::to_ascii_lowercase)
                != Some(expected)
            {
                return Err(ServicesError::Checksum);
            }
            return Ok(current);
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| ServicesError::Transport)?;
        let partial = dir.join(format!(".partial-{}", hash(&random)));
        fs::create_dir(&partial).map_err(|_| ServicesError::Transport)?;
        let result = (|| {
            for (name, data) in [
                ("artifact", bytes.to_vec()),
                (
                    "manifest.json",
                    serde_json::to_vec(&artifact).map_err(|_| ServicesError::Invalid)?,
                ),
            ] {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(partial.join(name))
                    .map_err(|_| ServicesError::Transport)?;
                file.write_all(&data)
                    .and_then(|_| file.sync_all())
                    .map_err(|_| ServicesError::Transport)?;
            }
            fs::rename(&partial, &destination).map_err(|_| ServicesError::Transport)?;
            Ok(artifact)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&partial);
        }
        result
    }
    fn read(&self, scope: &str, path: &Path) -> Result<InstalledArtifact, ServicesError> {
        let manifest =
            fs::read(path.join("manifest.json")).map_err(|_| ServicesError::Transport)?;
        let artifact: InstalledArtifact =
            serde_json::from_slice(&manifest).map_err(|_| ServicesError::Response)?;
        if artifact.scope != scope {
            return Err(ServicesError::Invalid);
        }
        let bytes = fs::read(path.join("artifact")).map_err(|_| ServicesError::Transport)?;
        if bytes.len() > MAX_BYTES
            || artifact
                .version
                .checksum
                .as_deref()
                .map(str::to_ascii_lowercase)
                != Some(hash(&bytes))
        {
            return Err(ServicesError::Checksum);
        }
        Ok(artifact)
    }
    pub fn list(&self, scope: &str) -> Result<Vec<InstalledArtifact>, ServicesError> {
        let dir = self.scope_dir(scope)?;
        if !dir.exists() {
            return Ok(vec![]);
        }
        let mut artifacts = Vec::new();
        for item in fs::read_dir(dir).map_err(|_| ServicesError::Transport)? {
            let item = item.map_err(|_| ServicesError::Transport)?;
            if item
                .file_type()
                .map_err(|_| ServicesError::Transport)?
                .is_dir()
                && !item.file_name().to_string_lossy().starts_with('.')
            {
                artifacts.push(self.read(scope, &item.path())?);
            }
        }
        Ok(artifacts)
    }

    /// Read a verified artifact for an explicit host-side import.
    pub fn artifact(
        &self,
        scope: &str,
        entry: &LibraryEntry,
        version: &LibraryVersion,
    ) -> Result<Vec<u8>, ServicesError> {
        let key = hash(
            &serde_json::to_vec(&(entry.kind, &entry.id, &version.id))
                .map_err(|_| ServicesError::Invalid)?,
        );
        let path = self.scope_dir(scope)?.join(key);
        self.read(scope, &path)?;
        fs::read(path.join("artifact")).map_err(|_| ServicesError::Transport)
    }

    pub fn remove(
        &self,
        scope: &str,
        entry: &LibraryEntry,
        version: &LibraryVersion,
    ) -> Result<(), ServicesError> {
        let key = hash(
            &serde_json::to_vec(&(entry.kind, &entry.id, &version.id))
                .map_err(|_| ServicesError::Invalid)?,
        );
        let path = self.scope_dir(scope)?.join(key);
        self.read(scope, &path)?;
        fs::remove_dir_all(path).map_err(|_| ServicesError::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::LibraryKind;
    #[test]
    fn verifies_scope_checksum_and_removal() {
        let root = std::env::temp_dir().join(format!(
            "engine-library-test-{}",
            hash(&{
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).unwrap();
                bytes
            })
        ));
        let store = LibraryStore::new(&root).unwrap();
        let entry: LibraryEntry = serde_json::from_value(serde_json::json!({
            "id":"entry", "kind":"skills", "slug":"example", "name":"Example",
            "description":"", "origin":"official", "version":"1.0.0",
            "verified":true, "vectora_verified":true
        }))
        .unwrap();
        assert_eq!(entry.kind, LibraryKind::Skills);
        let version = LibraryVersion {
            id: "version".into(),
            version: "1.0.0".into(),
            size_bytes: Some(4),
            checksum: Some(hash(b"data")),
            status: "ready".into(),
        };
        assert!(
            store
                .install("account:a", &entry, &version, b"bad")
                .is_err()
        );
        store
            .install("account:a", &entry, &version, b"data")
            .unwrap();
        assert!(store.list("account:b").unwrap().is_empty());
        assert_eq!(
            store.artifact("account:a", &entry, &version).unwrap(),
            b"data"
        );
        store.remove("account:a", &entry, &version).unwrap();
        assert!(store.list("account:a").unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
