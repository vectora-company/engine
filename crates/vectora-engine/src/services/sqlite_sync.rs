//! Durable local resource storage for synchronization. The host explicitly
//! imports or activates resources from this store in its runtime registries.
use super::{LocalSyncStore, ResourceKey, ResourceKind, ServicesError, SyncBase};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub struct SqliteSyncStore {
    db: Connection,
    scope: String,
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn kind(kind: ResourceKind) -> &'static str {
    kind.path()
}
fn parse_kind(value: &str) -> Result<ResourceKind, ServicesError> {
    match value {
        "skills" => Ok(ResourceKind::Skills),
        "mcp" => Ok(ResourceKind::Mcp),
        "memory-buckets" => Ok(ResourceKind::MemoryBuckets),
        _ => Err(ServicesError::Invalid),
    }
}
fn storage_error(_: rusqlite::Error) -> ServicesError {
    ServicesError::Transport
}

impl SqliteSyncStore {
    /// Use a private host-controlled directory. Credentials are excluded from
    /// this store and must use the host's protected credential store.
    pub fn open(path: &Path, scope: &str) -> Result<Self, ServicesError> {
        if scope.trim().is_empty() || scope.len() > 256 || scope.chars().any(char::is_control) {
            return Err(ServicesError::Invalid);
        }
        let db = Connection::open(path).map_err(storage_error)?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(storage_error)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_resources (
               scope TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL,
               payload BLOB NOT NULL, digest TEXT NOT NULL, PRIMARY KEY(scope,kind,id));
             CREATE TABLE IF NOT EXISTS sync_bases (
               scope TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL,
               revision INTEGER NOT NULL, digest TEXT, PRIMARY KEY(scope,kind,id));",
        )
        .map_err(storage_error)?;
        Ok(Self {
            db,
            scope: scope.into(),
        })
    }

    fn validate(key: &ResourceKey) -> Result<(), ServicesError> {
        if key.kind == ResourceKind::Credentials || !super::resource_sync::valid_id(&key.id) {
            return Err(ServicesError::Invalid);
        }
        Ok(())
    }
}

impl LocalSyncStore for SqliteSyncStore {
    fn snapshot(&self) -> Result<BTreeMap<ResourceKey, String>, ServicesError> {
        let mut statement = self
            .db
            .prepare("SELECT kind,id,digest FROM sync_resources WHERE scope=?")
            .map_err(storage_error)?;
        let rows = statement
            .query_map([&self.scope], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(storage_error)?;
        let mut result = BTreeMap::new();
        for row in rows {
            let (kind, id, hash) = row.map_err(storage_error)?;
            result.insert(
                ResourceKey {
                    kind: parse_kind(&kind)?,
                    id,
                },
                hash,
            );
        }
        Ok(result)
    }
    fn bases(&self) -> Result<BTreeMap<ResourceKey, SyncBase>, ServicesError> {
        let mut statement = self
            .db
            .prepare("SELECT kind,id,revision,digest FROM sync_bases WHERE scope=?")
            .map_err(storage_error)?;
        let rows = statement
            .query_map([&self.scope], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(storage_error)?;
        let mut result = BTreeMap::new();
        for row in rows {
            let (kind, id, revision, digest) = row.map_err(storage_error)?;
            let revision = u64::try_from(revision).map_err(|_| ServicesError::Response)?;
            result.insert(
                ResourceKey {
                    kind: parse_kind(&kind)?,
                    id,
                },
                SyncBase { revision, digest },
            );
        }
        Ok(result)
    }
    fn read(&self, key: &ResourceKey) -> Result<Option<Vec<u8>>, ServicesError> {
        Self::validate(key)?;
        self.db
            .query_row(
                "SELECT payload FROM sync_resources WHERE scope=? AND kind=? AND id=?",
                params![self.scope, kind(key.kind), key.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage_error)
    }
    fn compare_and_set(
        &mut self,
        key: &ResourceKey,
        expected: Option<&str>,
        value: Option<&[u8]>,
    ) -> Result<bool, ServicesError> {
        Self::validate(key)?;
        if value.is_some_and(|v| v.is_empty() || v.len() > 8 * 1024 * 1024) {
            return Err(ServicesError::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        let current: Option<String> = tx
            .query_row(
                "SELECT digest FROM sync_resources WHERE scope=? AND kind=? AND id=?",
                params![self.scope, kind(key.kind), key.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage_error)?;
        if current.as_deref() != expected {
            return Ok(false);
        }
        match value {
            Some(bytes) => {
                tx.execute("INSERT INTO sync_resources(scope,kind,id,payload,digest) VALUES(?,?,?,?,?)
                    ON CONFLICT(scope,kind,id) DO UPDATE SET payload=excluded.payload,digest=excluded.digest",
                    params![self.scope,kind(key.kind),key.id,bytes,digest(bytes)]).map_err(storage_error)?;
            }
            None => {
                tx.execute(
                    "DELETE FROM sync_resources WHERE scope=? AND kind=? AND id=?",
                    params![self.scope, kind(key.kind), key.id],
                )
                .map_err(storage_error)?;
            }
        }
        tx.commit().map_err(storage_error)?;
        Ok(true)
    }
    fn save_base(&mut self, key: &ResourceKey, base: &SyncBase) -> Result<(), ServicesError> {
        Self::validate(key)?;
        if base.revision == 0 || base.revision > i64::MAX as u64 {
            return Err(ServicesError::Invalid);
        }
        let changed = self.db.execute(
            "INSERT INTO sync_bases(scope,kind,id,revision,digest) VALUES(?,?,?,?,?)
             ON CONFLICT(scope,kind,id) DO UPDATE SET revision=excluded.revision,digest=excluded.digest
             WHERE excluded.revision >= sync_bases.revision",
            params![self.scope,kind(key.kind),key.id,base.revision as i64,base.digest]).map_err(storage_error)?;
        if changed != 1 {
            return Err(ServicesError::Invalid);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scopes_and_compare_and_set_survive_reopen() {
        let mut store = SqliteSyncStore::open(Path::new(":memory:"), "account:a").unwrap();
        let key = ResourceKey {
            kind: ResourceKind::Skills,
            id: "skill".into(),
        };
        assert!(store.compare_and_set(&key, None, Some(b"first")).unwrap());
        assert!(!store.compare_and_set(&key, None, Some(b"second")).unwrap());
        assert!(
            store
                .compare_and_set(&key, Some(&digest(b"first")), Some(b"second"))
                .unwrap()
        );
        store
            .save_base(
                &key,
                &SyncBase {
                    revision: 2,
                    digest: Some(digest(b"second")),
                },
            )
            .unwrap();
        assert!(
            store
                .save_base(
                    &key,
                    &SyncBase {
                        revision: 1,
                        digest: None
                    }
                )
                .is_err()
        );
        store.scope = "account:b".into();
        assert!(store.read(&key).unwrap().is_none());
        assert!(store.bases().unwrap().is_empty());
    }
}
