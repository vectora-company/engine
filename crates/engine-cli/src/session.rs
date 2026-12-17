//! Local session history stored through the Engine SQLite ledger.
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use vectora_engine::{
    chat::Message,
    storage::sqlite::{
        EventDraft, SqliteLedger,
        sessions::{SessionEntry, SessionInfo},
    },
};

const SCOPE: &str = "engine-cli";

fn directory(config: &Path) -> PathBuf {
    config
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("sessions")
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

fn new_id() -> Result<String, Box<dyn Error>> {
    Ok(format!(
        "{:x}-{:x}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        std::process::id()
    ))
}

pub(crate) struct Session {
    id: String,
    ledger: SqliteLedger,
    messages: Vec<Message>,
    version: u64,
}

impl Session {
    pub(crate) fn open(config: &Path, resume: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let dir = directory(config);
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let id = match resume {
            Some(id) if valid_id(id) => id.to_owned(),
            Some(_) => return Err("invalid session id".into()),
            None => new_id()?,
        };
        let path = dir.join(format!("{id}.sqlite3"));
        if resume.is_some() && !path.is_file() {
            return Err("session not found".into());
        }
        let mut ledger = SqliteLedger::open_persistent(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        let mut messages = Vec::new();
        let mut version = 0;
        loop {
            let events = ledger.session_history(SCOPE, &id, version, 1000)?;
            if events.is_empty() {
                break;
            }
            for event in events {
                if let SessionEntry::Messages {
                    messages: batch, ..
                } = event.entry
                {
                    messages.extend(batch);
                }
                version = event.sequence;
            }
        }
        if version == 0 {
            let title = messages
                .iter()
                .find_map(|m| match (&m.role, &m.content) {
                    (
                        vectora_engine::chat::MessageRole::User,
                        vectora_engine::chat::MessageContent::Text(text),
                    ) => Some(text.chars().take(60).collect()),
                    _ => None,
                })
                .unwrap_or_else(|| "Sem título".into());
            if version == 0 {
                version = ledger
                    .create_session(SessionInfo {
                        scope: SCOPE.into(),
                        session_id: id.clone(),
                        title,
                    })?
                    .sequence;
            }
        }
        // Each legacy batch has a stable key, so an interrupted import resumes safely.
        let mut legacy_version = 0;
        loop {
            let events = ledger.read(SCOPE, &id, legacy_version, 1000)?;
            if events.is_empty() {
                break;
            }
            for event in events {
                let batch: Vec<Message> = serde_json::from_value(event.payload)?;
                let record = ledger.append_session(
                    SCOPE,
                    &id,
                    event.sequence,
                    &format!("legacy-import-{}", event.sequence),
                    SessionEntry::Messages {
                        run_id: None,
                        messages: batch.clone(),
                    },
                )?;
                if record.sequence > version {
                    messages.extend(batch);
                    version = record.sequence;
                }
                legacy_version = event.sequence;
            }
        }
        Ok(Self {
            id,
            ledger,
            messages,
            version,
        })
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub(crate) fn append(&mut self, messages: &[Message]) -> Result<(), Box<dyn Error>> {
        let key = format!("turn-{}", self.version + 1);
        let event = self.ledger.append_session(
            SCOPE,
            &self.id,
            self.version,
            &key,
            SessionEntry::Messages {
                run_id: None,
                messages: messages.to_vec(),
            },
        )?;
        self.version = event.sequence;
        self.messages.extend_from_slice(messages);
        Ok(())
    }

    pub(crate) fn record_projection(
        &mut self,
        projection: &vectora_engine::context_window::ContextProjection,
    ) -> Result<(), Box<dyn Error>> {
        let payload = serde_json::to_value(projection)?;
        let key = format!(
            "context:{}:{}:{}:{}",
            self.id,
            projection.source_digest,
            projection.budget.window_tokens,
            projection.budget.reserved_output_tokens
        );
        self.ledger.append(EventDraft {
            scope: SCOPE.into(),
            aggregate: key.clone(),
            event_id: key.clone(),
            idempotency_key: key,
            event_type: "context_projection.v1".into(),
            payload,
            expected_version: 0,
        })?;
        Ok(())
    }
}

pub(crate) fn list(config: &Path) -> Result<Vec<(String, String)>, Box<dyn Error>> {
    let dir = directory(config);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut sessions = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().and_then(|v| v.to_str()) != Some("sqlite3") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|v| v.to_str())
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        let ledger = SqliteLedger::open_persistent(&path)?;
        let records = ledger.session_history(SCOPE, id, 0, 1000)?;
        let messages: Vec<Message> = if records.is_empty() {
            let events = ledger.read(SCOPE, id, 0, 1)?;
            let Some(event) = events.first() else {
                continue;
            };
            serde_json::from_value(event.payload.clone())?
        } else {
            records
                .into_iter()
                .filter_map(|record| match record.entry {
                    SessionEntry::Messages { messages, .. } => Some(messages),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        if messages.is_empty() {
            continue;
        }
        let title = messages
            .iter()
            .find_map(|m| {
                if m.role == vectora_engine::chat::MessageRole::User
                    && let vectora_engine::chat::MessageContent::Text(text) = &m.content
                {
                    return Some(text.chars().take(60).collect::<String>());
                }
                None
            })
            .unwrap_or_else(|| "Sem título".into());
        sessions.push((id.to_owned(), title));
    }
    sessions.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(sessions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectora_engine::chat::MessageRole;

    #[test]
    fn persists_and_resumes_only_completed_turns() {
        let root = std::env::temp_dir().join(format!("engine-cli-test-{}", new_id().unwrap()));
        let config = root.join("config.json");
        let mut session = Session::open(&config, None).unwrap();
        let id = session.id().to_owned();
        let messages = vec![
            Message::text(MessageRole::User, "Olá"),
            Message::text(MessageRole::Assistant, "Olá!"),
        ];
        assert!(list(&config).unwrap().is_empty());
        session.append(&messages).unwrap();
        drop(session);
        let resumed = Session::open(&config, Some(&id)).unwrap();
        assert_eq!(resumed.messages().len(), 2);
        assert_eq!(list(&config).unwrap(), vec![(id, "Olá".into())]);
        assert!(Session::open(&config, Some("../escape")).is_err());
        drop(resumed);
        fs::remove_dir_all(root).unwrap();
    }
}
