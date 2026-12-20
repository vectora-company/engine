//! File-backed SQLite conformance across independent OS processes.
use serde_json::json;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use vectora_engine::storage::sqlite::{EventDraft, LedgerError, SqliteLedger};

fn draft(id: &str, version: u64) -> EventDraft {
    EventDraft {
        scope: "scope".into(),
        aggregate: "run".into(),
        event_id: id.into(),
        idempotency_key: id.into(),
        event_type: "test".into(),
        payload: json!({"id":id}),
        expected_version: version,
    }
}
fn directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "engine-sqlite-process-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    path
}
#[test]
#[ignore = "subprocess helper"]
fn sqlite_child() {
    let path = std::env::var_os("ENGINE_SQLITE_TEST_PATH").unwrap();
    let mode = std::env::var("ENGINE_SQLITE_TEST_MODE").unwrap();
    if mode == "interrupt" {
        let connection = rusqlite::Connection::open(path).unwrap();
        connection
            .execute_batch("BEGIN IMMEDIATE; UPDATE ve_ledger_events SET payload='null';")
            .unwrap();
        // Exit without committing or running destructors.
        std::process::exit(0);
    }
    let mut ledger = SqliteLedger::open_persistent(path).unwrap();
    match ledger.append(draft(&mode, 0)) {
        Ok(_) => std::process::exit(10),
        Err(LedgerError::VersionConflict) => std::process::exit(11),
        Err(e) => panic!("unexpected append error: {e}"),
    }
}
fn child(path: &std::path::Path, mode: &str) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "sqlite_child", "--nocapture"])
        .env("ENGINE_SQLITE_TEST_PATH", path)
        .env("ENGINE_SQLITE_TEST_MODE", mode)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}
#[test]
fn competing_processes_and_interrupted_transaction_recover() {
    let dir = directory();
    let path = dir.join("ledger.sqlite3");
    drop(SqliteLedger::open_persistent(&path).unwrap());
    let mut a = child(&path, "a");
    let mut b = child(&path, "b");
    let mut codes = [
        a.wait().unwrap().code().unwrap(),
        b.wait().unwrap().code().unwrap(),
    ];
    codes.sort();
    assert_eq!(codes, [10, 11]);
    assert!(child(&path, "interrupt").wait().unwrap().success());
    let ledger = SqliteLedger::open_persistent(&path).unwrap();
    let events = ledger.read("scope", "run", 0, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload["id"], events[0].event_id);
    drop(ledger);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn backup_restores_committed_state_after_process_interruption() {
    let dir = directory();
    let path = dir.join("ledger.sqlite3");
    let backup = dir.join("backup.sqlite3");
    let restored = dir.join("restored.sqlite3");
    let mut ledger = SqliteLedger::open_persistent(&path).unwrap();
    ledger.append(draft("committed", 0)).unwrap();
    assert!(child(&path, "interrupt").wait().unwrap().success());
    let report = ledger.backup_online(&backup).unwrap();
    assert_eq!(report.events, 1);
    ledger.append(draft("after-backup", 1)).unwrap();
    drop(ledger);
    SqliteLedger::restore(&backup, &restored, false).unwrap();
    let recovered = SqliteLedger::open_persistent(&restored).unwrap();
    let events = recovered.read("scope", "run", 0, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_id, "committed");
    assert_eq!(events[0].payload, json!({"id": "committed"}));
    drop(recovered);
    std::fs::remove_dir_all(dir).unwrap();
}
