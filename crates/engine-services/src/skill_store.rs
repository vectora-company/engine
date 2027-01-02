//! Durable, scoped skill installations and immutable run snapshots.
use crate::skills::{SkillError, SkillPackage, SkillRegistry};
use engine_core::{Capability, ModuleDescriptor};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};
use thiserror::Error;

/// Descritor do módulo `skill_store` no registro da Engine.
///
/// `crate_name` é `engine-services`, a crate dona do módulo; a
/// fachada `vectora-engine` apenas reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `skill_store.durable-installations`: `SqliteSkillStore::install, list, remove`; teste `rejects_untrusted_sources_and_invalid_packages_atomically`.
/// - `skill_store.run-snapshots`: `SqliteSkillStore::snapshot, replay`; teste `snapshots_survive_updates_removal_and_reopen`.
/// - `skill_store.library-activation`: `SqliteSkillStore::activate_library_skill`; teste `library_activation_requires_trust_and_verified_content`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "skill_store",
    crate_name: Some("engine-services"),
    capabilities: &[
        Capability::implemented("skill_store.durable-installations", 1),
        Capability::implemented("skill_store.run-snapshots", 1),
        Capability::implemented("skill_store.library-activation", 1),
    ],
};

const SNAPSHOT_VERSION: u16 = 1;

/// Provenance is supplied by the host after verifying the installation source.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillOrigin {
    pub source: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledSkill {
    pub package: SkillPackage,
    pub origin: SkillOrigin,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillSnapshot {
    pub version: u16,
    pub scope: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<Vec<String>>,
    /// Dependency order is preserved, including the exact package contents.
    pub packages: Vec<InstalledSkill>,
    pub digest: String,
}

impl SkillSnapshot {
    /// Instructions in dependency order, reproduced from the captured package contents.
    pub fn messages(&self) -> Vec<engine_chat::chat::Message> {
        self.packages
            .iter()
            .map(|entry| {
                engine_chat::chat::Message::text(
                    engine_chat::chat::MessageRole::System,
                    entry.package.instructions.clone(),
                )
            })
            .collect()
    }
    fn digest(&self) -> Result<String, SkillStoreError> {
        let mut copy = self.clone();
        copy.digest.clear();
        Ok(blake3::hash(&serde_json::to_vec(&copy)?)
            .to_hex()
            .to_string())
    }

    pub fn validate(&self, scope: &str, run_id: &str) -> Result<(), SkillStoreError> {
        if self.version != SNAPSHOT_VERSION
            || self.scope != scope
            || self.run_id != run_id
            || self.digest != self.digest()?
        {
            return Err(SkillStoreError::Invalid);
        }
        let mut registry = SkillRegistry::default();
        registry.install(
            scope,
            self.packages.iter().map(|p| p.package.clone()).collect(),
        )?;
        for entry in &self.packages {
            validate_origin(&entry.origin)?;
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum SkillStoreError {
    #[error("invalid skill store input or snapshot")]
    Invalid,
    #[error("installation source is not trusted")]
    Untrusted,
    #[error("run snapshot already exists with different contents")]
    Conflict,
    #[error("skill database error")]
    Database(#[from] rusqlite::Error),
    #[error("invalid stored JSON")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Skill(#[from] SkillError),
}

fn valid_id(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

fn validate_origin(origin: &SkillOrigin) -> Result<(), SkillStoreError> {
    if !valid_id(&origin.source) || !valid_id(&origin.revision) {
        return Err(SkillStoreError::Invalid);
    }
    Ok(())
}

/// A dedicated database shared by Engine hosts. Install and snapshot operations
/// use SQLite write transactions to serialize competing writers.
pub struct SqliteSkillStore {
    connection: Connection,
    trusted_sources: BTreeSet<String>,
    trusted_signers: BTreeMap<String, String>,
}

impl SqliteSkillStore {
    pub fn open(path: &Path, trusted_sources: BTreeSet<String>) -> Result<Self, SkillStoreError> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS engine_skill_installations (
                scope TEXT NOT NULL, name TEXT NOT NULL, payload TEXT NOT NULL,
                PRIMARY KEY(scope, name));
             CREATE TABLE IF NOT EXISTS engine_skill_snapshots (
                scope TEXT NOT NULL, run_id TEXT NOT NULL, payload TEXT NOT NULL,
                PRIMARY KEY(scope, run_id));",
        )?;
        Ok(Self {
            connection,
            trusted_sources,
            trusted_signers: BTreeMap::new(),
        })
    }

    /// Pin Ed25519 public keys (base64url without padding) by source.
    /// Sources without a key are assertions made by the authenticated host.
    pub fn with_trusted_signers(mut self, signers: BTreeMap<String, String>) -> Self {
        self.trusted_signers = signers;
        self
    }

    /// Canonical bytes signed by a publisher. The package digest covers its
    /// instructions, version, kind and dependencies.
    pub fn attestation_payload(entry: &InstalledSkill) -> Result<Vec<u8>, SkillStoreError> {
        Ok(serde_json::to_vec(&(
            "vectora.skill.origin.v1",
            &entry.origin.source,
            &entry.origin.revision,
            entry.package.content_digest(),
        ))?)
    }

    fn verify_origin(
        sources: &BTreeSet<String>,
        signers: &BTreeMap<String, String>,
        entry: &InstalledSkill,
    ) -> Result<(), SkillStoreError> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        validate_origin(&entry.origin)?;
        entry.package.validate()?;
        if !sources.contains(&entry.origin.source) {
            return Err(SkillStoreError::Untrusted);
        }
        if let Some(key) = signers.get(&entry.origin.source) {
            let key = URL_SAFE_NO_PAD
                .decode(key)
                .map_err(|_| SkillStoreError::Untrusted)?;
            let sig = URL_SAFE_NO_PAD
                .decode(
                    entry
                        .origin
                        .signature
                        .as_deref()
                        .ok_or(SkillStoreError::Untrusted)?,
                )
                .map_err(|_| SkillStoreError::Untrusted)?;
            ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
                .verify(&Self::attestation_payload(entry)?, &sig)
                .map_err(|_| SkillStoreError::Untrusted)?;
        } else if entry.origin.signature.is_some() {
            return Err(SkillStoreError::Untrusted);
        }
        Ok(())
    }

    fn entries(
        connection: &Connection,
        scope: &str,
    ) -> Result<BTreeMap<String, InstalledSkill>, SkillStoreError> {
        if !valid_id(scope) {
            return Err(SkillStoreError::Invalid);
        }
        let mut statement = connection.prepare(
            "SELECT name, payload FROM engine_skill_installations WHERE scope=?1 ORDER BY name",
        )?;
        let rows = statement.query_map([scope], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut entries = BTreeMap::new();
        for row in rows {
            let (name, payload) = row?;
            let entry: InstalledSkill = serde_json::from_str(&payload)?;
            entry.package.validate()?;
            validate_origin(&entry.origin)?;
            if name != entry.package.name {
                return Err(SkillStoreError::Invalid);
            }
            entries.insert(name, entry);
        }
        Ok(entries)
    }

    pub fn list(&self, scope: &str) -> Result<Vec<InstalledSkill>, SkillStoreError> {
        Ok(Self::entries(&self.connection, scope)?
            .into_values()
            .collect())
    }

    /// Trust is checked independently of package integrity.
    pub fn install(
        &mut self,
        scope: &str,
        entries: Vec<InstalledSkill>,
    ) -> Result<(), SkillStoreError> {
        for entry in &entries {
            Self::verify_origin(&self.trusted_sources, &self.trusted_signers, entry)?;
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = Self::entries(&tx, scope)?;
        let mut registry = SkillRegistry::default();
        registry.install(scope, current.into_values().map(|e| e.package).collect())?;
        registry.install(scope, entries.iter().map(|e| e.package.clone()).collect())?;
        for entry in entries {
            tx.execute(
                "INSERT INTO engine_skill_installations(scope,name,payload) VALUES(?1,?2,?3)
                ON CONFLICT(scope,name) DO UPDATE SET payload=excluded.payload",
                params![scope, entry.package.name, serde_json::to_string(&entry)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Activate a verified Library skill as instructions. The host explicitly chooses
    /// the trusted source and scope. Remote versions that are not semver receive
    /// a reproducible local version derived from the artifact digest.
    pub fn activate_library_skill(
        &mut self,
        scope: &str,
        source: &str,
        library: &crate::services::LibraryStore,
        artifact_scope: &str,
        entry: &crate::services::LibraryEntry,
        version: &crate::services::LibraryVersion,
    ) -> Result<InstalledSkill, SkillStoreError> {
        if entry.kind != crate::services::LibraryKind::Skills {
            return Err(SkillStoreError::Invalid);
        }
        let bytes = library
            .artifact(artifact_scope, entry, version)
            .map_err(|_| SkillStoreError::Invalid)?;
        use sha2::{Digest, Sha256};
        let actual = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if !version
            .checksum
            .as_deref()
            .is_some_and(|expected| expected.eq_ignore_ascii_case(&actual))
        {
            return Err(SkillStoreError::Invalid);
        }
        let instructions = String::from_utf8(bytes).map_err(|_| SkillStoreError::Invalid)?;
        // Library slugs may contain paths. Derive a stable, collision-resistant
        // registry name without interpreting the slug as a filesystem path.
        let digest = blake3::hash(entry.id.as_bytes()).to_hex().to_string();
        let name = format!("library-{}", &digest[..24]);
        let revision = version
            .checksum
            .as_deref()
            .ok_or(SkillStoreError::Invalid)?;
        let package_version = if semver::Version::parse(&version.version).is_ok() {
            version.version.clone()
        } else {
            format!("0.0.0+sha256.{}", revision.to_ascii_lowercase())
        };
        let mut package = crate::skills::SkillPackage {
            contract_version: crate::skills::SKILL_CONTRACT_VERSION,
            name,
            description: None,
            version: package_version,
            kind: crate::skills::PackageKind::Skill,
            instructions,
            dependencies: Default::default(),
            integrity: String::new(),
        };
        package.integrity = package.content_digest();
        let installed = InstalledSkill {
            package,
            origin: SkillOrigin {
                source: source.into(),
                revision: revision.into(),
                signature: None,
            },
        };
        self.install(scope, vec![installed.clone()])?;
        Ok(installed)
    }

    pub fn remove(&mut self, scope: &str, name: &str) -> Result<(), SkillStoreError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut registry = SkillRegistry::default();
        registry.install(
            scope,
            Self::entries(&tx, scope)?
                .into_values()
                .map(|e| e.package)
                .collect(),
        )?;
        registry.remove(scope, name)?;
        tx.execute(
            "DELETE FROM engine_skill_installations WHERE scope=?1 AND name=?2",
            params![scope, name],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Capture once per run. Repeating the same snapshot is idempotent.
    pub fn snapshot(
        &mut self,
        scope: &str,
        run_id: &str,
        selected: &[String],
    ) -> Result<SkillSnapshot, SkillStoreError> {
        if !valid_id(run_id) {
            return Err(SkillStoreError::Invalid);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Retry the original selection against the captured contents, even if
        // installations have since changed or been removed.
        use rusqlite::OptionalExtension;
        let existing: Option<String> = tx
            .query_row(
                "SELECT payload FROM engine_skill_snapshots WHERE scope=?1 AND run_id=?2",
                params![scope, run_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(payload) = existing {
            let snapshot: SkillSnapshot = serde_json::from_str(&payload)?;
            snapshot.validate(scope, run_id)?;
            if snapshot.selected.as_deref() == Some(selected) {
                return Ok(snapshot);
            }
            return Err(SkillStoreError::Conflict);
        }
        let entries = Self::entries(&tx, scope)?;
        let mut registry = SkillRegistry::default();
        registry.install(scope, entries.values().map(|e| e.package.clone()).collect())?;
        let packages = if selected.is_empty() {
            Vec::new()
        } else {
            registry.context(scope, selected)?
        }
        .into_iter()
        .map(|p| {
            entries
                .get(&p.name)
                .cloned()
                .ok_or(SkillStoreError::Invalid)
        })
        .collect::<Result<Vec<_>, _>>()?;
        for entry in &packages {
            Self::verify_origin(&self.trusted_sources, &self.trusted_signers, entry)?;
        }
        let mut snapshot = SkillSnapshot {
            version: SNAPSHOT_VERSION,
            scope: scope.into(),
            run_id: run_id.into(),
            selected: Some(selected.to_vec()),
            packages,
            digest: String::new(),
        };
        snapshot.digest = snapshot.digest()?;
        let payload = serde_json::to_string(&snapshot)?;
        tx.execute(
            "INSERT INTO engine_skill_snapshots(scope,run_id,payload) VALUES(?1,?2,?3)",
            params![scope, run_id, payload],
        )?;
        tx.commit()?;
        Ok(snapshot)
    }

    pub fn replay(&self, scope: &str, run_id: &str) -> Result<SkillSnapshot, SkillStoreError> {
        if !valid_id(scope) || !valid_id(run_id) {
            return Err(SkillStoreError::Invalid);
        }
        let payload: String = self.connection.query_row(
            "SELECT payload FROM engine_skill_snapshots WHERE scope=?1 AND run_id=?2",
            params![scope, run_id],
            |r| r.get(0),
        )?;
        let snapshot: SkillSnapshot = serde_json::from_str(&payload)?;
        snapshot.validate(scope, run_id)?;
        Ok(snapshot)
    }

    pub fn find_snapshot(
        &self,
        scope: &str,
        run_id: &str,
    ) -> Result<Option<SkillSnapshot>, SkillStoreError> {
        match self.replay(scope, run_id) {
            Ok(snapshot) => Ok(Some(snapshot)),
            Err(SkillStoreError::Database(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::{PackageKind, SKILL_CONTRACT_VERSION};

    fn entry(name: &str, text: &str) -> InstalledSkill {
        let mut package = SkillPackage {
            contract_version: SKILL_CONTRACT_VERSION,
            name: name.into(),
            description: None,
            version: "1.0.0".into(),
            kind: PackageKind::Skill,
            instructions: text.into(),
            dependencies: BTreeMap::new(),
            integrity: String::new(),
        };
        package.integrity = package.content_digest();
        InstalledSkill {
            package,
            origin: SkillOrigin {
                source: "local".into(),
                revision: "r1".into(),
                signature: None,
            },
        }
    }

    #[test]
    fn library_activation_requires_trust_and_verified_content() {
        use crate::services::{LibraryEntry, LibraryKind, LibraryStore, LibraryVersion};
        use sha2::{Digest, Sha256};
        let root =
            std::env::temp_dir().join(format!("engine-library-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let library = LibraryStore::new(root.join("library")).unwrap();
        let entry: LibraryEntry = serde_json::from_value(serde_json::json!({
            "id":"id", "kind":"skills", "slug":"org/review", "name":"Review",
            "description":"", "origin":"github", "verified":true, "vectora_verified":false
        }))
        .unwrap();
        assert_eq!(entry.kind, LibraryKind::Skills);
        let bytes = b"# Review\nReview changes carefully.";
        let version = LibraryVersion {
            id: "v1".into(),
            version: "commit-sha".into(),
            size_bytes: Some(bytes.len() as u64),
            checksum: Some(
                Sha256::digest(bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            ),
            status: "ready".into(),
        };
        library.install("account", &entry, &version, bytes).unwrap();
        let mut store = SqliteSkillStore::open(
            &root.join("skills.sqlite"),
            BTreeSet::from(["services:account".into()]),
        )
        .unwrap();
        assert!(matches!(
            store.activate_library_skill(
                "scope",
                "untrusted",
                &library,
                "account",
                &entry,
                &version
            ),
            Err(SkillStoreError::Untrusted)
        ));
        let installed = store
            .activate_library_skill(
                "scope",
                "services:account",
                &library,
                "account",
                &entry,
                &version,
            )
            .unwrap();
        assert_eq!(installed.package.instructions.as_bytes(), bytes);
        assert_eq!(store.list("scope").unwrap().len(), 1);
        assert!(store.list("other").unwrap().is_empty());
        let mut forged = version.clone();
        forged.checksum = Some("0".repeat(64));
        assert!(
            store
                .activate_library_skill(
                    "scope",
                    "services:account",
                    &library,
                    "account",
                    &entry,
                    &forged
                )
                .is_err()
        );
        drop(store);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn signed_origin_authenticates_content_and_scope_independently_of_digest() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use ring::signature::KeyPair;
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let key = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public = URL_SAFE_NO_PAD.encode(key.public_key().as_ref());
        let mut store =
            SqliteSkillStore::open(Path::new(":memory:"), BTreeSet::from(["local".into()]))
                .unwrap()
                .with_trusted_signers(BTreeMap::from([("local".into(), public)]));
        let mut signed = entry("review", "original");
        assert!(matches!(
            store.install("a", vec![signed.clone()]),
            Err(SkillStoreError::Untrusted)
        ));
        signed.origin.signature = Some(
            URL_SAFE_NO_PAD.encode(
                key.sign(&SqliteSkillStore::attestation_payload(&signed).unwrap())
                    .as_ref(),
            ),
        );
        store.install("a", vec![signed.clone()]).unwrap();
        let mut tampered = signed.clone();
        tampered.package.instructions = "changed".into();
        tampered.package.integrity = tampered.package.content_digest();
        assert!(matches!(
            store.install("a", vec![tampered]),
            Err(SkillStoreError::Untrusted)
        ));
        signed.origin.revision = "different".into();
        assert!(matches!(
            store.install("b", vec![signed]),
            Err(SkillStoreError::Untrusted)
        ));
        assert!(store.list("b").unwrap().is_empty());
        assert!(store.snapshot("a", "run", &["review".into()]).is_ok());
    }

    #[test]
    fn snapshots_survive_updates_removal_and_reopen() {
        let path =
            std::env::temp_dir().join(format!("engine-skills-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let sources = BTreeSet::from(["local".into()]);
        let original = {
            let mut store = SqliteSkillStore::open(&path, sources.clone()).unwrap();
            store
                .install("a", vec![entry("review", "original")])
                .unwrap();
            let snapshot = store.snapshot("a", "run", &["review".into()]).unwrap();
            store
                .install("a", vec![entry("review", "updated")])
                .unwrap();
            assert_eq!(
                store.snapshot("a", "run", &["review".into()]).unwrap(),
                snapshot
            );
            assert!(matches!(
                store.snapshot("a", "run", &["other".into()]),
                Err(SkillStoreError::Conflict)
            ));
            store.remove("a", "review").unwrap();
            assert_eq!(
                store.snapshot("a", "run", &["review".into()]).unwrap(),
                snapshot
            );
            snapshot
        };
        let store = SqliteSkillStore::open(&path, sources).unwrap();
        assert_eq!(store.replay("a", "run").unwrap(), original);
        assert!(store.replay("b", "run").is_err());
        let mut tampered = original;
        tampered.packages[0]
            .package
            .instructions
            .push_str(" altered");
        assert!(tampered.validate("a", "run").is_err());
        drop(store);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_untrusted_sources_and_invalid_packages_atomically() {
        let mut store =
            SqliteSkillStore::open(Path::new(":memory:"), BTreeSet::from(["local".into()]))
                .unwrap();
        let mut untrusted = entry("bad", "text");
        untrusted.origin.source = "unknown".into();
        assert!(matches!(
            store.install("a", vec![entry("ok", "text"), untrusted]),
            Err(SkillStoreError::Untrusted)
        ));
        assert!(store.list("a").unwrap().is_empty());
        let mut bad = entry("bad", "text");
        bad.package.instructions = "tampered".into();
        assert!(store.install("a", vec![entry("ok", "text"), bad]).is_err());
        assert!(store.list("a").unwrap().is_empty());
    }
}
