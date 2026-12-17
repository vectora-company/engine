//! Three-way planning for versioned resources. Applying a plan must use the
//! remote revision as a conditional write and recheck local content before writing.
use super::{ResourceKind, ResourceRevision, ServicesError};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ResourceKey {
    pub kind: ResourceKind,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncBase {
    pub revision: u64,
    /// None represents a confirmed remote tombstone.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncAction {
    Unchanged,
    Upload {
        expected_revision: u64,
        local_digest: String,
    },
    DeleteRemote {
        expected_revision: u64,
    },
    Download {
        revision: u64,
        digest: String,
    },
    DeleteLocal {
        revision: u64,
    },
    Conflict,
}

fn digest_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Plan without modifying local or remote resources. Missing remote history
/// after a known revision is treated as a conflict.
pub fn reconcile_resources(
    local: &BTreeMap<ResourceKey, String>,
    base: &BTreeMap<ResourceKey, SyncBase>,
    remote: &[ResourceRevision],
) -> Result<BTreeMap<ResourceKey, SyncAction>, ServicesError> {
    let mut latest = BTreeMap::new();
    for row in remote {
        let kind = match row.kind.as_str() {
            "skills" => ResourceKind::Skills,
            "mcp" => ResourceKind::Mcp,
            "memory-buckets" => ResourceKind::MemoryBuckets,
            "credentials" => ResourceKind::Credentials,
            _ => return Err(ServicesError::Response),
        };
        if !super::resource_sync::valid_id(&row.resource_id)
            || row.revision == 0
            || row.deleted > 1
            || (row.deleted == 0 && !row.digest.as_deref().is_some_and(digest_valid))
            || (row.deleted == 1 && row.digest.is_some())
        {
            return Err(ServicesError::Response);
        }
        let key = ResourceKey {
            kind,
            id: row.resource_id.clone(),
        };
        if latest
            .insert(
                key,
                SyncBase {
                    revision: row.revision,
                    digest: row.digest.clone(),
                },
            )
            .is_some()
        {
            return Err(ServicesError::Response);
        }
    }
    if local.values().any(|d| !digest_valid(d))
        || base
            .values()
            .any(|b| b.revision == 0 || b.digest.as_deref().is_some_and(|d| !digest_valid(d)))
    {
        return Err(ServicesError::Invalid);
    }
    let keys: BTreeSet<_> = local
        .keys()
        .chain(base.keys())
        .chain(latest.keys())
        .cloned()
        .collect();
    let mut actions = BTreeMap::new();
    for key in keys {
        let l = local.get(&key);
        let b = base.get(&key);
        let r = latest.get(&key);
        let action = if b.is_some() && r.is_none() {
            SyncAction::Conflict
        } else if b.zip(r).is_some_and(|(b, r)| {
            r.revision < b.revision || (r.revision == b.revision && r.digest != b.digest)
        }) {
            SyncAction::Conflict
        } else {
            let bd = b.and_then(|b| b.digest.as_ref());
            let rd = r.and_then(|r| r.digest.as_ref());
            let revision = r.map_or(0, |r| r.revision);
            if l == rd {
                SyncAction::Unchanged
            } else if l == bd && r.is_some() {
                match rd {
                    Some(d) => SyncAction::Download {
                        revision,
                        digest: d.clone(),
                    },
                    None => SyncAction::DeleteLocal { revision },
                }
            } else if rd == bd && (b.is_some() || r.is_none()) {
                match l {
                    Some(d) => SyncAction::Upload {
                        expected_revision: revision,
                        local_digest: d.clone(),
                    },
                    None => SyncAction::DeleteRemote {
                        expected_revision: revision,
                    },
                }
            } else if b.is_none() && l.is_none() {
                match rd {
                    Some(d) => SyncAction::Download {
                        revision,
                        digest: d.clone(),
                    },
                    None => SyncAction::Unchanged,
                }
            } else {
                SyncAction::Conflict
            }
        };
        actions.insert(key, action);
    }
    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_conflicts_and_never_deletes_without_a_base() {
        let key = ResourceKey {
            kind: ResourceKind::Skills,
            id: "skill".into(),
        };
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        let remote = vec![ResourceRevision {
            kind: "skills".into(),
            resource_id: "skill".into(),
            revision: 2,
            digest: Some(c),
            size_bytes: 1,
            deleted: 0,
            created_ms: 1,
        }];
        let local = BTreeMap::from([(key.clone(), b)]);
        let base = BTreeMap::from([(
            key.clone(),
            SyncBase {
                revision: 1,
                digest: Some(a),
            },
        )]);
        assert_eq!(
            reconcile_resources(&local, &base, &remote).unwrap()[&key],
            SyncAction::Conflict
        );
        assert!(matches!(
            reconcile_resources(&BTreeMap::new(), &BTreeMap::new(), &remote).unwrap()[&key],
            SyncAction::Download { .. }
        ));
    }
}

/// The host owns local formats and durable sync metadata. Mutations must compare
/// the current digest with `expected` atomically before changing local data.
pub trait LocalSyncStore {
    fn snapshot(&self) -> Result<BTreeMap<ResourceKey, String>, ServicesError>;
    fn bases(&self) -> Result<BTreeMap<ResourceKey, SyncBase>, ServicesError>;
    fn read(&self, key: &ResourceKey) -> Result<Option<Vec<u8>>, ServicesError>;
    fn compare_and_set(
        &mut self,
        key: &ResourceKey,
        expected: Option<&str>,
        value: Option<&[u8]>,
    ) -> Result<bool, ServicesError>;
    fn save_base(&mut self, key: &ResourceKey, base: &SyncBase) -> Result<(), ServicesError>;
}

pub(super) fn hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Default)]
pub struct SyncReport {
    pub applied: Vec<ResourceKey>,
    pub conflicts: Vec<ResourceKey>,
}

/// Execute a single pass. Conflicts are retained for explicit resolution.
/// Each remote write is conditional and each local write uses compare-and-set.
impl super::ServicesClient {
    pub async fn sync_resources(
        &self,
        scope: &str,
        store: &mut impl LocalSyncStore,
        consent: super::CredentialConsent,
    ) -> Result<SyncReport, ServicesError> {
        let local = store.snapshot()?;
        let bases = store.bases()?;
        let remote = self.resource_revisions(scope).await?;
        let actions = reconcile_resources(&local, &bases, &remote)?;
        let mut report = SyncReport::default();
        for (key, action) in actions {
            if key.kind == ResourceKind::Credentials && consent != super::CredentialConsent::Include
            {
                continue;
            }
            let existing = remote
                .iter()
                .find(|r| r.kind == key.kind.path() && r.resource_id == key.id);
            let expected = local.get(&key).map(String::as_str);
            let next = match action {
                SyncAction::Conflict => {
                    report.conflicts.push(key);
                    continue;
                }
                SyncAction::Unchanged => {
                    if let Some(row) = existing {
                        store.save_base(
                            &key,
                            &SyncBase {
                                revision: row.revision,
                                digest: row.digest.clone(),
                            },
                        )?;
                    }
                    continue;
                }
                SyncAction::Upload {
                    expected_revision,
                    local_digest,
                } => {
                    let Some(bytes) = store.read(&key)? else {
                        report.conflicts.push(key);
                        continue;
                    };
                    if hash(&bytes) != local_digest {
                        report.conflicts.push(key);
                        continue;
                    }
                    let revision = self
                        .put_resource(scope, key.kind, &key.id, expected_revision, bytes, consent)
                        .await?;
                    SyncBase {
                        revision,
                        digest: Some(local_digest),
                    }
                }
                SyncAction::DeleteRemote { expected_revision } => {
                    if store.read(&key)?.is_some() {
                        report.conflicts.push(key);
                        continue;
                    }
                    let revision = self
                        .delete_resource(scope, key.kind, &key.id, expected_revision, consent)
                        .await?;
                    SyncBase {
                        revision,
                        digest: None,
                    }
                }
                SyncAction::Download { revision, digest } => {
                    let bytes = self
                        .fetch_resource(scope, key.kind, &key.id, Some(revision), consent)
                        .await?;
                    if hash(&bytes) != digest
                        || !store.compare_and_set(&key, expected, Some(&bytes))?
                    {
                        report.conflicts.push(key);
                        continue;
                    }
                    SyncBase {
                        revision,
                        digest: Some(digest),
                    }
                }
                SyncAction::DeleteLocal { revision } => {
                    if !store.compare_and_set(&key, expected, None)? {
                        report.conflicts.push(key);
                        continue;
                    }
                    SyncBase {
                        revision,
                        digest: None,
                    }
                }
            };
            store.save_base(&key, &next)?;
            report.applied.push(key);
        }
        Ok(report)
    }
}
