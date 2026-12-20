//! SQLite-authoritative ledger with a recoverable PostgreSQL projection.

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{
    postgres::{PostgresError, PostgresLedger},
    sqlite::{
        EventDraft, LedgerError, LedgerEvent, PendingProjection, ProjectionCounts, SqliteLedger,
    },
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MirrorState {
    Synchronized,
    Pending,
    Conflict,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct DurableAppend {
    pub event: LedgerEvent,
    pub mirror: MirrorState,
}

#[derive(Debug, Error)]
pub enum ResilientLedgerError {
    #[error(transparent)]
    Sqlite(#[from] LedgerError),
    #[error("PostgreSQL projection rejected a committed SQLite ledger event")]
    ProjectionConflict,
    #[error("PostgreSQL projection is unavailable during recovery")]
    ProjectionUnavailable,
    #[error("PostgreSQL projection counts do not match the SQLite authority")]
    ProjectionMismatch,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProjectionRecoveryReport {
    pub projected: usize,
    pub expected: ProjectionCounts,
    pub observed: ProjectionCounts,
}

/// SQLite is the durable local authority. PostgreSQL receives an outbox-backed
/// projection, so a remote outage cannot prevent recording a ledger event.
pub struct ResilientLedger {
    local: SqliteLedger,
    postgres_url: Option<String>,
    postgres: Option<PostgresLedger>,
}

impl ResilientLedger {
    pub fn open(path: impl AsRef<Path>, postgres_url: Option<String>) -> Result<Self, LedgerError> {
        let mut local = SqliteLedger::open_persistent(path)?;
        if postgres_url.is_some() {
            local.enable_projection()?;
        }
        Ok(Self {
            local,
            postgres_url,
            postgres: None,
        })
    }

    pub async fn append(
        &mut self,
        draft: EventDraft,
    ) -> Result<DurableAppend, ResilientLedgerError> {
        let event = self.local.append_with_outbox(draft)?;
        let conflict = match self.flush_outbox(100).await {
            Ok(_) => false,
            Err(ResilientLedgerError::ProjectionConflict) => true,
            Err(error) => return Err(error),
        };
        let mirror = if conflict {
            MirrorState::Conflict
        } else if self.local.pending_outbox(1)?.is_empty() {
            MirrorState::Synchronized
        } else {
            MirrorState::Pending
        };
        Ok(DurableAppend { event, mirror })
    }

    pub async fn flush_outbox(&mut self, limit: u32) -> Result<usize, ResilientLedgerError> {
        if !(1..=1000).contains(&limit) {
            return Err(LedgerError::InvalidInput.into());
        }
        let Some(url) = self.postgres_url.as_deref() else {
            return Ok(0);
        };
        if self.postgres.is_none() {
            if let Ok(pg) = PostgresLedger::connect(url, 4).await {
                self.postgres = Some(pg);
            } else {
                return Ok(0);
            }
        }
        let pending = self.local.pending_projections(limit)?;
        let mut delivered = 0;
        for projection in pending {
            let PendingProjection {
                event,
                checkpoint,
                reservation,
            } = projection;
            let pg = self.postgres.as_ref().expect("initialized above");
            let projected = match reservation {
                Some(reservation) => {
                    pg.project_admission(event.clone(), checkpoint, reservation)
                        .await
                }
                None => pg.project(event.clone(), checkpoint).await,
            };
            match projected {
                Ok(()) => {
                    self.local.mark_outbox_delivered(
                        &event.scope,
                        &event.aggregate,
                        event.sequence,
                    )?;
                    delivered += 1;
                }
                Err(PostgresError::IdempotencyConflict | PostgresError::VersionConflict) => {
                    return Err(ResilientLedgerError::ProjectionConflict);
                }
                Err(_) => {
                    self.postgres = None;
                    break;
                }
            }
        }
        if self.postgres.is_some() && delivered < limit as usize {
            let remaining = (limit as usize - delivered) as u32;
            for reservation in self.local.pending_reservations(remaining)? {
                let pg = self.postgres.as_ref().expect("initialized above");
                match pg.project_reservation(reservation.clone()).await {
                    Ok(()) => {
                        self.local.mark_reservation_delivered(
                            &reservation.scope,
                            &reservation.thread_id,
                            &reservation.turn_id,
                        )?;
                        delivered += 1;
                    }
                    Err(PostgresError::IdempotencyConflict | PostgresError::VersionConflict) => {
                        return Err(ResilientLedgerError::ProjectionConflict);
                    }
                    Err(_) => {
                        self.postgres = None;
                        break;
                    }
                }
            }
        }
        Ok(delivered)
    }

    /// Rebuilds the selected scopes in PostgreSQL from SQLite and verifies row counts.
    /// Callers must pause writers during this operation for a consistent comparison.
    pub async fn rebuild_projection(
        &mut self,
    ) -> Result<ProjectionRecoveryReport, ResilientLedgerError> {
        let url = self
            .postgres_url
            .as_deref()
            .ok_or(ResilientLedgerError::ProjectionUnavailable)?;
        if self.postgres.is_none() {
            self.postgres = Some(
                PostgresLedger::connect(url, 4)
                    .await
                    .map_err(|_| ResilientLedgerError::ProjectionUnavailable)?,
            );
        }
        self.local.requeue_projection()?;
        let mut projected = 0;
        loop {
            let pending = self.pending_count()?;
            if pending == 0 {
                break;
            }
            let delivered = self.flush_outbox(1000).await?;
            projected += delivered;
            if delivered == 0 {
                return Err(ResilientLedgerError::ProjectionUnavailable);
            }
        }
        let scopes = self.local.projection_scopes()?;
        let expected = self.local.projection_counts(&scopes)?;
        let observed = self
            .postgres
            .as_ref()
            .expect("connected before rebuild")
            .projection_counts(&scopes)
            .await
            .map_err(|_| ResilientLedgerError::ProjectionUnavailable)?;
        if expected != observed {
            return Err(ResilientLedgerError::ProjectionMismatch);
        }
        Ok(ProjectionRecoveryReport {
            projected,
            expected,
            observed,
        })
    }

    pub fn read_local(
        &self,
        scope: &str,
        aggregate: &str,
        after: u64,
        limit: u32,
    ) -> Result<Vec<LedgerEvent>, LedgerError> {
        self.local.read(scope, aggregate, after, limit)
    }

    pub fn pending_count(&self) -> Result<usize, LedgerError> {
        usize::try_from(self.local.pending_outbox_count()?).map_err(|_| LedgerError::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn db_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "vectora-resilient-ledger-{}-{}.db",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    async fn delete_postgres_scope(pool: &sqlx::PgPool, scope: &str) {
        let mut tx = pool.begin().await.unwrap();
        for table in [
            "ve_run_admissions",
            "ve_ledger_checkpoints",
            "ve_run_reservations",
            "ve_ledger_events",
            "ve_ledger_versions",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE scope=$1"
            )))
            .bind(scope)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_accepts_events_while_postgres_is_unavailable_and_persists_retry_queue() {
        let path = db_path();
        let mut ledger =
            ResilientLedger::open(&path, Some("postgres://bad:bad@127.0.0.1:1/absent".into()))
                .unwrap();
        let append = ledger
            .append(EventDraft {
                scope: "s".into(),
                aggregate: "a".into(),
                event_id: "e".into(),
                idempotency_key: "k".into(),
                event_type: "accepted".into(),
                payload: json!({"x":1}),
                expected_version: 0,
            })
            .await
            .unwrap();
        assert_eq!(append.mirror, MirrorState::Pending);
        assert_eq!(
            ledger.read_local("s", "a", 0, 10).unwrap(),
            vec![append.event]
        );
        assert_eq!(ledger.pending_count().unwrap(), 1);
        drop(ledger);
        let ledger = ResilientLedger::open(&path, None).unwrap();
        assert_eq!(ledger.pending_count().unwrap(), 1);
        drop(ledger);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn rebuild_restores_a_lost_postgres_projection_from_sqlite() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("projection-rebuild-{suffix}");
        let path = db_path();
        let reservation = super::super::sqlite::RunReservation {
            scope: scope.clone(),
            thread_id: format!("thread-{suffix}"),
            turn_id: "turn-1".into(),
            run_id: format!("run-{suffix}"),
            idempotency_key: format!("request-{suffix}"),
            request: json!({"prompt":"recover from sqlite"}),
        };
        let standalone = super::super::sqlite::RunReservation {
            scope: scope.clone(),
            thread_id: format!("standalone-thread-{suffix}"),
            turn_id: "turn-2".into(),
            run_id: format!("standalone-run-{suffix}"),
            idempotency_key: format!("standalone-request-{suffix}"),
            request: json!({"prompt":"reserved only"}),
        };
        let admission = {
            let mut local = SqliteLedger::open_persistent(&path).unwrap();
            local
                .admit_run_checkpointed(
                    reservation.clone(),
                    EventDraft {
                        scope: scope.clone(),
                        aggregate: reservation.thread_id.clone(),
                        event_id: format!("admission-event-{suffix}"),
                        idempotency_key: format!("admission-{suffix}"),
                        event_type: "run_admitted".into(),
                        payload: json!({"run_id":reservation.run_id}),
                        expected_version: 0,
                    },
                    EventDraft {
                        scope: scope.clone(),
                        aggregate: reservation.run_id.clone(),
                        event_id: format!("lifecycle-event-{suffix}"),
                        idempotency_key: format!("lifecycle-{suffix}"),
                        event_type: "run_started".into(),
                        payload: json!({"status":"planned"}),
                        expected_version: 0,
                    },
                    format!("checkpoint-{suffix}"),
                    json!({"status":"planned"}),
                )
                .unwrap()
        };
        {
            let mut local = SqliteLedger::open_persistent(&path).unwrap();
            local.reserve_run(standalone.clone()).unwrap();
        }
        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(ledger.flush_outbox(100).await.unwrap(), 3);
        assert_eq!(ledger.pending_count().unwrap(), 0);

        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        delete_postgres_scope(&pool, &scope).await;

        let report = ledger.rebuild_projection().await.unwrap();
        assert_eq!(report.expected.events, 2);
        assert_eq!(report.expected.aggregates, 2);
        assert_eq!(report.expected.checkpoints, 1);
        assert_eq!(report.expected.reservations, 2);
        assert_eq!(report.expected.admissions, 1);
        assert_eq!(report.observed, report.expected);
        assert_eq!(report.projected, 3);
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        let admission_events = pg
            .read(&scope, &reservation.thread_id, 0, 10)
            .await
            .unwrap();
        assert_eq!(admission_events.len(), 1);
        assert_eq!(admission_events[0], admission.admission_event);
        let lifecycle_events = pg.read(&scope, &reservation.run_id, 0, 10).await.unwrap();
        assert_eq!(lifecycle_events.len(), 1);
        assert_eq!(lifecycle_events[0], admission.lifecycle.event);
        assert_eq!(
            pg.read_run_reservation(&scope, &standalone.thread_id, &standalone.turn_id)
                .await
                .unwrap(),
            Some(standalone)
        );
        assert_eq!(
            pg.read_run_admission(&scope, &reservation.run_id)
                .await
                .unwrap(),
            Some(super::super::sqlite::Admission {
                reservation,
                event: admission.admission_event,
            })
        );
        drop(pool);
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn rebuild_rejects_extra_postgres_projection_rows() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("projection-extra-{suffix}");
        let path = db_path();
        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        ledger
            .append(EventDraft {
                scope: scope.clone(),
                aggregate: "thread".into(),
                event_id: format!("event-{suffix}"),
                idempotency_key: format!("idem-{suffix}"),
                event_type: "accepted".into(),
                payload: json!({"source":"sqlite"}),
                expected_version: 0,
            })
            .await
            .unwrap();
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        sqlx::query(
            "INSERT INTO ve_ledger_versions(scope,aggregate_id,version) VALUES($1,'orphan',0)",
        )
        .bind(&scope)
        .execute(&pool)
        .await
        .unwrap();

        assert!(matches!(
            ledger.rebuild_projection().await,
            Err(ResilientLedgerError::ProjectionMismatch)
        ));
        assert_eq!(ledger.pending_count().unwrap(), 0);
        delete_postgres_scope(&pool, &scope).await;
        drop(ledger);
        drop(pool);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn rebuild_rejects_changed_postgres_event_content() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("projection-conflict-{suffix}");
        let path = db_path();
        let event_id = format!("event-{suffix}");
        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        ledger
            .append(EventDraft {
                scope: scope.clone(),
                aggregate: "thread".into(),
                event_id: event_id.clone(),
                idempotency_key: format!("idem-{suffix}"),
                event_type: "accepted".into(),
                payload: json!({"source":"sqlite"}),
                expected_version: 0,
            })
            .await
            .unwrap();
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        sqlx::query("UPDATE ve_ledger_events SET payload=$1::jsonb WHERE scope=$2 AND event_id=$3")
            .bind(r#"{"source":"modified"}"#)
            .bind(&scope)
            .bind(&event_id)
            .execute(&pool)
            .await
            .unwrap();

        assert!(matches!(
            ledger.rebuild_projection().await,
            Err(ResilientLedgerError::ProjectionConflict)
        ));
        assert_eq!(ledger.pending_count().unwrap(), 1);
        delete_postgres_scope(&pool, &scope).await;
        drop(ledger);
        drop(pool);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn independent_projectors_drain_the_same_outbox_concurrently() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let path = db_path();
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        for attempt in 0..16 {
            let scope = format!("projection-race-{suffix}-{attempt}");
            let mut setup = ResilientLedger::open(&path, Some(url.clone())).unwrap();
            let event = setup
                .local
                .append_with_outbox(EventDraft {
                    scope: scope.clone(),
                    aggregate: "thread".into(),
                    event_id: format!("event-{suffix}-{attempt}"),
                    idempotency_key: format!("idem-{suffix}-{attempt}"),
                    event_type: "accepted".into(),
                    payload: json!({"source":"sqlite","attempt":attempt}),
                    expected_version: 0,
                })
                .unwrap();
            let next_event = setup
                .local
                .append_with_outbox(EventDraft {
                    scope: scope.clone(),
                    aggregate: "thread".into(),
                    event_id: format!("event-next-{suffix}-{attempt}"),
                    idempotency_key: format!("idem-next-{suffix}-{attempt}"),
                    event_type: "continued".into(),
                    payload: json!({"source":"sqlite","attempt":attempt}),
                    expected_version: 1,
                })
                .unwrap();
            drop(setup);

            let mut first = ResilientLedger::open(&path, Some(url.clone())).unwrap();
            let mut second = ResilientLedger::open(&path, Some(url.clone())).unwrap();
            let (first_result, second_result) =
                tokio::join!(first.flush_outbox(100), second.flush_outbox(100));
            assert!(
                first_result.is_ok(),
                "first projector failed: {first_result:?}"
            );
            assert!(
                second_result.is_ok(),
                "second projector failed: {second_result:?}"
            );
            assert_eq!(first.pending_count().unwrap(), 0);
            assert_eq!(
                pg.read(&scope, "thread", 0, 10).await.unwrap(),
                [event, next_event]
            );
            delete_postgres_scope(&pool, &scope).await;
            drop(first);
            drop(second);
        }
        drop(pool);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn independent_processes_project_events_admissions_and_reservations() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let path = db_path();
        let scope = format!("multiprocess-projection-{suffix}");
        let reservation_scope = format!("multiprocess-reservation-{suffix}");
        let reservation = super::super::sqlite::RunReservation {
            scope: scope.clone(),
            thread_id: "thread".into(),
            turn_id: "turn".into(),
            run_id: format!("run-{suffix}"),
            idempotency_key: format!("request-{suffix}"),
            request: json!({"prompt":"multiprocess admission"}),
        };
        let admission_event = EventDraft {
            scope: scope.clone(),
            aggregate: "thread".into(),
            event_id: format!("admission-{suffix}"),
            idempotency_key: format!("admission-key-{suffix}"),
            event_type: "run_admitted".into(),
            payload: json!({"run_id":reservation.run_id.clone()}),
            expected_version: 0,
        };
        let next_event = EventDraft {
            scope: scope.clone(),
            aggregate: "thread".into(),
            event_id: format!("event-next-{suffix}"),
            idempotency_key: format!("idem-next-{suffix}"),
            event_type: "continued".into(),
            payload: json!({"source":"sqlite"}),
            expected_version: 1,
        };
        let standalone_reservation = super::super::sqlite::RunReservation {
            scope: reservation_scope.clone(),
            thread_id: "standalone-thread".into(),
            turn_id: "turn".into(),
            run_id: format!("standalone-run-{suffix}"),
            idempotency_key: format!("standalone-request-{suffix}"),
            request: json!({"prompt":"reservation without admission"}),
        };
        {
            let mut setup = ResilientLedger::open(&path, Some(url.clone())).unwrap();
            setup
                .local
                .admit_run(reservation.clone(), admission_event.clone())
                .unwrap();
            setup.local.append_with_outbox(next_event.clone()).unwrap();
            setup
                .local
                .reserve_run(standalone_reservation.clone())
                .unwrap();
        }

        let executable = std::env::current_exe().unwrap();
        let unavailable = std::process::Command::new(&executable)
            .args([
                "storage::resilient_ledger::tests::multiprocess_projector_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VECTORA_TEST_POSTGRES_URL", &url)
            .env("VECTORA_MULTIPROCESS_PROJECTOR_PATH", &path)
            .env("VECTORA_MULTIPROCESS_PROJECTOR_UNAVAILABLE", "1")
            .env("VECTORA_MULTIPROCESS_VERIFY_PENDING", "1")
            .output()
            .unwrap();
        assert!(
            unavailable.status.success(),
            "offline projector failed unexpectedly: stdout={} stderr={}",
            String::from_utf8_lossy(&unavailable.stdout),
            String::from_utf8_lossy(&unavailable.stderr)
        );
        assert!(
            String::from_utf8_lossy(&unavailable.stdout).contains("MULTIPROCESS_PENDING_RETAINED")
        );
        let pending = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(pending.pending_count().unwrap(), 3);
        drop(pending);

        let children: Vec<_> = [false, true]
            .into_iter()
            .map(|simulate_outage| {
                let executable = executable.clone();
                let path = path.clone();
                let url = url.clone();
                std::thread::spawn(move || {
                    let mut command = std::process::Command::new(executable);
                    command
                        .args([
                            "storage::resilient_ledger::tests::multiprocess_projector_child",
                            "--exact",
                            "--nocapture",
                            "--test-threads=1",
                        ])
                        .env("VECTORA_TEST_POSTGRES_URL", url)
                        .env("VECTORA_MULTIPROCESS_PROJECTOR_PATH", path);
                    if simulate_outage {
                        command.env("VECTORA_MULTIPROCESS_PROJECTOR_UNAVAILABLE", "1");
                    }
                    command.output().unwrap()
                })
            })
            .collect();
        let outputs: Vec<_> = children
            .into_iter()
            .map(|child| child.join().unwrap())
            .collect();
        for output in &outputs {
            assert!(
                output.status.success(),
                "projector process failed: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(ledger.pending_count().unwrap(), 0);
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        assert_eq!(
            pg.read(&scope, "thread", 0, 10).await.unwrap().len(),
            2,
            "both ordered events should project once"
        );
        assert_eq!(
            pg.read_run_reservation(&scope, "thread", "turn")
                .await
                .unwrap(),
            Some(reservation.clone())
        );
        assert_eq!(
            pg.read_run_admission(&scope, &reservation.run_id)
                .await
                .unwrap()
                .unwrap()
                .reservation,
            reservation
        );
        assert_eq!(
            pg.read_run_reservation(
                &reservation_scope,
                &standalone_reservation.thread_id,
                &standalone_reservation.turn_id
            )
            .await
            .unwrap(),
            Some(standalone_reservation)
        );

        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        delete_postgres_scope(&pool, &scope).await;
        delete_postgres_scope(&pool, &reservation_scope).await;
        drop(pool);
        drop(pg);
        drop(ledger);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn multiprocess_projector_child() {
        let (Ok(configured_url), Ok(path)) = (
            std::env::var("VECTORA_TEST_POSTGRES_URL"),
            std::env::var("VECTORA_MULTIPROCESS_PROJECTOR_PATH"),
        ) else {
            return;
        };
        let unavailable = std::env::var_os("VECTORA_MULTIPROCESS_PROJECTOR_UNAVAILABLE").is_some();
        let url = if unavailable {
            "postgres://unavailable:unavailable@127.0.0.1:1/unavailable".to_owned()
        } else {
            configured_url
        };
        let mut ledger = ResilientLedger::open(path, Some(url)).unwrap();
        let projected = ledger.flush_outbox(100).await.unwrap();
        if unavailable {
            assert_eq!(projected, 0);
            if std::env::var_os("VECTORA_MULTIPROCESS_VERIFY_PENDING").is_some() {
                assert!(ledger.pending_count().unwrap() > 0);
                println!("MULTIPROCESS_PENDING_RETAINED");
            }
        } else {
            assert_eq!(ledger.pending_count().unwrap(), 0);
            println!("MULTIPROCESS_PROJECTED {projected}");
        }
    }

    #[tokio::test]
    async fn flush_outbox_validates_limit_even_without_postgres() {
        let path = db_path();
        let mut ledger = ResilientLedger::open(&path, None).unwrap();
        assert!(matches!(
            ledger.flush_outbox(0).await,
            Err(ResilientLedgerError::Sqlite(LedgerError::InvalidInput))
        ));
        assert!(matches!(
            ledger.flush_outbox(1001).await,
            Err(ResilientLedgerError::Sqlite(LedgerError::InvalidInput))
        ));
        assert_eq!(ledger.flush_outbox(100).await.unwrap(), 0);
        drop(ledger);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn outbox_projects_to_postgres_after_local_commit_against_real_services() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let path = db_path();
        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("mirror-{suffix}");
        let appended = ledger
            .append(EventDraft {
                scope: scope.clone(),
                aggregate: "thread".into(),
                event_id: format!("event-{suffix}"),
                idempotency_key: format!("idem-{suffix}"),
                event_type: "accepted".into(),
                payload: json!({"source":"sqlite"}),
                expected_version: 0,
            })
            .await
            .unwrap();
        assert_eq!(appended.mirror, MirrorState::Synchronized);
        assert_eq!(ledger.pending_count().unwrap(), 0);
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        assert_eq!(
            pg.read(&scope, "thread", 0, 10).await.unwrap(),
            vec![appended.event]
        );
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn checkpointed_store_state_projects_atomically_to_postgres() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let path = db_path();
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("checkpoint-mirror-{suffix}");
        let aggregate = format!("run-{suffix}");
        drop(ResilientLedger::open(&path, Some(url.clone())).unwrap());
        let mut local = SqliteLedger::open_persistent(&path).unwrap();
        let saved = local
            .append_checkpointed_projected(
                EventDraft {
                    scope: scope.clone(),
                    aggregate: aggregate.clone(),
                    event_id: format!("event-{suffix}"),
                    idempotency_key: format!("idem-{suffix}"),
                    event_type: "run_lifecycle_transition".into(),
                    payload: json!({"state":{"status":"running"}}),
                    expected_version: 0,
                },
                format!("checkpoint-{suffix}"),
                json!({"contract_version":1,"status":"running"}),
            )
            .unwrap();
        drop(local);

        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(ledger.pending_count().unwrap(), 1);
        assert_eq!(ledger.flush_outbox(10).await.unwrap(), 1);
        assert_eq!(ledger.pending_count().unwrap(), 0);
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        assert_eq!(
            pg.read(&scope, &aggregate, 0, 10).await.unwrap(),
            vec![saved.event]
        );
        assert_eq!(
            pg.latest_checkpoint(&scope, &aggregate).await.unwrap(),
            Some(saved.checkpoint)
        );
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn reservation_and_admission_backfill_to_queryable_postgres_rows() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let path = db_path();
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("admission-projection-{suffix}");
        let reservation = super::super::sqlite::RunReservation {
            scope: scope.clone(),
            thread_id: format!("thread-{suffix}"),
            turn_id: "turn-1".into(),
            run_id: format!("run-{suffix}"),
            idempotency_key: format!("request-{suffix}"),
            request: json!({"prompt":"persist locally first"}),
        };
        let admission = {
            let mut local = SqliteLedger::open_persistent(&path).unwrap();
            local
                .admit_run_checkpointed(
                    reservation.clone(),
                    EventDraft {
                        scope: scope.clone(),
                        aggregate: reservation.thread_id.clone(),
                        event_id: format!("admission-event-{suffix}"),
                        idempotency_key: format!("admission-{suffix}"),
                        event_type: "run_admitted".into(),
                        payload: json!({"run_id":reservation.run_id}),
                        expected_version: 0,
                    },
                    EventDraft {
                        scope: scope.clone(),
                        aggregate: reservation.run_id.clone(),
                        event_id: format!("lifecycle-event-{suffix}"),
                        idempotency_key: format!("lifecycle-{suffix}"),
                        event_type: "run_started".into(),
                        payload: json!({"status":"planned"}),
                        expected_version: 0,
                    },
                    format!("checkpoint-{suffix}"),
                    json!({"status":"planned"}),
                )
                .unwrap()
        };

        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(ledger.pending_count().unwrap(), 2);
        assert_eq!(ledger.flush_outbox(10).await.unwrap(), 2);
        assert_eq!(ledger.pending_count().unwrap(), 0);

        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        assert_eq!(
            pg.read_run_reservation(&scope, &reservation.thread_id, &reservation.turn_id)
                .await
                .unwrap(),
            Some(reservation.clone())
        );
        assert_eq!(
            pg.read_run_admission(&scope, &reservation.run_id)
                .await
                .unwrap(),
            Some(super::super::sqlite::Admission {
                reservation,
                event: admission.admission_event,
            })
        );
        assert_eq!(
            pg.latest_checkpoint(&scope, &admission.lifecycle.event.aggregate)
                .await
                .unwrap(),
            Some(admission.lifecycle.checkpoint)
        );
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn standalone_reservation_backfill_projects_to_postgres() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let path = db_path();
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let reservation = super::super::sqlite::RunReservation {
            scope: format!("reservation-projection-{suffix}"),
            thread_id: format!("thread-{suffix}"),
            turn_id: "turn-1".into(),
            run_id: format!("run-{suffix}"),
            idempotency_key: format!("request-{suffix}"),
            request: json!({"prompt":"reserve before PostgreSQL is available"}),
        };
        {
            let mut local = SqliteLedger::open_persistent(&path).unwrap();
            local.reserve_run(reservation.clone()).unwrap();
        }

        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(ledger.pending_count().unwrap(), 1);
        assert_eq!(ledger.flush_outbox(10).await.unwrap(), 1);
        assert_eq!(ledger.pending_count().unwrap(), 0);
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        assert_eq!(
            pg.read_run_reservation(
                &reservation.scope,
                &reservation.thread_id,
                &reservation.turn_id
            )
            .await
            .unwrap(),
            Some(reservation)
        );
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn admission_without_checkpoint_projects_with_its_reservation() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let path = db_path();
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let reservation = super::super::sqlite::RunReservation {
            scope: format!("admission-only-{suffix}"),
            thread_id: format!("thread-{suffix}"),
            turn_id: "turn-1".into(),
            run_id: format!("run-{suffix}"),
            idempotency_key: format!("request-{suffix}"),
            request: json!({"prompt":"no lifecycle checkpoint"}),
        };
        let admission = {
            let mut local = SqliteLedger::open_persistent(&path).unwrap();
            local
                .admit_run(
                    reservation.clone(),
                    EventDraft {
                        scope: reservation.scope.clone(),
                        aggregate: reservation.thread_id.clone(),
                        event_id: format!("admission-event-{suffix}"),
                        idempotency_key: format!("admission-{suffix}"),
                        event_type: "run_admitted".into(),
                        payload: json!({"run_id":reservation.run_id}),
                        expected_version: 0,
                    },
                )
                .unwrap()
        };
        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(ledger.pending_count().unwrap(), 1);
        assert_eq!(ledger.flush_outbox(10).await.unwrap(), 1);
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        assert_eq!(
            pg.read_run_admission(&reservation.scope, &reservation.run_id)
                .await
                .unwrap(),
            Some(admission)
        );
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn projection_conflict_keeps_local_commit_and_reports_conflict() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("conflict-{suffix}");
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        pg.append(EventDraft {
            scope: scope.clone(),
            aggregate: "thread".into(),
            event_id: "shared-event".into(),
            idempotency_key: "remote-idem".into(),
            event_type: "remote".into(),
            payload: serde_json::json!({"origin":"postgres"}),
            expected_version: 0,
        })
        .await
        .unwrap();

        let path = db_path();
        let mut ledger = ResilientLedger::open(&path, Some(url)).unwrap();
        let appended = ledger
            .append(EventDraft {
                scope: scope.clone(),
                aggregate: "thread".into(),
                event_id: "shared-event".into(),
                idempotency_key: "local-idem".into(),
                event_type: "local".into(),
                payload: serde_json::json!({"origin":"sqlite"}),
                expected_version: 0,
            })
            .await
            .unwrap();
        assert_eq!(appended.mirror, MirrorState::Conflict);
        assert_eq!(ledger.pending_count().unwrap(), 1);
        assert_eq!(
            ledger.read_local(&scope, "thread", 0, 10).unwrap(),
            vec![appended.event]
        );
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }

    // The proxy is owned by the test, so an outage never stops an operator's database.
    async fn forward_postgres(
        listener: std::sync::Arc<tokio::net::TcpListener>,
        host: String,
        port: u16,
    ) {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (mut client, _) = accepted.unwrap();
                    let host = host.clone();
                    connections.spawn(async move {
                        if let Ok(mut server) = tokio::net::TcpStream::connect((host.as_str(), port)).await {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                        }
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }

    #[tokio::test]
    async fn projection_recovers_after_network_outage() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        let mut endpoint = url::Url::parse(&url).unwrap();
        let host = endpoint.host_str().unwrap().to_owned();
        let port = endpoint.port().unwrap_or(5432);
        let listener =
            std::sync::Arc::new(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
        endpoint.set_host(Some("127.0.0.1")).unwrap();
        endpoint
            .set_port(Some(listener.local_addr().unwrap().port()))
            .unwrap();
        let proxy = tokio::spawn(forward_postgres(listener.clone(), host.clone(), port));
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scope = format!("network-outage-{suffix}");
        let draft = |n: u64| EventDraft {
            scope: scope.clone(),
            aggregate: "thread".into(),
            event_id: format!("event-{n}"),
            idempotency_key: format!("idem-{n}"),
            event_type: "step".into(),
            payload: json!({"n": n}),
            expected_version: n - 1,
        };
        let path = db_path();
        let mut ledger = ResilientLedger::open(&path, Some(endpoint.to_string())).unwrap();
        assert_eq!(
            ledger.append(draft(1)).await.unwrap().mirror,
            MirrorState::Synchronized
        );
        proxy.abort();
        let _ = proxy.await;
        // Reject new connections during the outage and close existing forwarding tasks.
        let reject = tokio::spawn({
            let listener = listener.clone();
            async move {
                loop {
                    drop(listener.accept().await.unwrap());
                }
            }
        });
        let appended = ledger.append(draft(2)).await.unwrap();
        assert_eq!(appended.mirror, MirrorState::Pending);
        assert_eq!(ledger.pending_count().unwrap(), 1);
        assert_eq!(ledger.read_local(&scope, "thread", 0, 10).unwrap().len(), 2);
        reject.abort();
        let _ = reject.await;
        let proxy = tokio::spawn(forward_postgres(listener, host, port));
        let mut recovered = false;
        for _ in 0..40 {
            if ledger.flush_outbox(100).await.is_ok() && ledger.pending_count().unwrap() == 0 {
                recovered = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        assert!(recovered, "outbox must drain after the network returns");
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        let events = pg.read(&scope, "thread", 0, 10).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1], appended.event);
        let pool = sqlx::PgPool::connect(&url).await.unwrap();
        delete_postgres_scope(&pool, &scope).await;
        drop(ledger);
        drop(pg);
        proxy.abort();
        let _ = proxy.await;
        std::fs::remove_file(path).unwrap();
    }

    async fn control_postgres(action: &str) {
        if let Ok(control) = std::env::var("VECTORA_TEST_RESTART_CONTROL") {
            let token =
                std::env::var("VECTORA_TEST_RESTART_TOKEN").expect("restart token required");
            let response = reqwest::Client::new()
                .post(format!("{control}/{action}/postgres"))
                .header("x-test-control-token", token)
                .timeout(std::time::Duration::from_secs(40))
                .send()
                .await
                .expect("local PostgreSQL control failed");
            assert!(
                response.status().is_success(),
                "local PostgreSQL control rejected"
            );
        } else {
            let status = std::process::Command::new("podman")
                .args([action, "vectora-engine-pg-test"])
                .status()
                .expect("podman is required for service restart tests");
            assert!(status.success(), "podman {action} failed");
        }
    }

    #[tokio::test]
    async fn projection_resumes_after_postgres_is_stopped_and_started() {
        let Ok(url) = std::env::var("VECTORA_TEST_POSTGRES_URL") else {
            return;
        };
        if std::env::var("VECTORA_TEST_RESTART_CONTROL").is_err()
            && std::env::var("VECTORA_TEST_PODMAN_RESTART").is_err()
        {
            return;
        }
        if std::env::var("VECTORA_TEST_RESTART_CONTROL").is_err() {
            // `podman stop` deletes a container created with auto-remove, which
            // would destroy the operator's service instead of pausing it.
            let auto_remove = std::process::Command::new("podman")
                .args([
                    "inspect",
                    "--format",
                    "{{.HostConfig.AutoRemove}}",
                    "vectora-engine-pg-test",
                ])
                .output()
                .expect("podman is required for service restart tests");
            if String::from_utf8_lossy(&auto_remove.stdout).trim() != "false" {
                return;
            }
        }
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string();
        let scope = format!("outage-{suffix}");
        let draft = |n: u64| EventDraft {
            scope: scope.clone(),
            aggregate: "thread".into(),
            event_id: format!("event-{n}-{suffix}"),
            idempotency_key: format!("idem-{n}-{suffix}"),
            event_type: "step".into(),
            payload: json!({"n": n}),
            expected_version: n - 1,
        };
        let path = db_path();
        let mut ledger = ResilientLedger::open(&path, Some(url.clone())).unwrap();
        assert_eq!(
            ledger.append(draft(1)).await.unwrap().mirror,
            MirrorState::Synchronized
        );

        control_postgres("stop").await;
        let during_outage = ledger.append(draft(2)).await.unwrap();
        assert_eq!(during_outage.mirror, MirrorState::Pending);
        assert_eq!(ledger.pending_count().unwrap(), 1);
        assert_eq!(
            ledger.read_local(&scope, "thread", 0, 10).unwrap().len(),
            2,
            "the local commit must not depend on PostgreSQL"
        );

        control_postgres("start").await;
        let mut recovered = false;
        for _ in 0..40 {
            if ledger.flush_outbox(100).await.is_ok() && ledger.pending_count().unwrap() == 0 {
                recovered = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        assert!(recovered, "outbox must drain after PostgreSQL returns");
        let pg = PostgresLedger::connect(&url, 2).await.unwrap();
        let projected = pg.read(&scope, "thread", 0, 10).await.unwrap();
        assert_eq!(
            projected.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(projected[1], during_outage.event);
        drop(ledger);
        drop(pg);
        std::fs::remove_file(path).unwrap();
    }
}
