//! Account and device bound OAuth broker. The host obtains consent before starting
//! and stores returned credentials in its protected token store.
use super::{ServicesClient, ServicesError};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use engine_oauth::OAuthToken;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrokerConsent {
    Allow,
    Deny,
}

/// Contains the private claim verifier. Never log or serialize this transaction.
pub struct BrokerTransaction {
    pub authorization_url: Url,
    pub expires_ms: u64,
    provider: String,
    device: String,
    state: String,
    verifier: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    state: String,
    authorization_url: String,
    expires_ms: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

fn valid_provider(provider: &str) -> bool {
    super::oauth_integrations::authorization_host(provider).is_some()
}
fn valid_state(state: &str) -> bool {
    state.len() == 64
        && state
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn now() -> Result<u64, ServicesError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ServicesError::Invalid)?
        .as_millis()
        .try_into()
        .map_err(|_| ServicesError::Invalid)
}
impl Tokens {
    fn into_token(self) -> Result<OAuthToken, ServicesError> {
        if self.access_token.is_empty()
            || self.access_token.len() > 8192
            || self
                .refresh_token
                .as_ref()
                .is_some_and(|t| t.is_empty() || t.len() > 8192)
        {
            return Err(ServicesError::Response);
        }
        let expires_at_ms = self
            .expires_in
            .map(|seconds| now().map(|n| n.saturating_add(seconds.saturating_mul(1000))))
            .transpose()?;
        Ok(OAuthToken {
            refresh_pending: false,
            access_token: self.access_token,
            refresh_token: self.refresh_token,
            expires_at_ms,
        })
    }
}
impl ServicesClient {
    pub async fn begin_broker_oauth(
        &self,
        provider: &str,
        device: &str,
        consent: BrokerConsent,
    ) -> Result<BrokerTransaction, ServicesError> {
        if consent != BrokerConsent::Allow {
            return Err(ServicesError::Forbidden);
        }
        if !valid_provider(provider) || !super::devices::valid_id(device) {
            return Err(ServicesError::Invalid);
        }
        if !self
            .oauth_providers()
            .await?
            .iter()
            .any(|id| id == provider)
        {
            return Err(ServicesError::Invalid);
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| ServicesError::Transport)?;
        let verifier = URL_SAFE_NO_PAD.encode(random);
        let claim_hash = Sha256::digest(verifier.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let body = self
            .post(
                &["engine-oauth", provider, "start"],
                serde_json::json!({
                    "deviceId": device, "claimHash": claim_hash
                }),
            )
            .await?;
        let start: Start = serde_json::from_slice(&body).map_err(|_| ServicesError::Response)?;
        let authorization_url =
            Url::parse(&start.authorization_url).map_err(|_| ServicesError::Response)?;
        super::oauth_integrations::authorization_host(provider).ok_or(ServicesError::Invalid)?;
        let states: Vec<_> = authorization_url
            .query_pairs()
            .filter(|(k, _)| k == "state")
            .collect();
        if !valid_state(&start.state)
            || start.expires_ms <= now()?
            || !super::oauth_integrations::valid_authorization_url(&authorization_url, provider)
            || states.len() != 1
            || states[0].1 != start.state
        {
            return Err(ServicesError::Response);
        }
        Ok(BrokerTransaction {
            authorization_url,
            expires_ms: start.expires_ms,
            provider: provider.into(),
            device: device.into(),
            state: start.state,
            verifier,
        })
    }

    /// Poll once. A completed result is consumed by the server. A transport
    /// failure after consumption requires a fresh authorization.
    pub async fn poll_broker_oauth(
        &self,
        transaction: &BrokerTransaction,
    ) -> Result<Option<OAuthToken>, ServicesError> {
        if transaction.expires_ms <= now()? {
            return Err(ServicesError::Invalid);
        }
        let response = self.http.post(self.endpoint(&["engine-oauth", &transaction.provider, "result", &transaction.state])?)
            .header("X-Vectora-Token", &self.token)
            .json(&serde_json::json!({ "deviceId": transaction.device, "verifier": transaction.verifier }))
            .send().await.map_err(|_| ServicesError::Transport)?;
        if response.status() == reqwest::StatusCode::ACCEPTED {
            return Ok(None);
        }
        let bytes = Self::read_response(response).await?;
        let tokens: Tokens = serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        Ok(Some(tokens.into_token()?))
    }

    /// The caller must hold the credential store's exclusive refresh lease.
    pub async fn refresh_broker_oauth(
        &self,
        provider: &str,
        device: &str,
        refresh: &str,
        consent: BrokerConsent,
    ) -> Result<OAuthToken, ServicesError> {
        if consent != BrokerConsent::Allow {
            return Err(ServicesError::Forbidden);
        }
        if !valid_provider(provider)
            || !super::devices::valid_id(device)
            || refresh.is_empty()
            || refresh.len() > 8192
        {
            return Err(ServicesError::Invalid);
        }
        let bytes = self
            .post(
                &["engine-oauth", provider, "refresh"],
                serde_json::json!({
                    "deviceId": device, "refreshToken": refresh
                }),
            )
            .await?;
        let tokens: Tokens = serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        tokens.into_token()
    }
}

impl ServicesClient {
    /// Consume a completed broker transaction under the host's credential lease.
    /// Existing credentials require explicit replacement authorization.
    pub async fn store_broker_result<S: engine_oauth::TokenStore>(
        &self,
        store: &S,
        identity: &engine_oauth::CredentialIdentity,
        transaction: &BrokerTransaction,
        replace: bool,
    ) -> Result<bool, ServicesError> {
        if identity.device != transaction.device
            || identity.provider != transaction.provider
            || self.account().await?.id != identity.account
        {
            return Err(ServicesError::Forbidden);
        }
        let scope = identity.scope().map_err(|_| ServicesError::Invalid)?;
        let _lease = store
            .acquire(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?;
        if !replace
            && store
                .load(&scope)
                .await
                .map_err(|_| ServicesError::Transport)?
                .is_some()
        {
            return Err(ServicesError::Forbidden);
        }
        let Some(token) = self.poll_broker_oauth(transaction).await? else {
            return Ok(false);
        };
        engine_oauth::oauth::persist_credential(store, &scope, &token)
            .await
            .map_err(ServicesError::CredentialPersistence)?;
        Ok(true)
    }

    /// Refresh and persist a rotated token while holding the cross-process lease.
    pub async fn refresh_broker_credential<S: engine_oauth::TokenStore>(
        &self,
        store: &S,
        identity: &engine_oauth::CredentialIdentity,
        consent: BrokerConsent,
    ) -> Result<OAuthToken, ServicesError> {
        if consent != BrokerConsent::Allow || self.account().await?.id != identity.account {
            return Err(ServicesError::Forbidden);
        }
        let scope = identity.scope().map_err(|_| ServicesError::Invalid)?;
        let _lease = store
            .acquire(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?;
        let current = store
            .load(&scope)
            .await
            .map_err(|_| ServicesError::Transport)?
            .ok_or(ServicesError::NotFound)?;
        if current.refresh_pending {
            return Err(ServicesError::ExchangeUncertain);
        }
        let refresh = current
            .refresh_token
            .as_deref()
            .ok_or(ServicesError::Forbidden)?;
        let mut pending = current.clone();
        pending.refresh_pending = true;
        store
            .save(&scope, &pending)
            .await
            .map_err(|_| ServicesError::Transport)?;
        let mut updated = self
            .refresh_broker_oauth(&identity.provider, &identity.device, refresh, consent)
            .await?;
        if updated.refresh_token.is_none() {
            updated.refresh_token = current.refresh_token;
        }
        engine_oauth::oauth::persist_credential(store, &scope, &updated)
            .await
            .map_err(ServicesError::CredentialPersistence)?;
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn rejects_unconsented_and_invalid_requests_before_network() {
        let client = ServicesClient::new(
            "http://localhost:1",
            "test".into(),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        assert!(matches!(
            client
                .begin_broker_oauth("github", "bad", BrokerConsent::Deny)
                .await,
            Err(ServicesError::Forbidden)
        ));
        assert!(matches!(
            client
                .begin_broker_oauth("other", "bad", BrokerConsent::Allow)
                .await,
            Err(ServicesError::Invalid)
        ));
        assert!(matches!(
            client
                .refresh_broker_oauth("github", "bad", "secret", BrokerConsent::Allow)
                .await,
            Err(ServicesError::Invalid)
        ));
    }
    #[tokio::test]
    async fn broker_refuses_unconfigured_provider_before_start() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).await.unwrap();
            let request = std::str::from_utf8(&request[..size]).unwrap();
            assert!(request.starts_with("GET /oauth/integrations/providers "));
            let body = r#"{"providers":["slack"]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            drop(stream);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
        });
        let client = ServicesClient::new(
            &format!("http://{address}"),
            "test".into(),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(matches!(
            client
                .begin_broker_oauth(
                    "github",
                    "00000000-0000-4000-8000-000000000001",
                    BrokerConsent::Allow
                )
                .await,
            Err(ServicesError::Invalid)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn broker_completes_and_refreshes_with_bound_claim() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut claim_hash = String::new();
            for step in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let request = line.clone();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().unwrap();
                    }
                }
                let mut body = vec![0; length];
                std::io::Read::read_exact(&mut reader, &mut body).unwrap();
                let body: serde_json::Value = if body.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                };
                let response = match step {
                    0 => {
                        assert!(request.contains("/oauth/integrations/providers"));
                        serde_json::json!({"providers":["slack"]})
                    }
                    1 => {
                        assert!(request.contains("/engine-oauth/slack/start"));
                        claim_hash = body["claimHash"].as_str().unwrap().into();
                        serde_json::json!({
                            "state": "a".repeat(64),
                            "authorizationUrl": format!("https://slack.com/oauth/v2/authorize?state={}", "a".repeat(64)),
                            "expiresMs": now().unwrap() + 60_000
                        })
                    }
                    2 => {
                        assert!(request.contains("/engine-oauth/slack/result/"));
                        let verifier = body["verifier"].as_str().unwrap();
                        let digest = Sha256::digest(verifier.as_bytes()).iter()
                            .map(|b| format!("{b:02x}")).collect::<String>();
                        assert_eq!(digest, claim_hash);
                        serde_json::json!({"accessToken":"issued","refreshToken":"refresh","expiresIn":60})
                    }
                    _ => {
                        assert!(request.contains("/engine-oauth/slack/refresh"));
                        assert_eq!(body["refreshToken"], "refresh");
                        serde_json::json!({"accessToken":"renewed","refreshToken":"rotated","expiresIn":60})
                    }
                }.to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).unwrap();
            }
        });
        let client = ServicesClient::new(
            &format!("http://{address}"),
            "test".into(),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let device = "00000000-0000-4000-8000-000000000001";
        let transaction = client
            .begin_broker_oauth("slack", device, BrokerConsent::Allow)
            .await
            .unwrap();
        let token = client
            .poll_broker_oauth(&transaction)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(token.access_token, "issued");
        let renewed = client
            .refresh_broker_oauth(
                "slack",
                device,
                token.refresh_token.as_deref().unwrap(),
                BrokerConsent::Allow,
            )
            .await
            .unwrap();
        assert_eq!(renewed.access_token, "renewed");
        assert_eq!(renewed.refresh_token.as_deref(), Some("rotated"));
        server.join().unwrap();
    }

    #[test]
    fn broker_uses_the_shared_provider_catalog() {
        for provider in ["github", "google-calendar", "slack", "notion", "figma"] {
            assert!(valid_provider(provider), "{provider}");
        }
        for provider in ["", "unknown", "../github", "github.example.com"] {
            assert!(!valid_provider(provider), "{provider}");
        }
    }

    #[test]
    fn rejects_empty_tokens() {
        let token = Tokens {
            access_token: String::new(),
            refresh_token: None,
            expires_in: None,
        };
        assert!(token.into_token().is_err());
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an authorized Services test account and enrolled device"]
    async fn broker_start_and_pending_against_services() {
        assert_eq!(
            std::env::var("VECTORA_TEST_SERVICES_ALLOW_WRITE").as_deref(),
            Ok("1")
        );
        let url = std::env::var("VECTORA_TEST_SERVICES_URL").unwrap();
        let token = std::env::var("VECTORA_TEST_SERVICES_TOKEN").unwrap();
        let account = std::env::var("VECTORA_TEST_SERVICES_ACCOUNT").unwrap();
        let device = std::env::var("VECTORA_TEST_SERVICES_DEVICE").unwrap();
        let client = ServicesClient::new(&url, token, std::time::Duration::from_secs(15)).unwrap();
        assert_eq!(client.account().await.unwrap().id, account);
        assert!(matches!(
            client
                .begin_broker_oauth("github", &device, BrokerConsent::Deny)
                .await,
            Err(ServicesError::Forbidden)
        ));
        let mut transaction = client
            .begin_broker_oauth("github", &device, BrokerConsent::Allow)
            .await
            .unwrap();
        assert!(
            client
                .poll_broker_oauth(&transaction)
                .await
                .unwrap()
                .is_none()
        );
        let original = transaction.device.clone();
        transaction.device = "00000000-0000-0000-0000-000000000000".into();
        assert!(client.poll_broker_oauth(&transaction).await.is_err());
        transaction.device = original;
        assert!(
            client
                .poll_broker_oauth(&transaction)
                .await
                .unwrap()
                .is_none()
        );
    }
}
