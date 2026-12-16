//! Durable, scoped skill installations and immutable run snapshots.
use crate::skills::{SkillError, SkillPackage, SkillRegistry};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};
use thiserror::Error;

const SNAPSHOT_VERSION: u16 = 1;

/// Provenance is supplied by the host after verifying the installation source.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillOrigin {
    pub source: String,
    pub revision: String,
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
    /// Dependency order is preserved, including the exact package contents.
    pub packages: Vec<InstalledSkill>,
    pub digest: String,
}

impl SkillSnapshot {
    /// Instructions in dependency order, reproduced from the captured package contents.
    pub fn messages(&self) -> Vec<crate::chat::Message> {
        self.packages
            .iter()
            .map(|entry| {
                crate::chat::Message::text(
                    crate::chat::MessageRole::System,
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
        })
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
            validate_origin(&entry.origin)?;
            if !self.trusted_sources.contains(&entry.origin.source) {
                return Err(SkillStoreError::Untrusted);
            }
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
        let entries = Self::entries(&tx, scope)?;
        let mut registry = SkillRegistry::default();
        registry.install(scope, entries.values().map(|e| e.package.clone()).collect())?;
        let packages = registry
            .context(scope, selected)?
            .into_iter()
            .map(|p| {
                entries
                    .get(&p.name)
                    .cloned()
                    .ok_or(SkillStoreError::Invalid)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut snapshot = SkillSnapshot {
            version: SNAPSHOT_VERSION,
            scope: scope.into(),
            run_id: run_id.into(),
            packages,
            digest: String::new(),
        };
        snapshot.digest = snapshot.digest()?;
        let payload = serde_json::to_string(&snapshot)?;
        let existing: Option<String> = {
            use rusqlite::OptionalExtension;
            tx.query_row(
                "SELECT payload FROM engine_skill_snapshots WHERE scope=?1 AND run_id=?2",
                params![scope, run_id],
                |r| r.get(0),
            )
            .optional()?
        };
        if let Some(existing) = existing {
            if existing != payload {
                return Err(SkillStoreError::Conflict);
            }
        } else {
            tx.execute(
                "INSERT INTO engine_skill_snapshots(scope,run_id,payload) VALUES(?1,?2,?3)",
                params![scope, run_id, payload],
            )?;
        }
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
            },
        }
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
            assert!(matches!(
                store.snapshot("a", "run", &["review".into()]),
                Err(SkillStoreError::Conflict)
            ));
            store.remove("a", "review").unwrap();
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
