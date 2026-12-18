//! Scoped MCP registrations imported from the Services catalog.
use super::{LibraryEntry, LibraryKind, ServicesError};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpConnection {
    Http { url: String },
    Stdio { program: String, args: Vec<String> },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpRegistration {
    pub entry_id: String,
    pub slug: String,
    pub version: Option<String>,
    pub connection: McpConnection,
}

pub struct McpRegistry(Connection);

impl McpRegistry {
    pub fn open(path: &Path) -> Result<Self, ServicesError> {
        let db = Connection::open(path).map_err(|_| ServicesError::Transport)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| ServicesError::Transport)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS engine_mcp_catalog (scope TEXT NOT NULL, id TEXT NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(scope,id))")
            .map_err(|_| ServicesError::Transport)?;
        Ok(Self(db))
    }

    /// Registers configuration only. Starting a process remains an explicit host action.
    pub fn install(
        &mut self,
        scope: &str,
        entry: &LibraryEntry,
        allow_process: bool,
    ) -> Result<McpRegistration, ServicesError> {
        if scope.trim().is_empty()
            || scope.len() > 256
            || scope.chars().any(char::is_control)
            || entry.kind != LibraryKind::Mcp
            || entry.origin != "official"
            || entry.id.is_empty()
        {
            return Err(ServicesError::Invalid);
        }
        let field = |name: &str| {
            entry
                .details
                .get(name)
                .and_then(|v| v.as_str())
                .unwrap_or("")
        };
        let connection = match field("transport") {
            "http" => {
                let url =
                    url::Url::parse(field("server_url")).map_err(|_| ServicesError::Invalid)?;
                if !(url.scheme() == "https"
                    || (url.scheme() == "http"
                        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.fragment().is_some()
                {
                    return Err(ServicesError::Invalid);
                }
                McpConnection::Http {
                    url: url.to_string(),
                }
            }
            "stdio" if allow_process => {
                let id = field("package_identifier");
                if id.is_empty()
                    || id.len() > 256
                    || id.starts_with('-')
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"@/._-".contains(&b))
                {
                    return Err(ServicesError::Invalid);
                }
                let (program, args) = match field("runtime_hint") {
                    "npm" | "npx" => ("npx", vec!["-y".into(), id.into()]),
                    "pypi" | "uvx" => ("uvx", vec![id.into()]),
                    "oci" | "docker" => ("docker", vec!["run".into(), "--rm".into(), id.into()]),
                    _ => return Err(ServicesError::Invalid),
                };
                McpConnection::Stdio {
                    program: program.into(),
                    args,
                }
            }
            "stdio" => return Err(ServicesError::Forbidden),
            _ => return Err(ServicesError::Invalid),
        };
        let registration = McpRegistration {
            entry_id: entry.id.clone(),
            slug: entry.slug.clone(),
            version: entry.version.clone(),
            connection,
        };
        let payload = serde_json::to_string(&registration).map_err(|_| ServicesError::Invalid)?;
        self.0
            .execute(
                "INSERT INTO engine_mcp_catalog(scope,id,payload) VALUES(?1,?2,?3)
            ON CONFLICT(scope,id) DO UPDATE SET payload=excluded.payload",
                params![scope, entry.id, payload],
            )
            .map_err(|_| ServicesError::Transport)?;
        Ok(registration)
    }

    /// Import a portable registration without starting its process or contacting
    /// its endpoint. The host must explicitly authorize executable transports.
    pub fn import(
        &mut self,
        scope: &str,
        registrations: &[McpRegistration],
        allow_process: bool,
    ) -> Result<(), ServicesError> {
        if scope.trim().is_empty() || scope.len() > 256 || scope.chars().any(char::is_control) {
            return Err(ServicesError::Invalid);
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut payloads = Vec::new();
        for registration in registrations {
            if registration.entry_id.is_empty()
                || registration.entry_id.len() > 256
                || registration.entry_id.chars().any(char::is_control)
                || !seen.insert(&registration.entry_id)
            {
                return Err(ServicesError::Invalid);
            }
            registration.validate(allow_process)?;
            payloads.push((
                &registration.entry_id,
                serde_json::to_string(registration).map_err(|_| ServicesError::Invalid)?,
            ));
        }
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| ServicesError::Transport)?;
        for (id, payload) in payloads {
            tx.execute(
                "INSERT INTO engine_mcp_catalog(scope,id,payload) VALUES(?1,?2,?3)
                ON CONFLICT(scope,id) DO UPDATE SET payload=excluded.payload",
                params![scope, id, payload],
            )
            .map_err(|_| ServicesError::Transport)?;
        }
        tx.commit().map_err(|_| ServicesError::Transport)?;
        Ok(())
    }

    pub fn list(&self, scope: &str) -> Result<Vec<McpRegistration>, ServicesError> {
        let mut query = self
            .0
            .prepare("SELECT payload FROM engine_mcp_catalog WHERE scope=?1 ORDER BY id")
            .map_err(|_| ServicesError::Transport)?;
        let rows = query
            .query_map([scope], |row| row.get::<_, String>(0))
            .map_err(|_| ServicesError::Transport)?;
        rows.map(|row| {
            let payload = row.map_err(|_| ServicesError::Transport)?;
            serde_json::from_str(&payload).map_err(|_| ServicesError::Response)
        })
        .collect()
    }

    pub fn remove(&mut self, scope: &str, id: &str) -> Result<(), ServicesError> {
        let count = self
            .0
            .execute(
                "DELETE FROM engine_mcp_catalog WHERE scope=?1 AND id=?2",
                params![scope, id],
            )
            .map_err(|_| ServicesError::Transport)?;
        if count == 0 {
            return Err(ServicesError::NotFound);
        }
        Ok(())
    }
}

/// A host explicitly starts a registered connection and supplies any credential.
pub enum RegisteredTransport {
    Http(crate::mcp::HttpTransport),
    Stdio(Box<crate::mcp::StdioTransport>),
}

impl McpRegistration {
    pub(super) fn validate(&self, allow_process: bool) -> Result<(), ServicesError> {
        match &self.connection {
            McpConnection::Http { url } => {
                let parsed = url::Url::parse(url).map_err(|_| ServicesError::Invalid)?;
                if !(parsed.scheme() == "https"
                    || (parsed.scheme() == "http"
                        && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(ServicesError::Invalid);
                }
            }
            McpConnection::Stdio { program, args } => {
                if !allow_process {
                    return Err(ServicesError::Forbidden);
                }
                let valid_id = |id: &str| {
                    !id.is_empty()
                        && id.len() <= 256
                        && !id.starts_with('-')
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"@/._-".contains(&b))
                };
                let valid = match (program.as_str(), args.as_slice()) {
                    ("npx", [flag, id]) => flag == "-y" && valid_id(id),
                    ("uvx", [id]) => valid_id(id),
                    ("docker", [run, rm, id]) => run == "run" && rm == "--rm" && valid_id(id),
                    _ => false,
                };
                if !valid {
                    return Err(ServicesError::Invalid);
                }
            }
        }
        Ok(())
    }

    pub fn connect(
        &self,
        bearer: Option<String>,
        allow_process: bool,
    ) -> Result<RegisteredTransport, ServicesError> {
        self.validate(allow_process)?;
        match &self.connection {
            McpConnection::Http { url } => {
                // Revalidate persisted data before opening a connection.
                let parsed = url::Url::parse(url).map_err(|_| ServicesError::Invalid)?;
                if !(parsed.scheme() == "https"
                    || (parsed.scheme() == "http"
                        && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
                {
                    return Err(ServicesError::Invalid);
                }
                crate::mcp::HttpTransport::new(url, bearer)
                    .map(RegisteredTransport::Http)
                    .map_err(|_| ServicesError::Transport)
            }
            McpConnection::Stdio { program, args } if allow_process => {
                let valid_id = |id: &str| {
                    !id.is_empty()
                        && id.len() <= 256
                        && !id.starts_with('-')
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"@/._-".contains(&b))
                };
                let valid = match (program.as_str(), args.as_slice()) {
                    ("npx", [flag, id]) => flag == "-y" && valid_id(id),
                    ("uvx", [id]) => valid_id(id),
                    ("docker", [run, rm, id]) => run == "run" && rm == "--rm" && valid_id(id),
                    _ => false,
                };
                if !valid {
                    return Err(ServicesError::Invalid);
                }
                crate::mcp::StdioTransport::spawn(program, args)
                    .map(|transport| RegisteredTransport::Stdio(Box::new(transport)))
                    .map_err(|_| ServicesError::Transport)
            }
            McpConnection::Stdio { .. } => Err(ServicesError::Forbidden),
        }
    }
}

#[async_trait::async_trait]
impl crate::mcp::McpTransport for RegisteredTransport {
    async fn exchange(
        &self,
        message: serde_json::Value,
    ) -> Result<Option<serde_json::Value>, crate::mcp::McpError> {
        match self {
            Self::Http(t) => t.exchange(message).await,
            Self::Stdio(t) => t.exchange(message).await,
        }
    }
    async fn close(&self) -> Result<(), crate::mcp::McpError> {
        match self {
            Self::Http(t) => t.close().await,
            Self::Stdio(t) => t.close().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_consent_for_processes_and_isolates_registrations() {
        let path =
            std::env::temp_dir().join(format!("engine-mcp-catalog-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut registry = McpRegistry::open(&path).unwrap();
        let mut entry: LibraryEntry = serde_json::from_value(serde_json::json!({
            "id":"id", "kind":"mcp", "slug":"org/server", "name":"Server", "description":"",
            "origin":"official", "verified":true, "vectora_verified":true,
            "transport":"stdio", "runtime_hint":"npm", "package_identifier":"@org/server"
        }))
        .unwrap();
        assert!(matches!(
            registry.install("a", &entry, false),
            Err(ServicesError::Forbidden)
        ));
        registry.install("a", &entry, true).unwrap();
        assert!(registry.list("b").unwrap().is_empty());
        entry
            .details
            .insert("package_identifier".into(), "--evil".into());
        assert!(registry.install("a", &entry, true).is_err());
        registry.remove("a", "id").unwrap();
        drop(registry);
        let _ = std::fs::remove_file(path);
    }
}
