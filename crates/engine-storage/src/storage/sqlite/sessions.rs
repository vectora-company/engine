//! Scoped durable sessions over the SQLite ledger.
use super::{EventDraft, LedgerError, SqliteLedger};
use engine_chat::chat::Message;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionInfo {
    pub scope: String,
    pub session_id: String,
    pub title: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEntry {
    Created {
        info: SessionInfo,
    },
    Messages {
        run_id: Option<String>,
        messages: Vec<Message>,
    },
    /// Persist the user message and claim the session in one ledger append.
    TurnStarted {
        run_id: String,
        message: Message,
    },
    /// Persist the completed output and release the session in one append.
    TurnFinished {
        run_id: String,
        messages: Vec<Message>,
        outcome: String,
    },
    RunStarted {
        run_id: String,
    },
    RunFinished {
        run_id: String,
        outcome: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SessionRecord {
    pub sequence: u64,
    pub entry: SessionEntry,
}

fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
fn aggregate(id: &str) -> String {
    format!("durable_session:{id}")
}

impl SqliteLedger {
    pub fn create_session(&mut self, info: SessionInfo) -> Result<SessionRecord, LedgerError> {
        if !valid(&info.scope) || !valid(&info.session_id) || info.title.len() > 1024 {
            return Err(LedgerError::InvalidInput);
        }
        let entry = SessionEntry::Created { info: info.clone() };
        self.write_session_entry(&info.scope, &info.session_id, 0, "created", entry)
    }

    /// Append with optimistic concurrency. A repeated key and payload is idempotent.
    pub fn append_session(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        key: &str,
        entry: SessionEntry,
    ) -> Result<SessionRecord, LedgerError> {
        if matches!(entry, SessionEntry::Created { .. }) || expected == 0 {
            return Err(LedgerError::InvalidInput);
        }
        // A session must exist in this scope before it can receive entries.
        if self.session_history(scope, id, 0, 1)?.is_empty() {
            return Err(LedgerError::InvalidInput);
        }
        match &entry {
            SessionEntry::Messages { messages, run_id }
                if messages.is_empty() || run_id.as_deref().is_some_and(|s| !valid(s)) =>
            {
                return Err(LedgerError::InvalidInput);
            }
            SessionEntry::RunStarted { run_id } | SessionEntry::RunFinished { run_id, .. }
                if !valid(run_id) =>
            {
                return Err(LedgerError::InvalidInput);
            }
            SessionEntry::TurnStarted { run_id, message }
                if !valid(run_id) || message.role != engine_chat::chat::MessageRole::User =>
            {
                return Err(LedgerError::InvalidInput);
            }
            SessionEntry::TurnFinished {
                run_id, outcome, ..
            } if !valid(run_id) || !valid(outcome) => {
                return Err(LedgerError::InvalidInput);
            }
            _ => {}
        }
        let mut cursor = 0;
        let mut active: Option<String> = None;
        loop {
            let page = self.session_history(scope, id, cursor, 1000)?;
            if page.is_empty() {
                break;
            }
            for record in page {
                cursor = record.sequence;
                match record.entry {
                    SessionEntry::RunStarted { run_id }
                    | SessionEntry::TurnStarted { run_id, .. } => active = Some(run_id),
                    SessionEntry::RunFinished { .. } | SessionEntry::TurnFinished { .. } => {
                        active = None
                    }
                    _ => {}
                }
            }
        }
        // Let the ledger resolve retries against earlier versions.
        if cursor == expected {
            match &entry {
                SessionEntry::RunStarted { .. } | SessionEntry::TurnStarted { .. }
                    if active.is_some() =>
                {
                    return Err(LedgerError::VersionConflict);
                }
                SessionEntry::RunFinished { run_id, .. }
                | SessionEntry::TurnFinished { run_id, .. }
                    if active.as_ref() != Some(run_id) =>
                {
                    return Err(LedgerError::VersionConflict);
                }
                SessionEntry::Messages { run_id, .. } if run_id.as_ref() != active.as_ref() => {
                    return Err(LedgerError::VersionConflict);
                }
                _ => {}
            }
        }
        self.write_session_entry(scope, id, expected, key, entry)
    }

    fn write_session_entry(
        &mut self,
        scope: &str,
        id: &str,
        expected: u64,
        key: &str,
        entry: SessionEntry,
    ) -> Result<SessionRecord, LedgerError> {
        if !valid(scope) || !valid(id) || !valid(key) {
            return Err(LedgerError::InvalidInput);
        }
        let identity = blake3::hash(
            &serde_json::to_vec(&(scope, id, key)).map_err(|_| LedgerError::InvalidInput)?,
        )
        .to_hex()
        .to_string();
        let event = self.append(EventDraft {
            scope: scope.into(),
            aggregate: aggregate(id),
            event_id: identity.clone(),
            idempotency_key: identity,
            event_type: "durable_session.v1".into(),
            payload: serde_json::to_value(entry).map_err(|_| LedgerError::InvalidInput)?,
            expected_version: expected,
        })?;
        Ok(SessionRecord {
            sequence: event.sequence,
            entry: serde_json::from_value(event.payload).map_err(|_| LedgerError::Storage)?,
        })
    }

    pub fn session_history(
        &self,
        scope: &str,
        id: &str,
        after: u64,
        limit: u32,
    ) -> Result<Vec<SessionRecord>, LedgerError> {
        if !valid(id) {
            return Err(LedgerError::InvalidInput);
        }
        self.read(scope, &aggregate(id), after, limit)?
            .into_iter()
            .map(|event| {
                if event.event_type != "durable_session.v1" {
                    return Err(LedgerError::Storage);
                }
                Ok(SessionRecord {
                    sequence: event.sequence,
                    entry: serde_json::from_value(event.payload)
                        .map_err(|_| LedgerError::Storage)?,
                })
            })
            .collect()
    }

    pub fn list_sessions(&self, scope: &str) -> Result<Vec<SessionInfo>, LedgerError> {
        if !valid(scope) {
            return Err(LedgerError::InvalidInput);
        }
        let mut query = self.connection.prepare("SELECT payload FROM ve_ledger_events WHERE scope=?1 AND event_type='durable_session.v1' AND sequence=1 ORDER BY aggregate_id")?;
        let rows = query.query_map([scope], |r| r.get::<_, String>(0))?;
        let mut sessions = Vec::new();
        for row in rows {
            match serde_json::from_str::<SessionEntry>(&row?).map_err(|_| LedgerError::Storage)? {
                SessionEntry::Created { mut info } if info.scope == scope => {
                    if info.title.is_empty() {
                        let mut cursor = 0;
                        'history: loop {
                            let page =
                                self.session_history(scope, &info.session_id, cursor, 1000)?;
                            if page.is_empty() {
                                break;
                            }
                            for record in page {
                                cursor = record.sequence;
                                let messages = match record.entry {
                                    SessionEntry::TurnStarted { message, .. } => vec![message],
                                    SessionEntry::Messages { messages, .. } => messages,
                                    _ => continue,
                                };
                                for message in messages {
                                    if message.role == engine_chat::chat::MessageRole::User
                                        && let engine_chat::chat::MessageContent::Text(text) =
                                            message.content
                                    {
                                        info.title = text.chars().take(60).collect();
                                        break 'history;
                                    }
                                }
                            }
                        }
                        if info.title.is_empty() {
                            info.title = "Sem título".into();
                        }
                    }
                    sessions.push(info);
                }
                _ => return Err(LedgerError::Storage),
            }
        }
        Ok(sessions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_chat::chat::MessageRole;

    #[test]
    fn turns_are_atomic_scoped_and_retryable_across_connections() {
        let path = std::env::temp_dir().join(format!(
            "engine-turns-{}-{}.sqlite3",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut first = SqliteLedger::open_persistent(&path).unwrap();
        let mut second = SqliteLedger::open_persistent(&path).unwrap();
        first
            .create_session(SessionInfo {
                scope: "team".into(),
                session_id: "s".into(),
                title: String::new(),
            })
            .unwrap();
        let start = SessionEntry::TurnStarted {
            run_id: "r".into(),
            message: Message::text(MessageRole::User, "hello"),
        };
        assert_eq!(
            first
                .append_session("team", "s", 1, "start", start.clone())
                .unwrap()
                .sequence,
            2
        );
        assert_eq!(
            second
                .append_session("team", "s", 1, "start", start)
                .unwrap()
                .sequence,
            2
        );
        assert!(matches!(
            second.append_session(
                "team",
                "s",
                1,
                "other",
                SessionEntry::RunStarted {
                    run_id: "other".into()
                }
            ),
            Err(LedgerError::VersionConflict)
        ));
        assert!(
            second
                .append_session(
                    "team",
                    "s",
                    2,
                    "bad",
                    SessionEntry::TurnFinished {
                        run_id: "other".into(),
                        messages: vec![],
                        outcome: "completed".into()
                    }
                )
                .is_err()
        );
        assert!(
            second
                .append_session(
                    "other",
                    "s",
                    2,
                    "bad",
                    SessionEntry::RunFinished {
                        run_id: "r".into(),
                        outcome: "completed".into()
                    }
                )
                .is_err()
        );
        let finish = SessionEntry::TurnFinished {
            run_id: "r".into(),
            messages: vec![Message::text(MessageRole::Assistant, "done")],
            outcome: "completed".into(),
        };
        assert_eq!(
            second
                .append_session("team", "s", 2, "finish", finish.clone())
                .unwrap()
                .sequence,
            3
        );
        assert_eq!(
            first
                .append_session("team", "s", 2, "finish", finish)
                .unwrap()
                .sequence,
            3
        );
        assert_eq!(first.list_sessions("team").unwrap()[0].title, "hello");
        assert!(first.list_sessions("other").unwrap().is_empty());
        drop((first, second));
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn scoped_versioned_sessions_replay_and_reject_conflicts() {
        let path = std::env::temp_dir().join(format!(
            "engine-sessions-{}-{}.sqlite3",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut ledger = SqliteLedger::open_persistent(&path).unwrap();
        let info = SessionInfo {
            scope: "a".into(),
            session_id: "s".into(),
            title: "test".into(),
        };
        assert_eq!(ledger.create_session(info.clone()).unwrap().sequence, 1);
        assert_eq!(ledger.create_session(info).unwrap().sequence, 1);
        let entry = SessionEntry::Messages {
            run_id: None,
            messages: vec![Message::text(MessageRole::User, "hello")],
        };
        assert_eq!(
            ledger
                .append_session("a", "s", 1, "m", entry.clone())
                .unwrap()
                .sequence,
            2
        );
        assert_eq!(
            ledger
                .append_session("a", "s", 1, "m", entry.clone())
                .unwrap()
                .sequence,
            2
        );
        assert!(matches!(
            ledger.append_session("a", "s", 1, "other", entry.clone()),
            Err(LedgerError::VersionConflict)
        ));
        assert!(ledger.append_session("b", "s", 1, "m", entry).is_err());
        assert!(ledger.list_sessions("b").unwrap().is_empty());
        assert_eq!(ledger.session_history("a", "s", 1, 10).unwrap().len(), 1);
        assert_eq!(
            ledger
                .append_session(
                    "a",
                    "s",
                    2,
                    "start",
                    SessionEntry::RunStarted { run_id: "r".into() }
                )
                .unwrap()
                .sequence,
            3
        );
        assert!(
            ledger
                .append_session(
                    "a",
                    "s",
                    3,
                    "other",
                    SessionEntry::RunStarted {
                        run_id: "other".into()
                    }
                )
                .is_err()
        );
        assert!(
            ledger
                .append_session(
                    "a",
                    "s",
                    3,
                    "unrelated",
                    SessionEntry::Messages {
                        run_id: None,
                        messages: vec![Message::text(MessageRole::User, "interrupt")]
                    }
                )
                .is_err()
        );
        assert_eq!(
            ledger
                .append_session(
                    "a",
                    "s",
                    3,
                    "finish",
                    SessionEntry::RunFinished {
                        run_id: "r".into(),
                        outcome: "completed".into()
                    }
                )
                .unwrap()
                .sequence,
            4
        );
        drop(ledger);
        let _ = std::fs::remove_file(path);
    }
}
