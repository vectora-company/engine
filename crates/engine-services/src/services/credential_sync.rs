//! Explicit encrypted credential backup and restoration through Services.
use super::{
    BackupContents, CredentialConsent, EncryptedBackup, ResourceKind, ServicesClient, ServicesError,
};
use engine_oauth::{CredentialIdentity, OAuthToken, TokenStore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialBundle {
    identity: CredentialIdentity,
    token: OAuthToken,
}

fn portable_identity(source: &CredentialIdentity, target: &CredentialIdentity) -> bool {
    source.account == target.account
        && source.organization == target.organization
        && source.provider == target.provider
        && source.client == target.client
}

fn resource_id(identity: &CredentialIdentity) -> Result<String, ServicesError> {
    identity.scope().map_err(|_| ServicesError::Invalid)?;
    let bytes = serde_json::to_vec(&(
        &identity.account,
        &identity.organization,
        &identity.provider,
        &identity.client,
    ))
    .map_err(|_| ServicesError::Invalid)?;
    let digest = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Ok(format!("credential-{digest}"))
}

impl ServicesClient {
    /// Back up one credential using a host-supplied recovery key. Only personal
    /// account storage is supported for credentials.
    pub async fn backup_credential<S: TokenStore>(
        &self,
        store: &S,
        identity: &CredentialIdentity,
        key: &[u8; 32],
        expected_revision: u64,
        consent: CredentialConsent,
    ) -> Result<u64, ServicesError> {
        if consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        if self.account().await?.id != identity.account {
            return Err(ServicesError::Forbidden);
        }
        let id = resource_id(identity)?;
        let scope = identity.scope().map_err(|_| ServicesError::Invalid)?;
        let _lease = store
            .acquire(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?;
        let token = store
            .load(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?
            .ok_or(ServicesError::NotFound)?;
        let credentials = serde_json::to_vec(&CredentialBundle {
            identity: identity.clone(),
            token,
        })
        .map_err(|_| ServicesError::Invalid)?;
        let contents = BackupContents {
            resources: vec![],
            credentials: Some(credentials),
        };
        let backup = EncryptedBackup::seal(&identity.account, key, &contents, consent)?;
        let bytes = serde_json::to_vec(&backup).map_err(|_| ServicesError::Invalid)?;
        self.put_resource(
            "account",
            ResourceKind::Credentials,
            &id,
            expected_revision,
            bytes,
            consent,
        )
        .await
    }

    /// Restore to the target device. Existing credentials are never overwritten.
    pub async fn restore_credential<S: TokenStore>(
        &self,
        store: &S,
        target: &CredentialIdentity,
        key: &[u8; 32],
        revision: Option<u64>,
        consent: CredentialConsent,
    ) -> Result<(), ServicesError> {
        if consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        if self.account().await?.id != target.account {
            return Err(ServicesError::Forbidden);
        }
        let id = resource_id(target)?;
        let bytes = self
            .fetch_resource("account", ResourceKind::Credentials, &id, revision, consent)
            .await?;
        let backup: EncryptedBackup =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        let contents = backup.open(&target.account, key, consent)?;
        if !contents.resources.is_empty() {
            return Err(ServicesError::Response);
        }
        let bundle: CredentialBundle =
            serde_json::from_slice(&contents.credentials.ok_or(ServicesError::Response)?)
                .map_err(|_| ServicesError::Response)?;
        if !portable_identity(&bundle.identity, target) {
            return Err(ServicesError::Forbidden);
        }
        bundle
            .identity
            .scope()
            .map_err(|_| ServicesError::Response)?;
        let scope = target.scope().map_err(|_| ServicesError::Invalid)?;
        let _lease = store
            .acquire(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?;
        if store
            .load(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?
            .is_some()
        {
            return Err(ServicesError::Forbidden);
        }
        engine_oauth::oauth::persist_credential(store, &scope, &bundle.token)
            .await
            .map_err(ServicesError::CredentialPersistence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_identity_allows_device_migration_only() {
        let source = CredentialIdentity {
            account: "a".into(),
            organization: None,
            device: "one".into(),
            provider: "github".into(),
            client: "client".into(),
        };
        let mut target = source.clone();
        target.device = "two".into();
        assert!(portable_identity(&source, &target));
        assert_eq!(resource_id(&source).unwrap(), resource_id(&target).unwrap());
        target.account = "other".into();
        assert!(!portable_identity(&source, &target));
        assert_ne!(resource_id(&source).unwrap(), resource_id(&target).unwrap());
    }

    #[tokio::test]
    #[ignore = "requires an isolated Services account with write permission"]
    async fn restores_encrypted_credential_on_another_device() {
        use async_trait::async_trait;
        use engine_oauth::{CredentialScope, OAuthError, OAuthToken, TokenLease};
        use std::{collections::HashMap, sync::Arc};
        use tokio::sync::Mutex;

        struct Store {
            tokens: Mutex<HashMap<CredentialScope, OAuthToken>>,
            lease: Arc<Mutex<()>>,
        }
        struct Lease(#[allow(dead_code)] tokio::sync::OwnedMutexGuard<()>);
        impl TokenLease for Lease {}
        #[async_trait]
        impl TokenStore for Store {
            async fn acquire(
                &self,
                _: &CredentialScope,
            ) -> Result<Box<dyn TokenLease>, OAuthError> {
                Ok(Box::new(Lease(self.lease.clone().lock_owned().await)))
            }
            async fn load(
                &self,
                scope: &CredentialScope,
            ) -> Result<Option<OAuthToken>, OAuthError> {
                Ok(self.tokens.lock().await.get(scope).cloned())
            }
            async fn save(
                &self,
                scope: &CredentialScope,
                token: &OAuthToken,
            ) -> Result<(), OAuthError> {
                self.tokens
                    .lock()
                    .await
                    .insert(scope.clone(), token.clone());
                Ok(())
            }
            async fn delete(&self, scope: &CredentialScope) -> Result<(), OAuthError> {
                self.tokens.lock().await.remove(scope);
                Ok(())
            }
        }

        assert_eq!(
            std::env::var("VECTORA_TEST_SERVICES_ALLOW_WRITE").as_deref(),
            Ok("1")
        );
        let url = std::env::var("VECTORA_TEST_SERVICES_URL").unwrap();
        let token = std::env::var("VECTORA_TEST_SERVICES_TOKEN").unwrap();
        let account = std::env::var("VECTORA_TEST_SERVICES_ACCOUNT").unwrap();
        let client = ServicesClient::new(&url, token, std::time::Duration::from_secs(15)).unwrap();
        let store = Store {
            tokens: Mutex::new(HashMap::new()),
            lease: Arc::new(Mutex::new(())),
        };
        let source = CredentialIdentity {
            account,
            organization: None,
            device: "first-device".into(),
            provider: "github".into(),
            client: format!("test-{}", std::process::id()),
        };
        let mut target = source.clone();
        target.device = "second-device".into();
        let credential = OAuthToken {
            access_token: "synthetic-access".into(),
            refresh_token: Some("synthetic-refresh".into()),
            expires_at_ms: None,
            refresh_pending: false,
        };
        store
            .save(&source.scope().unwrap(), &credential)
            .await
            .unwrap();
        let key = [42; 32];
        assert!(
            client
                .backup_credential(&store, &source, &key, 0, CredentialConsent::Exclude)
                .await
                .is_err()
        );
        let revision = client
            .backup_credential(&store, &source, &key, 0, CredentialConsent::Include)
            .await
            .unwrap();
        assert!(
            client
                .restore_credential(
                    &store,
                    &target,
                    &[43; 32],
                    Some(revision),
                    CredentialConsent::Include
                )
                .await
                .is_err()
        );
        assert!(
            store
                .load(&target.scope().unwrap())
                .await
                .unwrap()
                .is_none()
        );
        client
            .restore_credential(
                &store,
                &target,
                &key,
                Some(revision),
                CredentialConsent::Include,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .load(&target.scope().unwrap())
                .await
                .unwrap()
                .unwrap()
                .access_token,
            credential.access_token
        );
        assert!(
            client
                .restore_credential(
                    &store,
                    &target,
                    &key,
                    Some(revision),
                    CredentialConsent::Include
                )
                .await
                .is_err()
        );
        client
            .delete_resource(
                "account",
                ResourceKind::Credentials,
                &resource_id(&source).unwrap(),
                revision,
                CredentialConsent::Include,
            )
            .await
            .unwrap();
    }
}
