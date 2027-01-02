//! Versioned storage selection contracts. Adapters are introduced separately.
//!
//! Selection describes intent only: it does not open a connection, authenticate
//! a caller, or establish the guarantees of a remote service.
use engine_core::{Capability, ModuleDescriptor};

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

/// Descritor do módulo `storage` no registro da Engine.
///
/// `crate_name` é `None` enquanto o módulo vive na fachada
/// `vectora-engine`; muda quando o módulo mudar de crate.
/// Capacidade, operação concreta e teste de contrato:
/// - `storage.backend-selection`: `StorageSelection::validate, StorageSelection::capabilities`; teste `reports_only_selected_backends_and_their_differences`.
/// - `storage.sqlite-ledger`: `sqlite::SqliteLedger`; teste `append_retries_are_idempotent_and_scope_isolated`.
/// - `storage.sqlite-backup`: `SqliteLedger::backup_online, backup_offline, restore, verify_backup`; teste `online_backup_is_a_consistent_snapshot_while_a_writer_commits`.
/// - `storage.conversation-store`: `SqliteLedger::append_conversation_event, conversation_history`; teste `store_assigns_contiguous_sequences_and_retries_are_idempotent`.
/// - `storage.durable-run-store`: `sqlite_run::SqliteRunLifecycleStore`; teste `admission_is_idempotent_and_persists_lifecycle_atomically`.
/// - `storage.durable-loop-store`: `sqlite_loop::SqliteModelToolLoopStore`; teste `submit_tool_result_is_durable_and_idempotent`.
/// - `storage.durable-policy-store`: `sqlite_policy::SqliteToolPolicyStore`; teste `approval_request_is_checkpointed_then_grant_replays_after_reopen`.
/// - `storage.durable-delegation-store`: `sqlite_delegation::SqliteDelegationStore`; teste `restart_replays_start_without_reissuing_effect`.
/// - `storage.automations`: `sqlite::automations::dispatch_due_automations`; teste `discovery_respects_scope_time_dependencies_and_expired_claims`.
/// - `storage.tool-programs`: `sqlite::tool_programs::execute_durable_tool_program`; teste `completed_effects_are_replayed_without_reinvocation`.
/// - `storage.postgres-ledger`: `postgres::PostgresLedger`; teste `contract_storage_postgres_ledger_projection_portion`.
/// - `storage.resilient-ledger`: `resilient_ledger::ResilientLedger`; teste `sqlite_accepts_events_while_postgres_is_unavailable_and_persists_retry_queue`.
/// - `storage.vector-store`: `vector::VectorStore, LanceDbStore, QdrantStore`; teste `contract_storage_vector_store_scoped_portion`.
/// - `storage.kv-store`: `messaging::KvStore (Redis e NATS JetStream)`; teste `kv_cas_increment_prefix_watch_and_delete_match_across_backends`.
/// - `storage.durable-queue`: `messaging::DurableQueue (Redis Streams e NATS JetStream)`; teste `redis_stream_queue_requires_ack_and_nats_jetstream_redelivers_unacked`.
/// - `storage.pubsub`: `messaging::EphemeralPubSub (Redis e NATS Core)`; teste `pubsub_patterns_use_shared_nats_segment_semantics`.
/// - `storage.graph-store`: `graph::GraphStore, FalkorDbStore`; teste `graph_config_and_identifiers_are_validated`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "storage",
    crate_name: None,
    capabilities: &[
        Capability::implemented("storage.backend-selection", 1),
        Capability::implemented("storage.sqlite-ledger", 1),
        Capability::implemented("storage.sqlite-backup", 1),
        Capability::implemented("storage.conversation-store", 1),
        Capability::implemented("storage.durable-run-store", 1),
        Capability::implemented("storage.durable-loop-store", 1),
        Capability::implemented("storage.durable-policy-store", 1),
        Capability::implemented("storage.durable-delegation-store", 1),
        Capability::implemented("storage.automations", 1),
        Capability::implemented("storage.tool-programs", 1),
        Capability::partial(
            "storage.postgres-ledger",
            1,
            "Só projeção do ledger, reservas e checkpoints; o SQLite continua autoritativo e os stores de run, loop, policy, delegação, automações e skills não existem no PostgreSQL",
        ),
        Capability::implemented("storage.resilient-ledger", 1),
        Capability::partial(
            "storage.vector-store",
            1,
            "Adapters LanceDB e Qdrant sem índice ANN configurável, quantização nem busca lexical ou híbrida",
        ),
        Capability::implemented("storage.kv-store", 1),
        Capability::implemented("storage.durable-queue", 1),
        Capability::implemented("storage.pubsub", 1),
        Capability::implemented("storage.graph-store", 1),
    ],
};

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

    #[test]
    fn contract_storage_postgres_ledger_projection_portion() {
        let capability = DESCRIPTOR.capability("storage.postgres-ledger").unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("SQLite"));
        let selection = StorageSelection {
            contract_version: STORAGE_CONTRACT_VERSION,
            sql: Some(SqlBackend::Postgresql),
            vector: None,
            kv: None,
            queue: None,
            pubsub: None,
            graph: None,
        };
        let report = selection.capabilities();
        assert!(
            report.backends[0]
                .implemented
                .iter()
                .any(|item| item == "ledger_projection")
        );
        assert!(
            report.backends[0]
                .not_implemented
                .iter()
                .any(|item| item == "run_lifecycle_store")
        );
    }

    #[test]
    fn contract_storage_vector_store_scoped_portion() {
        let capability = DESCRIPTOR.capability("storage.vector-store").unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("híbrida"));
        let selection = StorageSelection {
            contract_version: STORAGE_CONTRACT_VERSION,
            sql: None,
            vector: Some(VectorBackend::LanceDb),
            kv: None,
            queue: None,
            pubsub: None,
            graph: None,
        };
        let report = selection.capabilities();
        assert!(
            report.backends[0]
                .implemented
                .iter()
                .any(|item| item == "vector_store")
        );
        assert!(
            report.backends[0]
                .not_implemented
                .iter()
                .any(|item| item == "hybrid_search")
        );
    }
}
