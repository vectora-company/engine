//! Linux Secret Service adapter using the host's secret-tool executable.
use super::{CredentialScope, OAuthError, OAuthToken, TokenLease, TokenStore, file_token_lease};
use async_trait::async_trait;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_TOKEN: usize = 64 * 1024;

pub struct SecretServiceTokenStore {
    executable: PathBuf,
    locks: PathBuf,
}

impl SecretServiceTokenStore {
    /// The lock directory and executable must be controlled by the host.
    /// No plaintext fallback is used when Secret Service is unavailable.
    pub fn new(executable: &Path, locks: &Path) -> Result<Self, OAuthError> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !executable.is_absolute() || !locks.is_absolute() {
            return Err(OAuthError::Store);
        }
        match std::fs::DirBuilder::new().mode(0o700).create(locks) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(OAuthError::Store),
        }
        let metadata = std::fs::symlink_metadata(locks).map_err(|_| OAuthError::Store)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(OAuthError::Store);
        }
        Ok(Self {
            executable: executable.into(),
            locks: locks.into(),
        })
    }

    fn scope_key(scope: &CredentialScope) -> Result<String, OAuthError> {
        if scope.user.trim().is_empty()
            || scope.integration.trim().is_empty()
            || scope.user.len() > 1024
            || scope.integration.len() > 1024
        {
            return Err(OAuthError::Store);
        }
        let bytes = serde_json::to_vec(&(&scope.user, &scope.integration))
            .map_err(|_| OAuthError::Store)?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }

    async fn run(
        &self,
        operation: &str,
        scope: &CredentialScope,
        input: Option<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>, OAuthError> {
        let key = Self::scope_key(scope)?;
        let mut command = tokio::process::Command::new(&self.executable);
        command.arg(operation);
        if operation == "store" {
            command.arg("--label=Vectora Engine OAuth");
        }
        command
            .args(["application", "vectora-engine", "scope", &key])
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| OAuthError::Store)?;
        let stdout = child.stdout.take().ok_or(OAuthError::Store)?;
        let stdin = child.stdin.take();
        tokio::time::timeout(Duration::from_secs(30), async {
            let write = async {
                if let Some(mut stdin) = stdin {
                    stdin
                        .write_all(input.as_deref().unwrap_or_default())
                        .await
                        .map_err(|_| OAuthError::Store)?;
                    stdin.shutdown().await.map_err(|_| OAuthError::Store)?;
                }
                Ok::<_, OAuthError>(())
            };
            let read = async {
                let mut bytes = Vec::new();
                stdout
                    .take(MAX_TOKEN as u64 + 1)
                    .read_to_end(&mut bytes)
                    .await
                    .map_err(|_| OAuthError::Store)?;
                if bytes.len() > MAX_TOKEN {
                    return Err(OAuthError::Store);
                }
                Ok::<_, OAuthError>(bytes)
            };
            let (_, bytes, status) = tokio::try_join!(write, read, async {
                child.wait().await.map_err(|_| OAuthError::Store)
            })?;
            if status.success() {
                Ok(Some(bytes))
            } else if operation == "lookup" && status.code() == Some(1) && bytes.is_empty() {
                Ok(None)
            } else {
                Err(OAuthError::Store)
            }
        })
        .await
        .map_err(|_| OAuthError::Store)?
    }
}

#[async_trait]
impl TokenStore for SecretServiceTokenStore {
    async fn acquire(&self, scope: &CredentialScope) -> Result<Box<dyn TokenLease>, OAuthError> {
        Self::scope_key(scope)?;
        file_token_lease(&self.locks, scope).await
    }
    async fn load(&self, scope: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError> {
        let Some(bytes) = self.run("lookup", scope, None).await? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| OAuthError::Store)
    }
    async fn save(&self, scope: &CredentialScope, token: &OAuthToken) -> Result<(), OAuthError> {
        let bytes = serde_json::to_vec(token).map_err(|_| OAuthError::Store)?;
        if bytes.len() > MAX_TOKEN {
            return Err(OAuthError::Store);
        }
        self.run("store", scope, Some(bytes)).await?;
        Ok(())
    }
    async fn delete(&self, scope: &CredentialScope) -> Result<(), OAuthError> {
        self.run("clear", scope, None).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth::CredentialIdentity;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn keyring_adapter_roundtrips_without_plaintext_in_arguments() {
        let root = std::env::temp_dir().join(format!("engine-keyring-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let executable = root.join("secret-tool");
        let data = root.join("mock-secret");
        std::fs::write(&executable, format!(
            "#!/bin/sh\ncase \"$1\" in\nstore) /bin/cat > '{}' ;;\nlookup) if [ -f '{}' ]; then /bin/cat '{}'; else exit 1; fi ;;\nclear) /bin/rm -f '{}' ;;\nesac\n",
            data.display(), data.display(), data.display(), data.display()
        )).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = SecretServiceTokenStore::new(&executable, &root.join("locks")).unwrap();
        let identity = CredentialIdentity {
            account: "a".into(),
            organization: None,
            device: "d".into(),
            provider: "p".into(),
            client: "c".into(),
        };
        let scope = identity.scope().unwrap();
        let mut other = identity.clone();
        other.organization = Some("org".into());
        assert_ne!(scope.integration, other.scope().unwrap().integration);
        let _lease = store.acquire(&scope).await.unwrap();
        assert!(store.load(&scope).await.unwrap().is_none());
        store
            .save(
                &scope,
                &OAuthToken {
                    refresh_pending: false,
                    access_token: "test".into(),
                    refresh_token: None,
                    expires_at_ms: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store.load(&scope).await.unwrap().unwrap().access_token,
            "test"
        );
        store.delete(&scope).await.unwrap();
        drop(_lease);
        std::fs::remove_dir_all(root).unwrap();
    }
}
