//! Catalog operations shared by native language hosts.
use super::{LibraryKind, LibraryStore, ServicesClient, ServicesError};
use serde::Deserialize;
use serde_json::Value;
use std::{path::PathBuf, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogConfig {
    pub base_url: String,
    pub token: String,
    pub account_id: String,
    pub scope: String,
    pub directory: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum CatalogOperation {
    Account,
    Organizations,
    List {
        kind: LibraryKind,
        query: Option<String>,
    },
    Install {
        kind: LibraryKind,
        slug: String,
        version: String,
    },
    Installed,
}

impl CatalogConfig {
    /// All operations verify the configured account before accessing its cache.
    pub async fn execute(self, operation: CatalogOperation) -> Result<Value, ServicesError> {
        if self.account_id.is_empty() || self.scope.is_empty() || self.scope.len() > 256 {
            return Err(ServicesError::Invalid);
        }
        let scope = serde_json::to_string(&(&self.scope, &self.account_id))
            .map_err(|_| ServicesError::Invalid)?;
        if matches!(operation, CatalogOperation::Installed) {
            let directory = self.directory;
            let artifacts =
                tokio::task::spawn_blocking(move || LibraryStore::new(directory)?.list(&scope))
                    .await
                    .map_err(|_| ServicesError::Transport)??;
            return serde_json::to_value(artifacts).map_err(|_| ServicesError::Response);
        }
        let client = ServicesClient::new(&self.base_url, self.token, Duration::from_secs(30))?;
        let account = client.account().await?;
        if account.id != self.account_id {
            return Err(ServicesError::Forbidden);
        }
        let value = match operation {
            CatalogOperation::Account => serde_json::to_value(account),
            CatalogOperation::Organizations => serde_json::to_value(client.organizations().await?),
            CatalogOperation::List { kind, query } => {
                serde_json::to_value(client.list(kind, query.as_deref()).await?)
            }
            CatalogOperation::Installed => unreachable!(),
            CatalogOperation::Install {
                kind,
                slug,
                version,
            } => {
                let item = client.item(kind, &slug).await?;
                let version = item
                    .versions
                    .into_iter()
                    .find(|v| v.version == version && v.status == "ready")
                    .ok_or(ServicesError::NotFound)?;
                let checksum = version.checksum.as_deref().ok_or(ServicesError::Checksum)?;
                let bytes = client
                    .download(kind, &slug, &version.version, checksum)
                    .await?;
                let directory = self.directory;
                let artifact = tokio::task::spawn_blocking(move || {
                    LibraryStore::new(directory)?.install(&scope, &item.entry, &version, &bytes)
                })
                .await
                .map_err(|_| ServicesError::Transport)??;
                serde_json::to_value(artifact)
            }
        };
        value.map_err(|_| ServicesError::Response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn config(base_url: String, account: &str, directory: PathBuf) -> CatalogConfig {
        CatalogConfig {
            base_url,
            token: "test-token".into(),
            account_id: account.into(),
            scope: "host".into(),
            directory,
        }
    }

    #[tokio::test]
    async fn rejects_wrong_account_and_lists_local_cache_offline() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]);
            assert!(request.contains("authorization: Bearer test-token"));
            let body = r#"{"id":"other","email":"a@example.com","role":"user"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let directory =
            std::env::temp_dir().join(format!("engine-catalog-test-{}", std::process::id()));
        let result = config(format!("http://{address}"), "expected", directory.clone())
            .execute(CatalogOperation::Account)
            .await;
        assert!(matches!(result, Err(ServicesError::Forbidden)));
        server.await.unwrap();
        let result = config("http://127.0.0.1:1".into(), "expected", directory.clone())
            .execute(CatalogOperation::Installed)
            .await
            .unwrap();
        assert_eq!(result, serde_json::json!([]));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
