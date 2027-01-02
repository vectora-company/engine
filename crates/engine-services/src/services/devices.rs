//! Account-scoped device enrollment. Private keys remain in the host keystore.
use super::{ServicesClient, ServicesError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ServiceDevice {
    pub device_id: String,
    pub name: String,
    #[serde(rename = "publicKey")]
    pub public_key: Value,
    pub created_ms: u64,
    pub revoked_ms: Option<u64>,
}

#[derive(Deserialize)]
struct Devices {
    devices: Vec<ServiceDevice>,
}

impl ServicesClient {
    pub async fn devices(&self) -> Result<Vec<ServiceDevice>, ServicesError> {
        let body = self.get(self.endpoint(&["engine-devices"])?).await?;
        Ok(serde_json::from_slice::<Devices>(&body)
            .map_err(|_| ServicesError::Response)?
            .devices)
    }

    /// Register a public P-256 JWK. A revoked identifier cannot be reused.
    pub async fn enroll_device(
        &self,
        id: &str,
        name: &str,
        public_key: &Value,
    ) -> Result<ServiceDevice, ServicesError> {
        if !valid_id(id)
            || name.trim().is_empty()
            || name.len() > 100
            || !public_key.is_object()
            || public_key.get("d").is_some()
        {
            return Err(ServicesError::Invalid);
        }
        let body = self
            .post(
                &["engine-devices"],
                serde_json::json!({
                    "id": id, "name": name, "publicKey": public_key
                }),
            )
            .await?;
        serde_json::from_slice(&body).map_err(|_| ServicesError::Response)
    }

    pub async fn revoke_device(&self, id: &str) -> Result<(), ServicesError> {
        if !valid_id(id) {
            return Err(ServicesError::Invalid);
        }
        let response = self
            .http
            .delete(self.endpoint(&["engine-devices", id])?)
            .header("X-Vectora-Token", &self.token)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        Self::read_response(response).await?;
        Ok(())
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

#[derive(Deserialize)]
struct DeviceChallenge {
    nonce: String,
    expires_ms: u64,
}

/// Ask a host-owned signer to sign a domain-separated challenge. The host returns
/// a raw 64-byte P-256 signature encoded as unpadded base64url.
impl ServicesClient {
    pub async fn verify_device(
        &self,
        account: &str,
        device: &str,
        sign: impl FnOnce(&[u8]) -> Result<String, ServicesError>,
    ) -> Result<(), ServicesError> {
        if !valid_id(account) || !valid_id(device) {
            return Err(ServicesError::Invalid);
        }
        let actual = self.account().await?;
        if actual.id != account {
            return Err(ServicesError::Forbidden);
        }
        let body = self
            .post(
                &["engine-devices", device, "challenge"],
                serde_json::json!({}),
            )
            .await?;
        let challenge: DeviceChallenge =
            serde_json::from_slice(&body).map_err(|_| ServicesError::Response)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ServicesError::Invalid)?
            .as_millis();
        if !valid_id(&challenge.nonce) || u128::from(challenge.expires_ms) <= now {
            return Err(ServicesError::Response);
        }
        let message = format!(
            "vectora-engine-device-v1\n{account}\n{device}\n{}",
            challenge.nonce
        );
        let signature = sign(message.as_bytes())?;
        if signature.len() != 86
            || !signature
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(ServicesError::Invalid);
        }
        let body = self
            .post(
                &["engine-devices", device, "verify"],
                serde_json::json!({
                    "nonce": challenge.nonce, "signature": signature
                }),
            )
            .await?;
        let response: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| ServicesError::Response)?;
        if response["verified"] != true {
            return Err(ServicesError::Response);
        }
        Ok(())
    }
}
