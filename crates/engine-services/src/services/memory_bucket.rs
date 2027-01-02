//! Portable vector buckets with explicit embedding compatibility and isolated imports.
use super::{LibraryEntry, LibraryKind, LibraryStore, LibraryVersion, ServicesError};
use engine_storage::storage::vector::{VectorRecord, VectorStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

const VERSION: u16 = 1;
const MAX_RECORDS: usize = 100_000;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BucketRecord {
    pub id: u64,
    pub vector: Vec<f32>,
    pub metadata: Value,
}

/// A portable format for buckets whose vectors are available for export.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryBucket {
    pub version: u16,
    pub embedding_model: String,
    pub dimensions: usize,
    pub records: Vec<BucketRecord>,
}

pub struct ImportedBucket {
    pub scope: String,
    pub collection: String,
    pub embedding_model: String,
    pub dimensions: usize,
    pub records: usize,
}

impl MemoryBucket {
    pub fn validate(&self, model: &str, dimensions: usize) -> Result<(), ServicesError> {
        if self.version != VERSION
            || model.trim().is_empty()
            || self.embedding_model != model
            || self.dimensions != dimensions
            || !(1..=65_536).contains(&dimensions)
            || self.records.len() > MAX_RECORDS
        {
            return Err(ServicesError::Invalid);
        }
        let mut ids = BTreeSet::new();
        for record in &self.records {
            if !ids.insert(record.id)
                || record.vector.len() != dimensions
                || record.vector.iter().any(|n| !n.is_finite())
            {
                return Err(ServicesError::Invalid);
            }
        }
        Ok(())
    }

    /// Import into a fresh, unguessable scope. The caller publishes the returned
    /// scope only after success. Failed writes are removed on a best-effort basis.
    pub async fn import(
        &self,
        store: &dyn VectorStore,
        owner: &str,
        collection: &str,
        model: &str,
        dimensions: usize,
    ) -> Result<ImportedBucket, ServicesError> {
        self.validate(model, dimensions)?;
        if owner.trim().is_empty()
            || owner.len() > 256
            || owner.chars().any(char::is_control)
            || collection.trim().is_empty()
            || collection.len() > 128
            || !collection
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(ServicesError::Invalid);
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| ServicesError::Transport)?;
        let scope = format!(
            "bucket:{}:{}",
            blake3::hash(owner.as_bytes()).to_hex(),
            blake3::hash(&random).to_hex()
        );
        let mut written = Vec::new();
        for record in &self.records {
            let result = store
                .upsert(
                    collection,
                    VectorRecord {
                        id: record.id,
                        scope: scope.clone(),
                        vector: record.vector.clone(),
                        metadata: record.metadata.clone(),
                    },
                )
                .await;
            if result.is_err() {
                for id in written {
                    let _ = store.delete(collection, &scope, id).await;
                }
                return Err(ServicesError::Transport);
            }
            written.push(record.id);
        }
        Ok(ImportedBucket {
            scope,
            collection: collection.into(),
            embedding_model: model.into(),
            dimensions,
            records: written.len(),
        })
    }
}

impl LibraryStore {
    /// Decode a verified portable bucket and import it without overwriting a scope.
    #[allow(clippy::too_many_arguments)]
    pub async fn import_bucket(
        &self,
        artifact_scope: &str,
        entry: &LibraryEntry,
        version: &LibraryVersion,
        store: &dyn VectorStore,
        collection: &str,
        model: &str,
        dimensions: usize,
    ) -> Result<ImportedBucket, ServicesError> {
        if entry.kind != LibraryKind::MemoryBuckets {
            return Err(ServicesError::Invalid);
        }
        let bytes = self.artifact(artifact_scope, entry, version)?;
        let bucket: MemoryBucket =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        if entry
            .details
            .get("embed_model")
            .and_then(Value::as_str)
            .is_some_and(|m| m != model)
        {
            return Err(ServicesError::Invalid);
        }
        bucket
            .import(store, artifact_scope, collection, model, dimensions)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use engine_storage::storage::vector::{VectorError, VectorHit};
    use std::{collections::BTreeMap, sync::Mutex};

    #[derive(Default)]
    struct Store(Mutex<BTreeMap<(String, u64), VectorRecord>>);
    #[async_trait]
    impl VectorStore for Store {
        async fn upsert(&self, _: &str, record: VectorRecord) -> Result<(), VectorError> {
            self.0
                .lock()
                .unwrap()
                .insert((record.scope.clone(), record.id), record);
            Ok(())
        }
        async fn delete(&self, _: &str, scope: &str, id: u64) -> Result<(), VectorError> {
            self.0.lock().unwrap().remove(&(scope.into(), id));
            Ok(())
        }
        async fn search(
            &self,
            _: &str,
            scope: &str,
            vector: Vec<f32>,
            _: u32,
        ) -> Result<Vec<VectorHit>, VectorError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .values()
                .filter(|record| record.scope == scope)
                .map(|record| VectorHit {
                    id: record.id,
                    score: record.vector.iter().zip(&vector).map(|(a, b)| a * b).sum(),
                    metadata: record.metadata.clone(),
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn imports_into_isolated_scopes_and_rejects_incompatible_vectors() {
        let store = Store::default();
        let bucket = MemoryBucket {
            version: 1,
            embedding_model: "embedding".into(),
            dimensions: 2,
            records: vec![BucketRecord {
                id: 1,
                vector: vec![1.0, 0.0],
                metadata: serde_json::json!({"text":"hello"}),
            }],
        };
        assert!(
            bucket
                .import(&store, "account", "collection", "other", 2)
                .await
                .is_err()
        );
        assert!(
            bucket
                .import(&store, "account", "collection", "embedding", 3)
                .await
                .is_err()
        );
        let first = bucket
            .import(&store, "account", "collection", "embedding", 2)
            .await
            .unwrap();
        let second = bucket
            .import(&store, "account", "collection", "embedding", 2)
            .await
            .unwrap();
        assert_ne!(first.scope, second.scope);
        let hits = store
            .search(&first.collection, &first.scope, vec![1.0, 0.0], 1)
            .await
            .unwrap();
        assert_eq!(hits[0].metadata["text"], "hello");
        assert!(
            store
                .search("collection", "another", vec![1.0, 0.0], 1)
                .await
                .unwrap()
                .is_empty()
        );
        let mut invalid = bucket.clone();
        invalid.records.push(invalid.records[0].clone());
        assert!(invalid.validate("embedding", 2).is_err());
        invalid.records.pop();
        invalid.records[0].vector[0] = f32::NAN;
        assert!(invalid.validate("embedding", 2).is_err());
    }
}
