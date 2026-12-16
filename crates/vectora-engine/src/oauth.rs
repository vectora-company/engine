//! OAuth authorization-code flow for integration credentials.
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use tokio::sync::Mutex;
use url::Url;

/// Deliberately omits Debug. Values must not be logged.
#[derive(Clone, Serialize, Deserialize)]
pub struct OAuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct CredentialScope {
    pub user: String,
    pub integration: String,
}

#[async_trait]
pub trait TokenStore: Send + Sync {
    async fn load(&self, scope: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError>;
    async fn save(&self, scope: &CredentialScope, token: &OAuthToken) -> Result<(), OAuthError>;
    async fn delete(&self, scope: &CredentialScope) -> Result<(), OAuthError>;
}

/// Host-owned provider configuration. Endpoints are trusted administrative input.
pub struct OAuthConfig {
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub revocation_endpoint: Option<Url>,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: Url,
    pub scopes: Vec<String>,
}

#[derive(Debug, Error, PartialEq)]
pub enum OAuthError {
    #[error("invalid OAuth configuration")]
    Config,
    #[error("invalid, expired or consumed state")]
    State,
    #[error("OAuth provider request failed")]
    Provider,
    #[error("credential storage failed")]
    Store,
    #[error("refresh token unavailable")]
    NoRefresh,
    #[error("randomness unavailable")]
    Random,
}

/// A consumed authorization transaction. The verifier must never be logged.
pub struct OAuthTransaction {
    pub scope: CredentialScope,
    pub code_verifier: String,
    pub expires_at_ms: u64,
}

pub struct OAuthStates {
    pending: HashMap<String, OAuthTransaction>,
    ttl_ms: u64,
    capacity: usize,
}

impl OAuthStates {
    pub fn new(ttl_ms: u64, capacity: usize) -> Self {
        Self {
            pending: HashMap::new(),
            ttl_ms,
            capacity,
        }
    }
    pub fn begin(
        &mut self,
        scope: CredentialScope,
        time_ms: u64,
    ) -> Result<(String, String), OAuthError> {
        if scope.user.is_empty()
            || scope.integration.is_empty()
            || self.ttl_ms == 0
            || self.capacity == 0
        {
            return Err(OAuthError::Config);
        }
        self.pending.retain(|_, p| p.expires_at_ms > time_ms);
        if self.pending.len() >= self.capacity {
            let oldest = self
                .pending
                .iter()
                .min_by_key(|(_, p)| p.expires_at_ms)
                .map(|(key, _)| key.clone())
                .ok_or(OAuthError::State)?;
            self.pending.remove(&oldest);
        }
        let state = random()?;
        let code_verifier = random()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));
        self.pending.insert(
            state.clone(),
            OAuthTransaction {
                scope,
                code_verifier,
                expires_at_ms: time_ms.saturating_add(self.ttl_ms),
            },
        );
        Ok((state, challenge))
    }
    pub fn consume(
        &mut self,
        state: &str,
        integration: &str,
        user: Option<&str>,
        time_ms: u64,
    ) -> Result<OAuthTransaction, OAuthError> {
        let p = self.pending.get(state).ok_or(OAuthError::State)?;
        if p.expires_at_ms <= time_ms {
            self.pending.remove(state);
            return Err(OAuthError::State);
        }
        if p.scope.integration != integration || user.is_some_and(|u| u != p.scope.user) {
            return Err(OAuthError::State);
        }
        self.pending.remove(state).ok_or(OAuthError::State)
    }
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// Keep one manager per provider. Share it across requests to serialize refreshes.
/// Pending authorization states are process-local and disappear on restart.
pub struct OAuthManager<S> {
    config: OAuthConfig,
    store: Arc<S>,
    http: reqwest::Client,
    pending: Mutex<OAuthStates>,
    refresh: Mutex<()>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn random() -> Result<String, OAuthError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| OAuthError::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn endpoint_valid(url: &Url) -> bool {
    (url.scheme() == "https"
        || (url.scheme() == "http"
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

impl<S: TokenStore> OAuthManager<S> {
    pub fn new(config: OAuthConfig, store: Arc<S>) -> Result<Self, OAuthError> {
        if !endpoint_valid(&config.authorization_endpoint)
            || !endpoint_valid(&config.token_endpoint)
            || config
                .revocation_endpoint
                .as_ref()
                .is_some_and(|u| !endpoint_valid(u))
            || config.client_id.trim().is_empty()
        {
            return Err(OAuthError::Config);
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|_| OAuthError::Config)?;
        Ok(Self {
            config,
            store,
            http,
            pending: Mutex::new(OAuthStates::new(600_000, 4096)),
            refresh: Mutex::new(()),
        })
    }

    pub async fn authorize(&self, scope: CredentialScope) -> Result<Url, OAuthError> {
        if scope.user.is_empty() || scope.integration.is_empty() {
            return Err(OAuthError::Config);
        }
        let (state, challenge) = self.pending.lock().await.begin(scope, now())?;
        let mut url = self.config.authorization_endpoint.clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", self.config.redirect_uri.as_str())
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("scope", &self.config.scopes.join(" "));
        Ok(url)
    }

    pub async fn callback(
        &self,
        scope: &CredentialScope,
        state: &str,
        code: &str,
    ) -> Result<(), OAuthError> {
        if code.is_empty() {
            return Err(OAuthError::State);
        }
        let p = self.pending.lock().await.consume(
            state,
            &scope.integration,
            Some(&scope.user),
            now(),
        )?;
        let token = self
            .exchange(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.config.redirect_uri.as_str()),
                ("code_verifier", &p.code_verifier),
            ])
            .await?;
        let _guard = self.refresh.lock().await;
        self.store.save(scope, &token).await
    }

    async fn exchange(&self, fields: &[(&str, &str)]) -> Result<OAuthToken, OAuthError> {
        #[derive(Deserialize)]
        struct Response {
            access_token: String,
            refresh_token: Option<String>,
            expires_in: Option<u64>,
        }
        let mut form = fields.to_vec();
        form.push(("client_id", &self.config.client_id));
        if let Some(secret) = &self.config.client_secret {
            form.push(("client_secret", secret));
        }
        let response: Response = self
            .http
            .post(self.config.token_endpoint.clone())
            .form(&form)
            .send()
            .await
            .map_err(|_| OAuthError::Provider)?
            .error_for_status()
            .map_err(|_| OAuthError::Provider)?
            .json()
            .await
            .map_err(|_| OAuthError::Provider)?;
        if response.access_token.is_empty() {
            return Err(OAuthError::Provider);
        }
        Ok(OAuthToken {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_at_ms: response
                .expires_in
                .map(|s| now().saturating_add(s.saturating_mul(1000))),
        })
    }

    pub async fn credential(&self, scope: &CredentialScope) -> Result<OAuthToken, OAuthError> {
        let _guard = self.refresh.lock().await;
        let old = self.store.load(scope).await?.ok_or(OAuthError::NoRefresh)?;
        if old
            .expires_at_ms
            .is_none_or(|t| t > now().saturating_add(30_000))
        {
            return Ok(old);
        }
        let refresh = old.refresh_token.as_deref().ok_or(OAuthError::NoRefresh)?;
        let mut token = self
            .exchange(&[("grant_type", "refresh_token"), ("refresh_token", refresh)])
            .await?;
        if token.refresh_token.is_none() {
            token.refresh_token = old.refresh_token;
        }
        self.store.save(scope, &token).await?;
        Ok(token)
    }

    pub async fn revoke(&self, scope: &CredentialScope) -> Result<(), OAuthError> {
        let _guard = self.refresh.lock().await;
        let token = self.store.load(scope).await?;
        if let (Some(token), Some(endpoint)) = (token, &self.config.revocation_endpoint) {
            let mut form = vec![
                ("token", token.access_token.as_str()),
                ("client_id", self.config.client_id.as_str()),
            ];
            if let Some(secret) = &self.config.client_secret {
                form.push(("client_secret", secret));
            }
            self.http
                .post(endpoint.clone())
                .form(&form)
                .send()
                .await
                .map_err(|_| OAuthError::Provider)?
                .error_for_status()
                .map_err(|_| OAuthError::Provider)?;
        }
        self.store.delete(scope).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Store(Mutex<HashMap<CredentialScope, OAuthToken>>);
    #[async_trait]
    impl TokenStore for Store {
        async fn load(&self, scope: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError> {
            Ok(self.0.lock().await.get(scope).cloned())
        }
        async fn save(
            &self,
            scope: &CredentialScope,
            token: &OAuthToken,
        ) -> Result<(), OAuthError> {
            self.0.lock().await.insert(scope.clone(), token.clone());
            Ok(())
        }
        async fn delete(&self, scope: &CredentialScope) -> Result<(), OAuthError> {
            self.0.lock().await.remove(scope);
            Ok(())
        }
    }

    #[tokio::test]
    async fn state_is_scoped_and_consumed_before_exchange() {
        let config = OAuthConfig {
            authorization_endpoint: "https://example.org/auth".parse().unwrap(),
            token_endpoint: "http://127.0.0.1:1/token".parse().unwrap(),
            revocation_endpoint: None,
            client_id: "client".into(),
            client_secret: None,
            redirect_uri: "http://localhost/callback".parse().unwrap(),
            scopes: vec![],
        };
        let manager = OAuthManager::new(config, Arc::new(Store::default())).unwrap();
        let scope = CredentialScope {
            user: "a".into(),
            integration: "one".into(),
        };
        let other = CredentialScope {
            user: "b".into(),
            integration: "one".into(),
        };
        let url = manager.authorize(scope.clone()).await.unwrap();
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(
            manager.callback(&other, &state, "code").await,
            Err(OAuthError::State)
        );
        assert_eq!(
            manager.callback(&scope, &state, "code").await,
            Err(OAuthError::Provider)
        );
        assert_eq!(
            manager.callback(&scope, &state, "code").await,
            Err(OAuthError::State)
        );
    }
}
