//! Explicit bridge between synchronized MCP configurations and the local registry.
use super::{
    LocalSyncStore, McpRegistration, McpRegistry, ResourceKey, ResourceKind, ServicesError,
    SqliteSyncStore,
};

fn key(id: &str) -> ResourceKey {
    ResourceKey {
        kind: ResourceKind::Mcp,
        id: format!("mcp-{}", blake3::hash(id.as_bytes()).to_hex()),
    }
}
impl SqliteSyncStore {
    pub fn stage_mcp(
        &mut self,
        registry: &McpRegistry,
        scope: &str,
    ) -> Result<usize, ServicesError> {
        let entries = registry.list(scope)?;
        let snapshot = self.snapshot()?;
        let mut count = 0;
        for entry in entries {
            let key = key(&entry.entry_id);
            let bytes = serde_json::to_vec(&entry).map_err(|_| ServicesError::Invalid)?;
            if let Some(existing) = snapshot.get(&key) {
                if existing != &super::reconciliation::hash(&bytes) {
                    return Err(ServicesError::Invalid);
                }
                continue;
            }
            if !self.compare_and_set(&key, None, Some(&bytes))? {
                return Err(ServicesError::Transport);
            }
            count += 1;
        }
        Ok(count)
    }

    /// Import registrations only after host consent. Process execution remains
    /// separately controlled by the registry's allow_process policy.
    pub fn activate_mcp(
        &self,
        registry: &mut McpRegistry,
        scope: &str,
        consent: bool,
        allow_process: bool,
    ) -> Result<usize, ServicesError> {
        if !consent {
            return Err(ServicesError::Forbidden);
        }
        let mut entries = Vec::new();
        for key in self
            .snapshot()?
            .keys()
            .filter(|k| k.kind == ResourceKind::Mcp)
        {
            let bytes = self.read(key)?.ok_or(ServicesError::Response)?;
            let entry: McpRegistration =
                serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
            if self::key(&entry.entry_id) != *key {
                return Err(ServicesError::Response);
            }
            entry.validate(allow_process)?;
            entries.push(entry);
        }
        let count = entries.len();
        registry.import(scope, &entries, allow_process)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::McpConnection;
    use std::path::Path;

    #[test]
    fn process_import_requires_consent_and_rejects_untrusted_commands() {
        let mut registry = McpRegistry::open(Path::new(":memory:")).unwrap();
        let entry = McpRegistration {
            entry_id: "server".into(),
            slug: "server".into(),
            version: None,
            connection: McpConnection::Stdio {
                program: "npx".into(),
                args: vec!["-y".into(), "@org/server".into()],
            },
        };
        let mut store = SqliteSyncStore::open(Path::new(":memory:"), "account").unwrap();
        registry.import("account", &[entry], true).unwrap();
        assert_eq!(store.stage_mcp(&registry, "account").unwrap(), 1);
        let mut target = McpRegistry::open(Path::new(":memory:")).unwrap();
        assert!(
            store
                .activate_mcp(&mut target, "account", false, true)
                .is_err()
        );
        assert!(
            store
                .activate_mcp(&mut target, "account", true, false)
                .is_err()
        );
        assert!(target.list("account").unwrap().is_empty());
        assert_eq!(
            store
                .activate_mcp(&mut target, "account", true, true)
                .unwrap(),
            1
        );
        assert_eq!(target.list("account").unwrap().len(), 1);
        let bad = McpRegistration {
            entry_id: "bad".into(),
            slug: "bad".into(),
            version: None,
            connection: McpConnection::Stdio {
                program: "sh".into(),
                args: vec!["-c".into(), "anything".into()],
            },
        };
        assert!(target.import("account", &[bad], true).is_err());
    }
}
