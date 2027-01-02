//! Bridge between portable synchronized buckets and scoped vector storage.
use super::{
    BucketRecord, ImportedBucket, LocalSyncStore, MemoryBucket, ResourceKey, ResourceKind,
    ServicesError, SqliteSyncStore,
};
use engine_storage::storage::vector::VectorStore;

/// Destination and embedding contract for a bucket import.
pub struct BucketTarget<'a> {
    pub owner: &'a str,
    pub collection: &'a str,
    pub model: &'a str,
    pub dimensions: usize,
}

impl SqliteSyncStore {
    /// Export a complete scope. Refuse partial exports and conflicting staged data.
    pub async fn stage_bucket(
        &mut self,
        store: &dyn VectorStore,
        id: &str,
        collection: &str,
        scope: &str,
        model: &str,
        dimensions: usize,
    ) -> Result<(), ServicesError> {
        let key = ResourceKey {
            kind: ResourceKind::MemoryBuckets,
            id: id.into(),
        };
        let mut records = store
            .export_scope(collection, scope, 100_000)
            .await
            .map_err(|_| ServicesError::Transport)?;
        if records.iter().any(|r| r.scope != scope) {
            return Err(ServicesError::Response);
        }
        records.sort_by_key(|record| record.id);
        let bucket = MemoryBucket {
            version: 1,
            embedding_model: model.into(),
            dimensions,
            records: records
                .into_iter()
                .map(|r| BucketRecord {
                    id: r.id,
                    vector: r.vector,
                    metadata: r.metadata,
                })
                .collect(),
        };
        bucket.validate(model, dimensions)?;
        let bytes = serde_json::to_vec(&bucket).map_err(|_| ServicesError::Invalid)?;
        let snapshot = self.snapshot()?;
        if let Some(existing) = snapshot.get(&key) {
            return if existing == &super::reconciliation::hash(&bytes) {
                Ok(())
            } else {
                Err(ServicesError::Invalid)
            };
        }
        if !self.compare_and_set(&key, None, Some(&bytes))? {
            return Err(ServicesError::Transport);
        }
        Ok(())
    }

    /// Import into a fresh vector scope. The caller publishes the returned scope
    /// only after success, keeping existing collections intact.
    pub async fn activate_bucket(
        &self,
        store: &dyn VectorStore,
        id: &str,
        target: BucketTarget<'_>,
        consent: bool,
    ) -> Result<ImportedBucket, ServicesError> {
        if !consent {
            return Err(ServicesError::Forbidden);
        }
        let key = ResourceKey {
            kind: ResourceKind::MemoryBuckets,
            id: id.into(),
        };
        let bytes = self.read(&key)?.ok_or(ServicesError::NotFound)?;
        let bucket: MemoryBucket =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        bucket
            .import(
                store,
                target.owner,
                target.collection,
                target.model,
                target.dimensions,
            )
            .await
    }
}
