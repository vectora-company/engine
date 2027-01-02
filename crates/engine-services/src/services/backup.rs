//! Encrypted, portable local backups. Key custody and remote storage belong to
//! the host. A backup is bound to its account/organization scope by AEAD.
use super::{LibraryKind, ServicesError};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};

const MAX_BACKUP: usize = 64 * 1024 * 1024;
const VERSION: u16 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupResource {
    pub kind: LibraryKind,
    pub id: String,
    pub revision: String,
    pub payload: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupContents {
    pub resources: Vec<BackupResource>,
    /// Host-provided credential material. Inclusion requires explicit consent.
    pub credentials: Option<Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CredentialConsent {
    Exclude,
    Include,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EncryptedBackup {
    pub version: u16,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

fn aad(scope: &str) -> Result<Vec<u8>, ServicesError> {
    if scope.trim().is_empty() || scope.len() > 256 || scope.chars().any(char::is_control) {
        return Err(ServicesError::Invalid);
    }
    Ok(format!("vectora-engine-backup:{VERSION}:{scope}").into_bytes())
}
fn key(bytes: &[u8; 32]) -> Result<LessSafeKey, ServicesError> {
    UnboundKey::new(&AES_256_GCM, bytes)
        .map(LessSafeKey::new)
        .map_err(|_| ServicesError::Invalid)
}
impl EncryptedBackup {
    /// The host supplies a recovery key from its protected credential store.
    pub fn seal(
        scope: &str,
        key_bytes: &[u8; 32],
        contents: &BackupContents,
        consent: CredentialConsent,
    ) -> Result<Self, ServicesError> {
        if contents.credentials.is_some() && consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        let associated = aad(scope)?;
        let mut bytes = serde_json::to_vec(contents).map_err(|_| ServicesError::Invalid)?;
        if bytes.len() > MAX_BACKUP {
            return Err(ServicesError::Invalid);
        }
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| ServicesError::Transport)?;
        key(key_bytes)?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(associated),
                &mut bytes,
            )
            .map_err(|_| ServicesError::Response)?;
        Ok(Self {
            version: VERSION,
            nonce: nonce.to_vec(),
            ciphertext: bytes,
        })
    }

    pub fn open(
        &self,
        scope: &str,
        key_bytes: &[u8; 32],
        consent: CredentialConsent,
    ) -> Result<BackupContents, ServicesError> {
        if self.version != VERSION || self.ciphertext.len() > MAX_BACKUP + 16 {
            return Err(ServicesError::Invalid);
        }
        let nonce: [u8; NONCE_LEN] = self
            .nonce
            .as_slice()
            .try_into()
            .map_err(|_| ServicesError::Invalid)?;
        let associated = aad(scope)?;
        let mut bytes = self.ciphertext.clone();
        let plain = key(key_bytes)?
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(associated),
                &mut bytes,
            )
            .map_err(|_| ServicesError::Checksum)?;
        let contents: BackupContents =
            serde_json::from_slice(plain).map_err(|_| ServicesError::Response)?;
        if contents.credentials.is_some() && consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        Ok(contents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_key_and_consent_are_enforced() {
        let data = BackupContents {
            resources: vec![],
            credentials: Some(vec![1, 2, 3]),
        };
        assert!(EncryptedBackup::seal("a", &[1; 32], &data, CredentialConsent::Exclude).is_err());
        let mut backup =
            EncryptedBackup::seal("a", &[1; 32], &data, CredentialConsent::Include).unwrap();
        assert!(
            backup
                .open("a", &[1; 32], CredentialConsent::Exclude)
                .is_err()
        );
        assert!(
            backup
                .open("b", &[1; 32], CredentialConsent::Include)
                .is_err()
        );
        assert!(
            backup
                .open("a", &[2; 32], CredentialConsent::Include)
                .is_err()
        );
        assert_eq!(
            backup
                .open("a", &[1; 32], CredentialConsent::Include)
                .unwrap()
                .credentials,
            data.credentials
        );
        backup.ciphertext[0] ^= 1;
        assert!(
            backup
                .open("a", &[1; 32], CredentialConsent::Include)
                .is_err()
        );
    }
}
