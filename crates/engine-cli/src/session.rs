//! Shared, scoped sessions backed by the Engine SQLite ledger.
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use vectora_engine::{
    chat::{Message, MessageRole},
    storage::sqlite::{
        EventDraft, SqliteLedger,
        sessions::{SessionEntry, SessionInfo},
    },
};

const DEFAULT_SCOPE: &str = "engine-cli";

fn legacy_directory(config: &Path) -> PathBuf {
    config
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("sessions")
}

fn settings(config: &Path) -> (PathBuf, String) {
    let path = env::var_os("ENGINE_SESSION_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            config
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("sessions.sqlite3")
        });
    let scope = env::var("ENGINE_SESSION_SCOPE").unwrap_or_else(|_| DEFAULT_SCOPE.into());
    (path, scope)
}

fn new_id() -> Result<String, Box<dyn Error>> {
    Ok(format!(
        "{:x}-{:x}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        std::process::id()
    ))
}

fn valid_legacy_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

fn title(messages: &[Message]) -> String {
    messages
        .iter()
        .find_map(|message| {
            if message.role == MessageRole::User
                && let vectora_engine::chat::MessageContent::Text(text) = &message.content
            {
                return Some(text.chars().take(60).collect());
            }
            None
        })
        .unwrap_or_else(|| "Sem título".into())
}

fn open_ledger(path: &Path) -> Result<SqliteLedger, Box<dyn Error>> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let existed = path.exists();
    let ledger = SqliteLedger::open_persistent(path)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(ledger)
}

// Legacy databases remain untouched. Stable keys allow an interrupted import
// to be repeated without duplicating messages.
fn import_legacy(
    ledger: &mut SqliteLedger,
    config: &Path,
    scope: &str,
    id: &str,
) -> Result<(), Box<dyn Error>> {
    if scope != DEFAULT_SCOPE || !valid_legacy_id(id) {
        return Ok(());
    }
    let path = legacy_directory(config).join(format!("{id}.sqlite3"));
    if !path.is_file() {
        return Ok(());
    }
    let legacy = SqliteLedger::open_persistent(path)?;
    let mut entries = Vec::new();
    let mut info = None;
    let mut cursor = 0;
    loop {
        let page = legacy.session_history(DEFAULT_SCOPE, id, cursor, 1000)?;
        if page.is_empty() {
            break;
        }
        for record in page {
            cursor = record.sequence;
            match record.entry {
                SessionEntry::Created { info: original } => info = Some(original),
                entry => entries.push((record.sequence, entry)),
            }
        }
    }
    if cursor == 0 {
        loop {
            let page = legacy.read(DEFAULT_SCOPE, id, cursor, 1000)?;
            if page.is_empty() {
                break;
            }
            for event in page {
                cursor = event.sequence;
                entries.push((
                    event.sequence + 1,
                    SessionEntry::Messages {
                        run_id: None,
                        messages: serde_json::from_value::<Vec<Message>>(event.payload)?,
                    },
                ));
            }
        }
    }
    let imported_title = info.map(|original| original.title).unwrap_or_else(|| {
        let messages = entries
            .iter()
            .flat_map(|(_, entry)| match entry {
                SessionEntry::Messages { messages, .. }
                | SessionEntry::TurnFinished { messages, .. } => messages.clone(),
                SessionEntry::TurnStarted { message, .. } => vec![message.clone()],
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        title(&messages)
    });
    ledger.create_session(SessionInfo {
        scope: scope.into(),
        session_id: id.into(),
        title: imported_title,
    })?;
    for (sequence, entry) in entries {
        ledger.append_session(
            scope,
            id,
            sequence - 1,
            &format!("legacy-import-v1-{sequence}"),
            entry,
        )?;
    }
    Ok(())
}

pub(crate) struct Session {
    id: String,
    scope: String,
    path: PathBuf,
    ledger: SqliteLedger,
    messages: Vec<Message>,
    version: u64,
    active: Option<String>,
}

impl Session {
    pub(crate) fn open(config: &Path, resume: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let (path, scope) = settings(config);
        Self::open_at(config, &path, &scope, resume)
    }

    fn open_at(
        config: &Path,
        path: &Path,
        scope: &str,
        resume: Option<&str>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut ledger = open_ledger(path)?;
        let id = match resume {
            Some(id) => {
                import_legacy(&mut ledger, config, scope, id)?;
                if ledger.session_history(scope, id, 0, 1)?.is_empty() {
                    return Err("sessão não encontrada neste escopo".into());
                }
                id.to_owned()
            }
            None => {
                let id = new_id()?;
                ledger.create_session(SessionInfo {
                    scope: scope.into(),
                    session_id: id.clone(),
                    title: String::new(),
                })?;
                id
            }
        };
        let mut session = Self {
            id,
            scope: scope.into(),
            path: path.to_owned(),
            ledger,
            messages: Vec::new(),
            version: 0,
            active: None,
        };
        loop {
            let page = session.ledger.session_history(
                &session.scope,
                &session.id,
                session.version,
                1000,
            )?;
            if page.is_empty() {
                break;
            }
            for record in page {
                session.version = record.sequence;
                match record.entry {
                    SessionEntry::Messages { messages, .. } => session.messages.extend(messages),
                    SessionEntry::TurnStarted { run_id, message } => {
                        session.active = Some(run_id);
                        session.messages.push(message);
                    }
                    SessionEntry::RunStarted { run_id } => session.active = Some(run_id),
                    SessionEntry::TurnFinished { messages, .. } => {
                        session.messages.extend(messages);
                        session.active = None;
                    }
                    SessionEntry::RunFinished { .. } => session.active = None,
                    SessionEntry::Created { .. } => {}
                }
            }
        }
        Ok(session)
    }

    pub(crate) fn loop_store(
        &self,
    ) -> Result<vectora_engine::storage::sqlite_loop::SqliteModelToolLoopStore, Box<dyn Error>>
    {
        Ok(
            vectora_engine::storage::sqlite_loop::SqliteModelToolLoopStore::open(
                &self.path,
                &self.scope,
            )?,
        )
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn messages(&self) -> &[Message] {
        &self.messages
    }
    pub(crate) fn active_run(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub(crate) fn start_turn(&mut self, prompt: &str) -> Result<(), Box<dyn Error>> {
        if let Some(run) = &self.active {
            return Err(format!(
                "turno {run} pendente; reconcilie seus efeitos antes de encerrar a sessão ativa"
            )
            .into());
        }
        let run_id = new_id()?;
        let message = Message::text(MessageRole::User, prompt);
        let record = self.ledger.append_session(
            &self.scope,
            &self.id,
            self.version,
            &format!("start-{run_id}"),
            SessionEntry::TurnStarted {
                run_id: run_id.clone(),
                message: message.clone(),
            },
        )?;
        self.version = record.sequence;
        self.active = Some(run_id);
        self.messages.push(message);
        Ok(())
    }

    pub(crate) fn finish_turn(&mut self, messages: &[Message]) -> Result<(), Box<dyn Error>> {
        let run_id = self.active.as_ref().ok_or("nenhum turno ativo")?;
        let record = self.ledger.append_session(
            &self.scope,
            &self.id,
            self.version,
            &format!("finish-{run_id}"),
            SessionEntry::TurnFinished {
                run_id: run_id.clone(),
                messages: messages.to_vec(),
                outcome: "completed".into(),
            },
        )?;
        self.version = record.sequence;
        self.messages.extend_from_slice(messages);
        self.active = None;
        Ok(())
    }

    /// The operator must reconcile external effects before calling this.
    pub(crate) fn abandon_turn(&mut self, run_id: &str) -> Result<(), Box<dyn Error>> {
        if self.active.as_deref() != Some(run_id) {
            return Err("turno ativo não corresponde ao informado".into());
        }
        let record = self.ledger.append_session(
            &self.scope,
            &self.id,
            self.version,
            &format!("abandon-{run_id}"),
            SessionEntry::RunFinished {
                run_id: run_id.into(),
                outcome: "abandoned_after_reconciliation".into(),
            },
        )?;
        self.version = record.sequence;
        self.active = None;
        Ok(())
    }

    pub(crate) fn record_projection(
        &mut self,
        snapshot: &vectora_engine::context_window::ContextSnapshot,
    ) -> Result<(), Box<dyn Error>> {
        let projection = &snapshot.projection;
        let key = format!(
            "context:{}:{}:{}:{}",
            self.id,
            projection.source_digest,
            projection.budget.window_tokens,
            projection.budget.reserved_output_tokens
        );
        self.ledger.append(EventDraft {
            scope: self.scope.clone(),
            aggregate: key.clone(),
            event_id: key.clone(),
            idempotency_key: key,
            event_type: "context_snapshot.v1".into(),
            payload: serde_json::to_value(snapshot)?,
            expected_version: 0,
        })?;
        Ok(())
    }
}

pub(crate) fn list(config: &Path) -> Result<Vec<(String, String)>, Box<dyn Error>> {
    let (path, scope) = settings(config);
    let mut ledger = open_ledger(&path)?;
    if scope == DEFAULT_SCOPE && legacy_directory(config).is_dir() {
        for entry in fs::read_dir(legacy_directory(config))? {
            let path = entry?.path();
            if path.extension().and_then(|v| v.to_str()) != Some("sqlite3") {
                continue;
            }
            if let Some(id) = path
                .file_stem()
                .and_then(|v| v.to_str())
                .filter(|id| valid_legacy_id(id))
            {
                import_legacy(&mut ledger, config, &scope, id)?;
            }
        }
    }
    Ok(ledger
        .list_sessions(&scope)?
        .into_iter()
        .map(|info| (info.session_id, info.title))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_legacy_history_once_without_deleting_source() {
        let root = env::temp_dir().join(format!("engine-import-{}", new_id().unwrap()));
        let config = root.join("config.json");
        let dir = legacy_directory(&config);
        fs::create_dir_all(&dir).unwrap();
        let id = "abc-123";
        let source = dir.join(format!("{id}.sqlite3"));
        let mut old = SqliteLedger::open_persistent(&source).unwrap();
        old.create_session(SessionInfo {
            scope: DEFAULT_SCOPE.into(),
            session_id: id.into(),
            title: "hello".into(),
        })
        .unwrap();
        old.append_session(
            DEFAULT_SCOPE,
            id,
            1,
            "old",
            SessionEntry::Messages {
                run_id: None,
                messages: vec![
                    Message::text(MessageRole::User, "hello"),
                    Message::text(MessageRole::Assistant, "world"),
                ],
            },
        )
        .unwrap();
        drop(old);
        let target = root.join("shared.sqlite3");
        let mut imported = Session::open_at(&config, &target, DEFAULT_SCOPE, Some(id)).unwrap();
        assert_eq!(imported.messages().len(), 2);
        imported.start_turn("next").unwrap();
        drop(imported);
        let reopened = Session::open_at(&config, &target, DEFAULT_SCOPE, Some(id)).unwrap();
        assert_eq!(reopened.messages().len(), 3);
        assert!(source.exists());
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_sessions_resume_and_reconcile_without_replaying() {
        let root = env::temp_dir().join(format!("engine-shared-session-{}", new_id().unwrap()));
        let config = root.join("config.json");
        let path = root.join("shared.sqlite3");
        let mut cli = Session::open_at(&config, &path, "team", None).unwrap();
        let id = cli.id().to_owned();
        cli.start_turn("hello").unwrap();
        let run = cli.active.clone().unwrap();
        let server = SqliteLedger::open_persistent(&path).unwrap();
        let records = server.session_history("team", &id, 0, 10).unwrap();
        assert!(
            matches!(&records[1].entry, SessionEntry::TurnStarted { run_id, .. } if run_id == &run)
        );
        assert!(
            server
                .session_history("other", &id, 0, 10)
                .unwrap()
                .is_empty()
        );
        drop(cli);
        let mut resumed = Session::open_at(&config, &path, "team", Some(&id)).unwrap();
        assert_eq!(resumed.messages().len(), 1);
        assert!(resumed.start_turn("duplicate").is_err());
        assert!(resumed.abandon_turn("wrong").is_err());
        resumed.abandon_turn(&run).unwrap();
        resumed.start_turn("next").unwrap();
        resumed
            .finish_turn(&[Message::text(MessageRole::Assistant, "done")])
            .unwrap();
        drop(resumed);
        let reopened = Session::open_at(&config, &path, "team", Some(&id)).unwrap();
        assert_eq!(reopened.messages().len(), 3);
        assert!(reopened.active.is_none());
        drop(reopened);
        drop(server);
        fs::remove_dir_all(root).unwrap();
    }
}
