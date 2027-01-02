//! OAuth authorization-code flow for integration credentials.
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use engine_core::{Capability, ModuleDescriptor};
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

/// Descritor do módulo `oauth` no registro da Engine.
///
/// O módulo mora nesta crate, `engine-oauth`; a fachada
/// `vectora-engine` só reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `oauth.authorization-code`: `OAuthManager::authorize, OAuthManager::callback`; teste `state_is_scoped_and_consumed_before_exchange`.
/// - `oauth.token-refresh`: `OAuthManager::credential, refresh_rejected`; teste `independent_processes_refresh_a_rotating_token_once`.
/// - `oauth.revocation`: `OAuthManager::revoke, revoke_with_policy`; teste `redirect_validation_preserves_state_and_revocation_policy_is_explicit`.
/// - `oauth.device-flow`: `DeviceAuthorization`; teste `device_flow_polls_and_persists_without_exposing_device_code`.
/// - `oauth.secret-service-store`: `SecretServiceTokenStore`; teste `contract_oauth_secret_service_store_linux_portion`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "oauth",
    crate_name: Some("engine-oauth"),
    capabilities: &[
        Capability::implemented("oauth.authorization-code", 1),
        Capability::implemented("oauth.token-refresh", 1),
        Capability::implemented("oauth.revocation", 1),
        Capability::implemented("oauth.device-flow", 1),
        Capability::partial(
            "oauth.secret-service-store",
            1,
            "Só no Linux, pelo secret-tool do host; sem fallback em texto puro quando o Secret Service está indisponível",
        ),
    ],
};

/// Deliberately omits Debug. Values must not be logged.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OAuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: Option<u64>,
    /// Durable barrier written before a rotating refresh is sent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh_pending: bool,
}

/// Convert the Vectora application's per-user OAuth variable layout to a token.
/// The host must authenticate the user and store the result in that user's scope.
/// This function performs no network requests or storage writes.
pub fn import_vectora_oauth_variables(
    token_variable: &str,
    variables: &HashMap<String, String>,
) -> Result<Option<OAuthToken>, OAuthError> {
    if token_variable.is_empty()
        || token_variable.len() > 128
        || !token_variable
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err(OAuthError::Config);
    }
    let Some(access) = variables.get(token_variable).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if access.len() > 8192 {
        return Err(OAuthError::Config);
    }
    let (refresh_key, expiry_key) = if token_variable == "GOOGLE_ACCESS_TOKEN" {
        (
            "GOOGLE_REFRESH_TOKEN".to_owned(),
            "GOOGLE_TOKEN_EXPIRES_AT".to_owned(),
        )
    } else {
        let prefix = token_variable
            .strip_suffix("_TOKEN")
            .unwrap_or(token_variable);
        (
            format!("{prefix}_REFRESH_TOKEN"),
            format!("{prefix}_EXPIRES_AT"),
        )
    };
    let refresh = variables
        .get(&refresh_key)
        .filter(|s| !s.is_empty())
        .cloned();
    if refresh.as_ref().is_some_and(|s| s.len() > 8192) {
        return Err(OAuthError::Config);
    }
    let expires_at_ms = variables
        .get(&expiry_key)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let timestamp: f64 = s.parse().map_err(|_| OAuthError::Config)?;
            // Vectora integrations may persist Unix seconds or milliseconds.
            let millis = if timestamp >= 100_000_000_000.0 {
                timestamp
            } else {
                timestamp * 1000.0
            };
            if !millis.is_finite() || !(0.0..=253_402_300_799_999.0).contains(&millis) {
                return Err(OAuthError::Config);
            }
            Ok(millis as u64)
        })
        .transpose()?;
    Ok(Some(OAuthToken {
        access_token: access.clone(),
        refresh_token: refresh,
        expires_at_ms,
        refresh_pending: false,
    }))
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct CredentialScope {
    pub user: String,
    pub integration: String,
}

impl CredentialScope {
    #[doc(hidden)]
    pub fn validate(&self) -> Result<(), OAuthError> {
        if [&self.user, &self.integration]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 1024 || s.chars().any(char::is_control))
        {
            return Err(OAuthError::Config);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevocationPolicy {
    LocalOnly,
    RemoteRequired,
    LocalEvenIfRemoteFails,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteRevocation {
    NotRequested,
    Revoked,
    Failed,
}

/// Stable isolation dimensions for credentials shared across host devices.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CredentialIdentity {
    pub account: String,
    pub organization: Option<String>,
    pub device: String,
    pub provider: String,
    pub client: String,
}

impl CredentialIdentity {
    pub fn scope(&self) -> Result<CredentialScope, OAuthError> {
        if [&self.account, &self.device, &self.provider, &self.client]
            .iter()
            .any(|part| {
                part.trim().is_empty() || part.len() > 256 || part.chars().any(char::is_control)
            })
            || self.organization.as_ref().is_some_and(|part| {
                part.trim().is_empty() || part.len() > 256 || part.chars().any(char::is_control)
            })
        {
            return Err(OAuthError::Store);
        }
        let encoded = serde_json::to_vec(self).map_err(|_| OAuthError::Store)?;
        Ok(CredentialScope {
            user: self.account.clone(),
            integration: format!("identity:{}", blake3::hash(&encoded).to_hex()),
        })
    }
}

#[async_trait]
pub trait TokenStore: Send + Sync {
    /// Acquire an exclusive lease for this scope across all processes sharing the store.
    /// Dropping the guard releases the lease. Implementations must keep the lease valid
    /// until drop, including across awaits, and recover it after process termination.
    async fn acquire(&self, scope: &CredentialScope) -> Result<Box<dyn TokenLease>, OAuthError>;
    async fn load(&self, scope: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError>;
    async fn save(&self, scope: &CredentialScope, token: &OAuthToken) -> Result<(), OAuthError>;
    async fn delete(&self, scope: &CredentialScope) -> Result<(), OAuthError>;
}

/// A store-owned exclusive lease. All writers to the same scope must acquire it.
pub trait TokenLease: Send {}

/// Cross-process lease for stores on a local filesystem supporting OS file locks.
/// The host must supply a private, trusted directory shared by all writers.
/// Lock files must never be removed while writers may be active.
pub async fn file_token_lease(
    directory: &std::path::Path,
    scope: &CredentialScope,
) -> Result<Box<dyn TokenLease>, OAuthError> {
    struct FileLease(#[allow(dead_code)] std::fs::File);
    impl TokenLease for FileLease {}

    let mut hash = blake3::Hasher::new();
    for part in [&scope.user, &scope.integration] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    let path = directory.join(format!("{}.lock", hash.finalize().to_hex()));
    let file = tokio::task::spawn_blocking(move || {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
    })
    .await
    .map_err(|_| OAuthError::Store)?
    .map_err(|_| OAuthError::Store)?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Box::new(FileLease(file))),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            Err(std::fs::TryLockError::Error(_)) => return Err(OAuthError::Store),
        }
    }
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

/// A newly issued credential whose durable save failed. Debug output is redacted.
/// The host can recover it into a protected store without repeating a
/// potentially destructive refresh-token exchange.
#[derive(PartialEq, Eq)]
pub struct UnpersistedCredential {
    scope: CredentialScope,
    token: OAuthToken,
}

impl std::fmt::Debug for UnpersistedCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnpersistedCredential([redacted])")
    }
}

impl UnpersistedCredential {
    pub fn scope(&self) -> &CredentialScope {
        &self.scope
    }

    pub fn into_token(self) -> OAuthToken {
        self.token
    }
}

/// Save an issued token while preserving it for recovery if persistence fails.
#[doc(hidden)]
pub async fn persist_credential<S: TokenStore>(
    store: &S,
    scope: &CredentialScope,
    token: &OAuthToken,
) -> Result<(), OAuthError> {
    store.save(scope, token).await.map_err(|_| {
        OAuthError::Unpersisted(UnpersistedCredential {
            scope: scope.clone(),
            token: token.clone(),
        })
    })
}

#[derive(Debug, Error, PartialEq)]
pub enum OAuthError {
    #[error("invalid OAuth configuration")]
    Config,
    #[error("invalid, expired or consumed state")]
    State,
    #[error("OAuth provider request failed")]
    Provider,
    #[error("OAuth connection failed before the request was sent")]
    Connection,
    #[error(
        "OAuth exchange outcome is uncertain; start a new authorization or reconcile credentials"
    )]
    ExchangeUncertain,
    #[error("credential storage failed")]
    Store,
    #[error("issued credential could not be persisted; recover it before retrying")]
    Unpersisted(UnpersistedCredential),
    #[error("refresh token unavailable")]
    NoRefresh,
    #[error("randomness unavailable")]
    Random,
    #[error("device authorization was denied")]
    Denied,
    #[error("device authorization expired")]
    Expired,
    #[error("device authorization cancelled")]
    Cancelled,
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
    fn restore_unsent(&mut self, state: &str, transaction: OAuthTransaction, time_ms: u64) {
        self.pending.retain(|_, p| p.expires_at_ms > time_ms);
        if transaction.expires_at_ms > time_ms
            && self.pending.len() < self.capacity
            && !self.pending.contains_key(state)
        {
            self.pending.insert(state.to_owned(), transaction);
        }
    }
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// Keep one manager per provider. The store coordinates writers across managers and processes.
/// Pending authorization states are process-local and disappear on restart.
pub struct OAuthManager<S> {
    config: OAuthConfig,
    store: Arc<S>,
    http: reqwest::Client,
    pending: Mutex<OAuthStates>,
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

// Native clients may receive authorization on loopback; hosted callbacks require TLS.
fn redirect_valid(url: &Url) -> bool {
    endpoint_valid(url) && url.query().is_none() && url.host_str().is_some()
}

impl<S: TokenStore> OAuthManager<S> {
    pub fn new(config: OAuthConfig, store: Arc<S>) -> Result<Self, OAuthError> {
        if !redirect_valid(&config.redirect_uri)
            || !endpoint_valid(&config.authorization_endpoint)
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
        })
    }

    pub async fn authorize(&self, scope: CredentialScope) -> Result<Url, OAuthError> {
        scope.validate()?;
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
        scope.validate()?;
        if code.is_empty() {
            return Err(OAuthError::State);
        }
        let _lease = self.store.acquire(scope).await?;
        let p = self.pending.lock().await.consume(
            state,
            &scope.integration,
            Some(&scope.user),
            now(),
        )?;
        let token = match self
            .exchange(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.config.redirect_uri.as_str()),
                ("code_verifier", &p.code_verifier),
            ])
            .await
        {
            Ok(token) => token,
            Err(OAuthError::Connection) => {
                // A connection failure occurs before the request is sent.
                // Keep the original verifier and expiry for an explicit retry.
                self.pending.lock().await.restore_unsent(state, p, now());
                return Err(OAuthError::Connection);
            }
            Err(error) => return Err(error),
        };
        persist_credential(self.store.as_ref(), scope, &token).await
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
        let response = self
            .http
            .post(self.config.token_endpoint.clone())
            .form(&form)
            .send()
            .await
            .map_err(|error| {
                if error.is_connect() {
                    OAuthError::Connection
                } else {
                    OAuthError::ExchangeUncertain
                }
            })?;
        if !response.status().is_success() {
            return Err(if response.status().is_server_error() {
                OAuthError::ExchangeUncertain
            } else {
                OAuthError::Provider
            });
        }
        const MAX_TOKEN_RESPONSE: usize = 64 * 1024;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_TOKEN_RESPONSE as u64)
        {
            return Err(OAuthError::ExchangeUncertain);
        }
        use futures_util::StreamExt;
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| OAuthError::ExchangeUncertain)?;
            if chunk.len() > MAX_TOKEN_RESPONSE.saturating_sub(bytes.len()) {
                return Err(OAuthError::ExchangeUncertain);
            }
            bytes.extend_from_slice(&chunk);
        }
        let response: Response =
            serde_json::from_slice(&bytes).map_err(|_| OAuthError::ExchangeUncertain)?;
        if response.access_token.is_empty() {
            return Err(OAuthError::Provider);
        }
        Ok(OAuthToken {
            refresh_pending: false,
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_at_ms: response
                .expires_in
                .map(|s| now().saturating_add(s.saturating_mul(1000))),
        })
    }

    pub async fn credential(&self, scope: &CredentialScope) -> Result<OAuthToken, OAuthError> {
        scope.validate()?;
        let _lease = self.store.acquire(scope).await?;
        let old = self.store.load(scope).await?.ok_or(OAuthError::NoRefresh)?;
        if old.refresh_pending {
            return Err(OAuthError::ExchangeUncertain);
        }
        if old
            .expires_at_ms
            .is_none_or(|t| t > now().saturating_add(30_000))
        {
            return Ok(old);
        }
        self.refresh_locked(scope, old).await
    }

    /// Refresh a rejected credential without rotating twice across processes.
    pub async fn refresh_rejected(
        &self,
        scope: &CredentialScope,
        rejected: &str,
    ) -> Result<OAuthToken, OAuthError> {
        scope.validate()?;
        let _lease = self.store.acquire(scope).await?;
        let old = self.store.load(scope).await?.ok_or(OAuthError::NoRefresh)?;
        if old.refresh_pending {
            return Err(OAuthError::ExchangeUncertain);
        }
        if old.access_token != rejected {
            return Ok(old);
        }
        self.refresh_locked(scope, old).await
    }

    // The caller holds the scope lease through the durable barrier, exchange
    // and save. A crash or ambiguous response requires host recovery.
    async fn refresh_locked(
        &self,
        scope: &CredentialScope,
        old: OAuthToken,
    ) -> Result<OAuthToken, OAuthError> {
        let refresh = old.refresh_token.as_deref().ok_or(OAuthError::NoRefresh)?;
        let mut pending = old.clone();
        pending.refresh_pending = true;
        self.store.save(scope, &pending).await?;
        let mut token = match self
            .exchange(&[("grant_type", "refresh_token"), ("refresh_token", refresh)])
            .await
        {
            Ok(token) => token,
            Err(OAuthError::Connection) => {
                self.store.save(scope, &old).await?;
                return Err(OAuthError::Connection);
            }
            Err(error) => return Err(error),
        };
        if token.refresh_token.is_none() {
            token.refresh_token = old.refresh_token;
        }
        persist_credential(self.store.as_ref(), scope, &token).await?;
        Ok(token)
    }

    /// Validate the actual redirect destination before consuming state.
    pub async fn callback_url(
        &self,
        scope: &CredentialScope,
        callback: &Url,
    ) -> Result<(), OAuthError> {
        let mut destination = callback.clone();
        destination.set_query(None);
        destination.set_fragment(None);
        if destination != self.config.redirect_uri || callback.fragment().is_some() {
            return Err(OAuthError::State);
        }
        let mut state = None;
        let mut code = None;
        for (key, value) in callback.query_pairs() {
            match key.as_ref() {
                "state" if state.is_none() => state = Some(value.into_owned()),
                "code" if code.is_none() => code = Some(value.into_owned()),
                "state" | "code" | "error" => return Err(OAuthError::State),
                _ => {}
            }
        }
        self.callback(
            scope,
            state.as_deref().ok_or(OAuthError::State)?,
            code.as_deref().ok_or(OAuthError::State)?,
        )
        .await
    }

    /// Persist a credential recovered by the host after a failed save.
    pub async fn recover_credential(
        &self,
        credential: UnpersistedCredential,
    ) -> Result<(), OAuthError> {
        credential.scope.validate()?;
        let _lease = self.store.acquire(&credential.scope).await?;
        let current = self.store.load(&credential.scope).await?;
        if current
            .as_ref()
            .is_some_and(|t| !t.refresh_pending && t != &credential.token)
        {
            return Err(OAuthError::State);
        }
        persist_credential(self.store.as_ref(), &credential.scope, &credential.token).await
    }

    pub async fn revoke(&self, scope: &CredentialScope) -> Result<(), OAuthError> {
        let policy = if self.config.revocation_endpoint.is_some() {
            RevocationPolicy::RemoteRequired
        } else {
            RevocationPolicy::LocalOnly
        };
        self.revoke_with_policy(scope, policy).await.map(|_| ())
    }

    pub async fn revoke_with_policy(
        &self,
        scope: &CredentialScope,
        policy: RevocationPolicy,
    ) -> Result<RemoteRevocation, OAuthError> {
        scope.validate()?;
        let _lease = self.store.acquire(scope).await?;
        let token = self.store.load(scope).await?;
        let mut outcome = RemoteRevocation::NotRequested;
        if policy != RevocationPolicy::LocalOnly
            && let Some(token) = token
        {
            let success = if let Some(endpoint) = &self.config.revocation_endpoint {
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
                    .is_ok_and(|response| response.status().is_success())
            } else {
                false
            };
            outcome = if success {
                RemoteRevocation::Revoked
            } else {
                RemoteRevocation::Failed
            };
            if !success && policy == RevocationPolicy::RemoteRequired {
                return Err(OAuthError::Provider);
            }
        }
        self.store.delete(scope).await?;
        Ok(outcome)
    }
}

#[cfg(target_os = "linux")]
mod secret_service;
#[cfg(target_os = "linux")]
pub use secret_service::SecretServiceTokenStore;

mod device;
pub use device::DeviceAuthorization;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_vectora_oauth_variables_without_cross_provider_fallback() {
        let variables = HashMap::from([
            ("GOOGLE_ACCESS_TOKEN".into(), "access".into()),
            ("GOOGLE_REFRESH_TOKEN".into(), "refresh".into()),
            ("GOOGLE_TOKEN_EXPIRES_AT".into(), "1700000000.25".into()),
            ("GITHUB_TOKEN".into(), "github".into()),
            ("GITHUB_REFRESH_TOKEN".into(), "github-refresh".into()),
        ]);
        let google = import_vectora_oauth_variables("GOOGLE_ACCESS_TOKEN", &variables)
            .unwrap()
            .unwrap();
        assert_eq!(google.access_token, "access");
        assert_eq!(google.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(google.expires_at_ms, Some(1_700_000_000_250));
        let mut milliseconds = variables.clone();
        milliseconds.insert("GOOGLE_TOKEN_EXPIRES_AT".into(), "1700000000250".into());
        assert_eq!(
            import_vectora_oauth_variables("GOOGLE_ACCESS_TOKEN", &milliseconds)
                .unwrap()
                .unwrap()
                .expires_at_ms,
            Some(1_700_000_000_250)
        );
        let github = import_vectora_oauth_variables("GITHUB_TOKEN", &variables)
            .unwrap()
            .unwrap();
        assert_eq!(github.refresh_token.as_deref(), Some("github-refresh"));
        assert!(
            import_vectora_oauth_variables("OTHER_TOKEN", &variables)
                .unwrap()
                .is_none()
        );
        assert!(import_vectora_oauth_variables("../TOKEN", &variables).is_err());
        for expiry in ["NaN", "inf", "-1", "invalid"] {
            let mut invalid = variables.clone();
            invalid.insert("GOOGLE_TOKEN_EXPIRES_AT".into(), expiry.into());
            assert!(import_vectora_oauth_variables("GOOGLE_ACCESS_TOKEN", &invalid).is_err());
        }
    }

    #[derive(Default)]
    struct Store(
        Mutex<HashMap<CredentialScope, OAuthToken>>,
        std::sync::Mutex<HashMap<CredentialScope, Arc<Mutex<()>>>>,
    );
    struct Lease(#[allow(dead_code)] tokio::sync::OwnedMutexGuard<()>);
    impl TokenLease for Lease {}
    #[async_trait]
    impl TokenStore for Store {
        async fn acquire(
            &self,
            scope: &CredentialScope,
        ) -> Result<Box<dyn TokenLease>, OAuthError> {
            let lock = self
                .1
                .lock()
                .map_err(|_| OAuthError::Store)?
                .entry(scope.clone())
                .or_default()
                .clone();
            Ok(Box::new(Lease(lock.lock_owned().await)))
        }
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

    struct FailingSave;
    #[async_trait]
    impl TokenStore for FailingSave {
        async fn acquire(&self, _: &CredentialScope) -> Result<Box<dyn TokenLease>, OAuthError> {
            Err(OAuthError::Store)
        }
        async fn load(&self, _: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError> {
            Err(OAuthError::Store)
        }
        async fn save(&self, _: &CredentialScope, _: &OAuthToken) -> Result<(), OAuthError> {
            Err(OAuthError::Store)
        }
        async fn delete(&self, _: &CredentialScope) -> Result<(), OAuthError> {
            Err(OAuthError::Store)
        }
    }

    #[tokio::test]
    async fn failed_persistence_preserves_rotated_token_without_logging_it() {
        let scope = CredentialScope {
            user: "account".into(),
            integration: "provider".into(),
        };
        let token = OAuthToken {
            refresh_pending: false,
            access_token: "private-access".into(),
            refresh_token: Some("private-refresh".into()),
            expires_at_ms: None,
        };
        let error = persist_credential(&FailingSave, &scope, &token)
            .await
            .unwrap_err();
        assert!(!format!("{error:?} {error}").contains("private"));
        let OAuthError::Unpersisted(recovery) = error else {
            panic!("missing recovery")
        };
        assert_eq!(recovery.scope(), &scope);
        assert!(recovery.into_token() == token);
    }

    #[tokio::test]
    async fn leases_serialize_same_scope_without_blocking_other_scopes() {
        let store = Store::default();
        let scope = CredentialScope {
            user: "a".into(),
            integration: "one".into(),
        };
        let other = CredentialScope {
            user: "b".into(),
            integration: "one".into(),
        };
        let lease = store.acquire(&scope).await.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), store.acquire(&scope))
                .await
                .is_err()
        );
        let other_lease =
            tokio::time::timeout(std::time::Duration::from_secs(1), store.acquire(&other))
                .await
                .unwrap()
                .unwrap();
        drop(other_lease);
        drop(lease);
        assert!(store.acquire(&scope).await.is_ok());
    }

    #[tokio::test]
    async fn file_leases_exclude_independent_openers_and_release_on_drop() {
        let directory = std::env::temp_dir().join(format!("engine-oauth-{}", random().unwrap()));
        std::fs::create_dir(&directory).unwrap();
        let scope = CredentialScope {
            user: "a".into(),
            integration: "one".into(),
        };
        let other = CredentialScope {
            user: "a".into(),
            integration: "two".into(),
        };
        let lease = file_token_lease(&directory, &scope).await.unwrap();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(80),
                file_token_lease(&directory, &scope)
            )
            .await
            .is_err()
        );
        drop(file_token_lease(&directory, &other).await.unwrap());
        drop(lease);
        drop(file_token_lease(&directory, &scope).await.unwrap());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn redirect_rejects_insecure_and_ambiguous_targets() {
        for uri in [
            "http://example.org/callback",
            "https://user@example.org/callback",
            "https://example.org/callback#fragment",
            "https://example.org/callback?state=fixed",
        ] {
            assert!(!redirect_valid(&uri.parse().unwrap()));
        }
        for uri in [
            "https://example.org/callback",
            "http://127.0.0.1:1234/callback",
            "http://localhost/callback",
        ] {
            assert!(redirect_valid(&uri.parse().unwrap()));
        }
    }

    struct ProcessStore(std::path::PathBuf);

    #[async_trait]
    impl TokenStore for ProcessStore {
        async fn acquire(
            &self,
            scope: &CredentialScope,
        ) -> Result<Box<dyn TokenLease>, OAuthError> {
            file_token_lease(&self.0, scope).await
        }
        async fn load(&self, _: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError> {
            let bytes = std::fs::read(self.0.join("token.json")).map_err(|_| OAuthError::Store)?;
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| OAuthError::Store)
        }
        async fn save(&self, _: &CredentialScope, token: &OAuthToken) -> Result<(), OAuthError> {
            let bytes = serde_json::to_vec(token).map_err(|_| OAuthError::Store)?;
            std::fs::write(self.0.join("token.json"), bytes).map_err(|_| OAuthError::Store)
        }
        async fn delete(&self, _: &CredentialScope) -> Result<(), OAuthError> {
            Err(OAuthError::Store)
        }
    }

    #[tokio::test]
    #[ignore = "subprocess helper for cross-process refresh regression"]
    async fn refresh_child() {
        let directory = std::env::var_os("ENGINE_TEST_REFRESH_DIR").unwrap().into();
        let endpoint = std::env::var("ENGINE_TEST_REFRESH_ENDPOINT").unwrap();
        let manager = OAuthManager::new(
            OAuthConfig {
                authorization_endpoint: "https://example.org/auth".parse().unwrap(),
                token_endpoint: endpoint.parse().unwrap(),
                revocation_endpoint: None,
                client_id: "client".into(),
                client_secret: None,
                redirect_uri: "http://localhost/callback".parse().unwrap(),
                scopes: vec![],
            },
            Arc::new(ProcessStore(directory)),
        )
        .unwrap();
        let scope = CredentialScope {
            user: "account".into(),
            integration: "provider".into(),
        };
        let token = manager.credential(&scope).await.unwrap();
        assert_eq!(token.access_token, "rotated");
    }

    #[tokio::test]
    async fn independent_processes_refresh_a_rotating_token_once() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
            process::Command,
        };
        let directory =
            std::env::temp_dir().join(format!("engine-refresh-test-{}", random().unwrap()));
        std::fs::create_dir(&directory).unwrap();
        let initial = OAuthToken {
            refresh_pending: false,
            access_token: "expired".into(),
            refresh_token: Some("old-refresh".into()),
            expires_at_ms: Some(0),
        };
        std::fs::write(
            directory.join("token.json"),
            serde_json::to_vec(&initial).unwrap(),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/token", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let count = socket.read(&mut request).await.unwrap();
            assert!(count > 0);
            let body =
                r#"{"access_token":"rotated","refresh_token":"new-refresh","expires_in":3600}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            drop(socket);
            tokio::time::timeout(std::time::Duration::from_millis(300), listener.accept())
                .await
                .is_err()
        });
        let executable = std::env::current_exe().unwrap();
        let mut children = Vec::new();
        for _ in 0..2 {
            children.push(
                Command::new(&executable)
                    .args(["--ignored", "--exact", "oauth::tests::refresh_child"])
                    .env("ENGINE_TEST_REFRESH_DIR", &directory)
                    .env("ENGINE_TEST_REFRESH_ENDPOINT", &endpoint)
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap(),
            );
        }
        for child in children {
            let output = child.wait_with_output().await.unwrap();
            assert!(output.status.success(), "refresh subprocess failed");
        }
        assert!(
            server.await.unwrap(),
            "refresh token was exchanged more than once"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn uncertain_exchange_cannot_replay_the_callback() {
        use tokio::{io::AsyncReadExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/token", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 4096];
            assert!(socket.read(&mut bytes).await.unwrap() > 0);
            // The provider received the request and closed without a response.
        });
        let manager = OAuthManager::new(
            OAuthConfig {
                authorization_endpoint: "https://example.org/auth".parse().unwrap(),
                token_endpoint: endpoint.parse().unwrap(),
                revocation_endpoint: None,
                client_id: "client".into(),
                client_secret: None,
                redirect_uri: "http://localhost/callback".parse().unwrap(),
                scopes: vec![],
            },
            Arc::new(Store::default()),
        )
        .unwrap();
        let scope = CredentialScope {
            user: "a".into(),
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
            manager.callback(&scope, &state, "code").await,
            Err(OAuthError::ExchangeUncertain)
        );
        server.await.unwrap();
        assert_eq!(
            manager.callback(&scope, &state, "code").await,
            Err(OAuthError::State)
        );
    }

    fn test_manager(store: Arc<Store>, endpoint: &str) -> OAuthManager<Store> {
        OAuthManager::new(
            OAuthConfig {
                authorization_endpoint: "https://example.org/auth".parse().unwrap(),
                token_endpoint: endpoint.parse().unwrap(),
                revocation_endpoint: None,
                client_id: "client".into(),
                client_secret: None,
                redirect_uri: "http://localhost/callback".parse().unwrap(),
                scopes: vec!["read".into()],
            },
            store,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn ambiguous_refresh_is_durable_and_never_repeated() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/token", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut data = [0; 4096];
            assert!(socket.read(&mut data).await.unwrap() > 0);
        });
        let store = Arc::new(Store::default());
        let scope = CredentialScope {
            user: "user".into(),
            integration: "integration".into(),
        };
        store
            .save(
                &scope,
                &OAuthToken {
                    access_token: "old".into(),
                    refresh_token: Some("rotating".into()),
                    expires_at_ms: Some(0),
                    refresh_pending: false,
                },
            )
            .await
            .unwrap();
        let manager = test_manager(store.clone(), &endpoint);
        assert!(matches!(
            manager.credential(&scope).await,
            Err(OAuthError::ExchangeUncertain)
        ));
        server.await.unwrap();
        assert!(store.load(&scope).await.unwrap().unwrap().refresh_pending);
        assert!(matches!(
            manager.credential(&scope).await,
            Err(OAuthError::ExchangeUncertain)
        ));
        assert!(matches!(
            manager.refresh_rejected(&scope, "old").await,
            Err(OAuthError::ExchangeUncertain)
        ));
    }

    #[tokio::test]
    async fn redirect_validation_preserves_state_and_revocation_policy_is_explicit() {
        let store = Arc::new(Store::default());
        let manager = test_manager(store.clone(), "http://127.0.0.1:1/token");
        let scope = CredentialScope {
            user: "user".into(),
            integration: "integration".into(),
        };
        let url = manager.authorize(scope.clone()).await.unwrap();
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        assert!(
            url.query_pairs()
                .any(|(k, v)| k == "code_challenge_method" && v == "S256")
        );
        let wrong: Url = format!("http://localhost/other?state={state}&code=x")
            .parse()
            .unwrap();
        assert_eq!(
            manager.callback_url(&scope, &wrong).await,
            Err(OAuthError::State)
        );
        let duplicate: Url = format!("http://localhost/callback?state={state}&state=x&code=x")
            .parse()
            .unwrap();
        assert_eq!(
            manager.callback_url(&scope, &duplicate).await,
            Err(OAuthError::State)
        );
        let valid: Url = format!("http://localhost/callback?state={state}&code=x")
            .parse()
            .unwrap();
        assert_eq!(
            manager.callback_url(&scope, &valid).await,
            Err(OAuthError::Connection)
        );
        store
            .save(
                &scope,
                &OAuthToken {
                    access_token: "a".into(),
                    refresh_token: None,
                    expires_at_ms: None,
                    refresh_pending: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            manager
                .revoke_with_policy(&scope, RevocationPolicy::RemoteRequired)
                .await,
            Err(OAuthError::Provider)
        );
        assert!(store.load(&scope).await.unwrap().is_some());
        assert_eq!(
            manager
                .revoke_with_policy(&scope, RevocationPolicy::LocalEvenIfRemoteFails)
                .await
                .unwrap(),
            RemoteRevocation::Failed
        );
        assert!(store.load(&scope).await.unwrap().is_none());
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
            Err(OAuthError::Connection)
        );
        // A connection failure leaves the scoped transaction available for retry.
        assert_eq!(
            manager.callback(&scope, &state, "code").await,
            Err(OAuthError::Connection)
        );
    }

    #[test]
    fn contract_oauth_secret_service_store_linux_portion() {
        let capability = DESCRIPTOR.capability("oauth.secret-service-store").unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("Linux"));
        #[cfg(target_os = "linux")]
        let _ = std::any::type_name::<SecretServiceTokenStore>();
    }
}
