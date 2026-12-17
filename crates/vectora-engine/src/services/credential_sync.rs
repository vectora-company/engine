//! Explicit encrypted credential backup and restoration through Services.
use super::{
    BackupContents, CredentialConsent, EncryptedBackup, ResourceKind, ServicesClient, ServicesError,
};
use crate::oauth::{CredentialIdentity, OAuthToken, TokenStore};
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
        crate::oauth::persist_credential(store, &scope, &bundle.token)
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
}
