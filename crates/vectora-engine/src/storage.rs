//! Versioned storage selection contracts. Adapters are introduced separately.
//!
//! Selection describes intent only: it does not open a connection, authenticate
//! a caller, or establish the guarantees of a remote service.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod capabilities;
pub mod graph;
pub mod messaging;
pub mod postgres;
pub mod resilient_ledger;
pub mod sqlite;
pub mod sqlite_delegation;
pub mod sqlite_loop;
pub mod sqlite_policy;
pub mod sqlite_run;
pub mod vector;

pub const STORAGE_CONTRACT_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SqlBackend {
    Sqlite,
    Postgresql,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VectorBackend {
    LanceDb,
    Qdrant,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KvBackend {
    Redis,
    NatsJetstream,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueBackend {
    RedisStreams,
    NatsJetstream,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PubSubBackend {
    Redis,
    NatsCore,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GraphBackend {
    Falkordb,
}

/// Independent selections; absence means the capability is not requested.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StorageSelection {
    pub contract_version: u16,
    #[serde(default)]
    pub sql: Option<SqlBackend>,
    #[serde(default)]
    pub vector: Option<VectorBackend>,
    #[serde(default)]
    pub kv: Option<KvBackend>,
    #[serde(default)]
    pub queue: Option<QueueBackend>,
    #[serde(default)]
    pub pubsub: Option<PubSubBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<GraphBackend>,
}

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("unsupported storage contract version: {0}")]
    UnsupportedVersion(u16),
    #[error("storage scope must not be empty")]
    EmptyScope,
}

impl StorageSelection {
    pub fn validate(&self) -> Result<(), StorageError> {
        if self.contract_version != STORAGE_CONTRACT_VERSION {
            return Err(StorageError::UnsupportedVersion(self.contract_version));
        }
        Ok(())
    }
}

/// Supplied by the trusted host; validation does not authenticate the caller.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StorageScope {
    pub namespace: String,
}

impl StorageScope {
    pub fn validate(&self) -> Result<(), StorageError> {
        if self.namespace.trim().is_empty() {
            return Err(StorageError::EmptyScope);
        }
        Ok(())
    }
}

/// Restart only services explicitly owned by the local conformance runner.
#[cfg(test)]
async fn restart_test_service(name: &str, container: &str) -> bool {
    if let Ok(control) = std::env::var("VECTORA_TEST_RESTART_CONTROL") {
        let token = std::env::var("VECTORA_TEST_RESTART_TOKEN").expect("restart token required");
        let response = reqwest::Client::new()
            .post(format!("{control}/restart/{name}"))
            .header("x-test-control-token", token)
            .timeout(std::time::Duration::from_secs(40))
            .send()
            .await
            .expect("local service restart failed");
        assert!(
            response.status().is_success(),
            "local service restart rejected"
        );
        return true;
    }
    if std::env::var("VECTORA_TEST_PODMAN_RESTART").is_err() {
        return false;
    }
    let status = std::process::Command::new("podman")
        .args(["restart", "-t", "5", container])
        .status()
        .expect("podman is required for service restart tests");
    assert!(status.success(), "podman restart {container} failed");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_are_independent_and_versions_checked() {
        let selection: StorageSelection = serde_json::from_str(
            r#"{"contract_version":1,"sql":"sqlite","vector":"qdrant","queue":"nats_jetstream","pubsub":"redis"}"#,
        ).unwrap();
        assert!(selection.validate().is_ok());
        assert_eq!(selection.vector, Some(VectorBackend::Qdrant));
        assert_eq!(selection.kv, None);
        let mut unsupported = selection;
        unsupported.contract_version = 2;
        assert!(matches!(
            unsupported.validate(),
            Err(StorageError::UnsupportedVersion(2))
        ));
        assert!(
            StorageScope {
                namespace: "  ".into()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn memory_is_not_a_public_storage_backend() {
        for field in ["kv", "queue", "pubsub"] {
            let selection = format!(r#"{{"contract_version":1,"{field}":"memory"}}"#);
            assert!(
                serde_json::from_str::<StorageSelection>(&selection).is_err(),
                "{field} must reject an unimplemented public memory backend"
            );
        }
    }
}
