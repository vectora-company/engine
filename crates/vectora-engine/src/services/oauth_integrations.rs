//! Public Services integration broker. No Vectora account or device is required.
use super::{BrokerConsent, ServicesClient, ServicesError, validate_base};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use engine_oauth::oauth::persist_credential;
use engine_oauth::{CredentialScope, OAuthToken, TokenStore};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

/// The verifier is private and must never be logged or sent to the browser.
pub struct IntegrationTransaction {
    pub authorization_url: Url,
    provider: String,
    state: String,
    verifier: String,
    deadline: Instant,
    broker: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    state: String,
    authorization_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResultBody {
    provider: String,
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshBody {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

// The broker may only direct a browser to the provider's authorization host.
pub(super) fn authorization_host(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "github" => "github.com",
        "gitlab" => "gitlab.com",
        "google" => "accounts.google.com",
        p if p.starts_with("google-")
            && matches!(
                p,
                "google-calendar"
                    | "google-docs"
                    | "google-sheets"
                    | "google-slides"
                    | "google-forms"
                    | "google-photos"
                    | "google-tasks"
                    | "google-contacts"
                    | "google-classroom"
                    | "google-analytics"
                    | "google-search-console"
                    | "google-ads"
            ) =>
        {
            "accounts.google.com"
        }
        "youtube" => "accounts.google.com",
        "outlook-mail" | "outlook-calendar" | "onedrive" | "sharepoint" | "excel"
        | "microsoft-todo" | "microsoft-teams" | "microsoft" => "login.microsoftonline.com",
        "jira" | "confluence" => "auth.atlassian.com",
        "bitbucket" => "bitbucket.org",
        "mailchimp" => "login.mailchimp.com",
        "hubspot" => "app.hubspot.com",
        "zoom" => "zoom.us",
        "reddit" => "www.reddit.com",
        "pinterest" => "www.pinterest.com",
        "x" => "x.com",
        "twitch" => "id.twitch.tv",
        "tiktok" => "www.tiktok.com",
        "instagram" => "www.instagram.com",
        "threads" => "threads.net",
        "facebook-pages" => "www.facebook.com",
        "slack" => "slack.com",
        "linear" => "linear.app",
        "notion" => "api.notion.com",
        "discord" => "discord.com",
        "asana" => "app.asana.com",
        "spotify" => "accounts.spotify.com",
        "linkedin" => "www.linkedin.com",
        "dropbox" => "www.dropbox.com",
        "figma" => "www.figma.com",
        "clickup" => "app.clickup.com",
        "pipedrive" => "oauth.pipedrive.com",
        "airtable" => "airtable.com",
        "todoist" => "app.todoist.com",
        "monday" => "auth.monday.com",
        "canva" => "www.canva.com",
        _ => return None,
    })
}

/// Authorization endpoints mirror the Services provider definitions. Host and
/// path are both checked before returning a URL to the browser.
pub(super) fn authorization_path_allowed(host: &str, path: &str) -> bool {
    match host {
        "accounts.google.com" => matches!(path, "/o/oauth2/v2/auth"),
        "accounts.spotify.com" => matches!(path, "/authorize"),
        "airtable.com" => matches!(path, "/oauth2/v1/authorize"),
        "api.notion.com" => matches!(path, "/v1/oauth/authorize"),
        "app.asana.com" => matches!(path, "/-/oauth_authorize"),
        "app.clickup.com" => matches!(path, "/api"),
        "app.hubspot.com" => matches!(path, "/oauth/authorize"),
        "app.todoist.com" => matches!(path, "/oauth/authorize"),
        "auth.atlassian.com" => matches!(path, "/authorize"),
        "auth.monday.com" => matches!(path, "/oauth2/authorize"),
        "bitbucket.org" => matches!(path, "/site/oauth2/authorize"),
        "discord.com" => matches!(path, "/oauth2/authorize"),
        "github.com" => matches!(path, "/login/oauth/authorize"),
        "gitlab.com" => matches!(path, "/oauth/authorize"),
        "id.twitch.tv" => matches!(path, "/oauth2/authorize"),
        "linear.app" => matches!(path, "/oauth/authorize"),
        "login.mailchimp.com" => matches!(path, "/oauth2/authorize"),
        "login.microsoftonline.com" => matches!(path, "/common/oauth2/v2.0/authorize"),
        "oauth.pipedrive.com" => matches!(path, "/oauth/authorize"),
        "slack.com" => matches!(path, "/oauth/v2/authorize"),
        "threads.net" => matches!(path, "/oauth/authorize"),
        "www.canva.com" => matches!(path, "/api/oauth/authorize"),
        "www.dropbox.com" => matches!(path, "/oauth2/authorize"),
        "www.facebook.com" => matches!(path, "/v23.0/dialog/oauth"),
        "www.figma.com" => matches!(path, "/oauth"),
        "www.instagram.com" => matches!(path, "/oauth/authorize"),
        "www.linkedin.com" => matches!(path, "/oauth/v2/authorization"),
        "www.pinterest.com" => matches!(path, "/oauth/"),
        "www.reddit.com" => matches!(path, "/api/v1/authorize"),
        "www.tiktok.com" => matches!(path, "/v2/auth/authorize/"),
        "x.com" => matches!(path, "/i/oauth2/authorize"),
        "zoom.us" => matches!(path, "/oauth/authorize"),
        _ => false,
    }
}

/// Services enables PKCE for these providers. Other integrations may
/// explicitly omit it in their provider configuration.
pub(super) fn requires_pkce(provider: &str) -> bool {
    matches!(
        provider,
        "github"
            | "gitlab"
            | "google"
            | "youtube"
            | "outlook-mail"
            | "outlook-calendar"
            | "onedrive"
            | "sharepoint"
            | "excel"
            | "microsoft-todo"
            | "microsoft-teams"
            | "x"
            | "linear"
            | "asana"
            | "dropbox"
            | "figma"
            | "airtable"
            | "todoist"
            | "canva"
    ) || provider.starts_with("google-")
}

pub(super) fn valid_authorization_url(url: &Url, provider: &str) -> bool {
    let Some(host) = authorization_host(provider) else {
        return false;
    };
    if url.scheme() != "https"
        || url.host_str() != Some(host)
        || !authorization_path_allowed(host, url.path())
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let methods: Vec<_> = url
        .query_pairs()
        .filter(|(k, _)| k == "code_challenge_method")
        .collect();
    let challenges: Vec<_> = url
        .query_pairs()
        .filter(|(k, _)| k == "code_challenge")
        .collect();
    if methods.is_empty() && challenges.is_empty() {
        return !requires_pkce(provider);
    }
    methods.len() == 1
        && methods[0].1 == "S256"
        && challenges.len() == 1
        && challenges[0].1.len() == 43
        && challenges[0]
            .1
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_state(state: &str) -> bool {
    state.len() == 64
        && state
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn token(
    access: String,
    refresh: Option<String>,
    expires: Option<u64>,
) -> Result<OAuthToken, ServicesError> {
    if access.is_empty()
        || access.len() > 8192
        || refresh
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 4096)
    {
        return Err(ServicesError::Response);
    }
    let now: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ServicesError::Invalid)?
        .as_millis()
        .try_into()
        .map_err(|_| ServicesError::Invalid)?;
    Ok(OAuthToken {
        access_token: access,
        refresh_token: refresh,
        expires_at_ms: expires.map(|s| now.saturating_add(s.saturating_mul(1000))),
        refresh_pending: false,
    })
}

/// Unauthenticated broker client. It never sends a Services account token.
pub struct IntegrationOAuthClient {
    base: Url,
    http: Client,
}

impl IntegrationOAuthClient {
    pub fn new(base: &str, timeout: Duration) -> Result<Self, ServicesError> {
        let base = validate_base(base, timeout)?;
        let http = Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ServicesError::Invalid)?;
        Ok(Self { base, http })
    }

    fn endpoint(&self, parts: &[&str]) -> Result<Url, ServicesError> {
        let mut url = self.base.clone();
        let mut path = url
            .path_segments_mut()
            .map_err(|_| ServicesError::Invalid)?;
        path.pop_if_empty().push("oauth").push("integrations");
        for part in parts {
            path.push(part);
        }
        drop(path);
        Ok(url)
    }

    pub async fn providers(&self) -> Result<Vec<String>, ServicesError> {
        #[derive(Deserialize)]
        struct Providers {
            providers: Vec<String>,
        }
        let response = self
            .http
            .get(self.endpoint(&["providers"])?)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        let bytes = ServicesClient::read_response(response).await?;
        let result: Providers =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        Ok(result
            .providers
            .into_iter()
            .filter(|p| authorization_host(p).is_some())
            .collect())
    }

    pub async fn begin(
        &self,
        provider: &str,
        consent: BrokerConsent,
    ) -> Result<IntegrationTransaction, ServicesError> {
        if consent != BrokerConsent::Allow {
            return Err(ServicesError::Forbidden);
        }
        authorization_host(provider).ok_or(ServicesError::Invalid)?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| ServicesError::Transport)?;
        let verifier = URL_SAFE_NO_PAD.encode(random);
        let hash = Sha256::digest(verifier.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let response = self
            .http
            .post(self.endpoint(&[provider, "start"])?)
            .json(&serde_json::json!({"claimHash": hash}))
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        let bytes = ServicesClient::read_response(response).await?;
        let start: Start = serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        let url = Url::parse(&start.authorization_url).map_err(|_| ServicesError::Response)?;
        let states: Vec<_> = url.query_pairs().filter(|(k, _)| k == "state").collect();
        if !valid_state(&start.state)
            || !valid_authorization_url(&url, provider)
            || states.len() != 1
            || states[0].1 != start.state
        {
            return Err(ServicesError::Response);
        }
        Ok(IntegrationTransaction {
            authorization_url: url,
            provider: provider.into(),
            state: start.state,
            verifier,
            deadline: Instant::now() + Duration::from_secs(300),
            broker: self.base.clone(),
        })
    }

    /// A successful result is consumed once by Services. A lost response requires new authorization.
    pub async fn poll(
        &self,
        transaction: &IntegrationTransaction,
    ) -> Result<Option<OAuthToken>, ServicesError> {
        if transaction.deadline <= Instant::now() || transaction.broker != self.base {
            return Err(ServicesError::Invalid);
        }
        let response = self
            .http
            .post(self.endpoint(&[&transaction.provider, "result", &transaction.state])?)
            .json(&serde_json::json!({"verifier": transaction.verifier}))
            .send()
            .await
            .map_err(|_| ServicesError::ExchangeUncertain)?;
        if response.status() == StatusCode::ACCEPTED {
            return Ok(None);
        }
        let bytes = ServicesClient::read_response(response).await?;
        let result: ResultBody =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        if result.provider != transaction.provider {
            return Err(ServicesError::Response);
        }
        if result.error.is_some() {
            return Err(ServicesError::OAuthDenied);
        }
        Ok(Some(token(
            result.access_token.ok_or(ServicesError::Response)?,
            result.refresh_token,
            result.expires_in,
        )?))
    }

    pub async fn refresh(
        &self,
        provider: &str,
        refresh: &str,
        consent: BrokerConsent,
    ) -> Result<OAuthToken, ServicesError> {
        if consent != BrokerConsent::Allow {
            return Err(ServicesError::Forbidden);
        }
        if authorization_host(provider).is_none() || refresh.is_empty() || refresh.len() > 4096 {
            return Err(ServicesError::Invalid);
        }
        let response = self
            .http
            .post(self.endpoint(&[provider, "refresh"])?)
            .json(&serde_json::json!({"refreshToken": refresh}))
            .send()
            .await
            .map_err(|_| ServicesError::ExchangeUncertain)?;
        match response.status() {
            StatusCode::UNAUTHORIZED => return Err(ServicesError::RefreshRevoked),
            status if status.is_server_error() => return Err(ServicesError::ExchangeUncertain),
            _ => {}
        }
        let bytes = ServicesClient::read_response(response).await?;
        let result: RefreshBody =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::ExchangeUncertain)?;
        token(result.access_token, result.refresh_token, result.expires_in)
            .map_err(|_| ServicesError::ExchangeUncertain)
    }

    /// Store a result under a host-owned scope. The scope must identify this provider.
    pub async fn store_result<S: TokenStore>(
        &self,
        store: &S,
        scope: &CredentialScope,
        transaction: &IntegrationTransaction,
        replace: bool,
    ) -> Result<bool, ServicesError> {
        if scope.integration != transaction.provider || scope.validate().is_err() {
            return Err(ServicesError::Invalid);
        }
        let _lease = store
            .acquire(scope)
            .await
            .map_err(|_| ServicesError::Transport)?;
        if !replace
            && store
                .load(scope)
                .await
                .map_err(|_| ServicesError::Transport)?
                .is_some()
        {
            return Err(ServicesError::Forbidden);
        }
        let Some(token) = self.poll(transaction).await? else {
            return Ok(false);
        };
        persist_credential(store, scope, &token)
            .await
            .map_err(ServicesError::CredentialPersistence)?;
        Ok(true)
    }

    /// Hold the store lease and persist a barrier before sending a rotating token.
    pub async fn refresh_credential<S: TokenStore>(
        &self,
        store: &S,
        scope: &CredentialScope,
        consent: BrokerConsent,
    ) -> Result<OAuthToken, ServicesError> {
        if consent != BrokerConsent::Allow {
            return Err(ServicesError::Forbidden);
        }
        if scope.validate().is_err() || authorization_host(&scope.integration).is_none() {
            return Err(ServicesError::Invalid);
        }
        let _lease = store
            .acquire(scope)
            .await
            .map_err(|_| ServicesError::Transport)?;
        let old = store
            .load(scope)
            .await
            .map_err(|_| ServicesError::Transport)?
            .ok_or(ServicesError::NotFound)?;
        if old.refresh_pending {
            return Err(ServicesError::ExchangeUncertain);
        }
        let refresh = old
            .refresh_token
            .as_deref()
            .ok_or(ServicesError::RefreshRevoked)?;
        let mut pending = old.clone();
        pending.refresh_pending = true;
        store
            .save(scope, &pending)
            .await
            .map_err(|_| ServicesError::Transport)?;
        let mut updated = self.refresh(&scope.integration, refresh, consent).await?;
        if updated.refresh_token.is_none() {
            updated.refresh_token = old.refresh_token;
        }
        persist_credential(store, scope, &updated)
            .await
            .map_err(ServicesError::CredentialPersistence)?;
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_oauth::OAuthError;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn request(socket: &mut tokio::net::TcpStream) -> (String, serde_json::Value) {
        let mut bytes = Vec::new();
        let mut buf = [0; 1024];
        let end = loop {
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
            if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            assert!(bytes.len() < 16384);
        };
        let header = String::from_utf8(bytes[..end].to_vec()).unwrap();
        let length = header
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while bytes.len() < end + length {
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
        }
        let body = if length == 0 {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&bytes[end..end + length]).unwrap()
        };
        (header, body)
    }

    async fn respond(socket: &mut tokio::net::TcpStream, status: &str, body: serde_json::Value) {
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    }

    #[test]
    fn authorization_requires_expected_path_and_pkce() {
        let valid = format!(
            "https://github.com/login/oauth/authorize?code_challenge_method=S256&code_challenge={}",
            "a".repeat(43)
        );
        assert!(valid_authorization_url(
            &Url::parse(&valid).unwrap(),
            "github"
        ));
        for invalid in [
            "https://github.com/login/oauth/authorize".to_owned(),
            valid.replace("S256", "plain"),
            valid.replace("/login/oauth/authorize", "/other"),
            valid.replace("github.com", "github.com.evil.test"),
            valid.replace("code_challenge=", "missing="),
            format!("{valid}&code_challenge_method=S256"),
        ] {
            assert!(!valid_authorization_url(
                &Url::parse(&invalid).unwrap(),
                "github"
            ));
        }
        assert!(valid_authorization_url(
            &Url::parse("https://slack.com/oauth/v2/authorize").unwrap(),
            "slack"
        ));
    }

    #[test]
    fn provider_hosts_are_exact_and_unknown_providers_are_rejected() {
        assert_eq!(
            authorization_host("google-calendar"),
            Some("accounts.google.com")
        );
        assert_eq!(authorization_host("figma"), Some("www.figma.com"));
        assert_eq!(authorization_host("slack"), Some("slack.com"));
        for id in ["", "../github", "google-evil", "github.com", "GitHub"] {
            assert_eq!(authorization_host(id), None);
        }
    }

    #[tokio::test]
    async fn public_broker_uses_proof_and_preserves_rotated_tokens() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let state = "a".repeat(64);
            let mut claim = String::new();
            for step in 0..5 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let (header, body) = request(&mut socket).await;
                assert!(!header.to_ascii_lowercase().contains("authorization:"));
                assert!(!header.to_ascii_lowercase().contains("x-vectora-token:"));
                let (status, response) = match step {
                    0 => {
                        assert!(header.starts_with("GET /oauth/integrations/providers "));
                        (
                            "200 OK",
                            serde_json::json!({"providers":["figma","unknown"]}),
                        )
                    }
                    1 => {
                        assert!(header.starts_with("POST /oauth/integrations/figma/start "));
                        claim = body["claimHash"].as_str().unwrap().into();
                        assert!(valid_state(&claim));
                        (
                            "200 OK",
                            serde_json::json!({"state":state,"authorizationUrl":format!("https://www.figma.com/oauth?state={state}&code_challenge_method=S256&code_challenge={}", "b".repeat(43))}),
                        )
                    }
                    2 | 3 => {
                        assert!(header.starts_with(&format!(
                            "POST /oauth/integrations/figma/result/{state} "
                        )));
                        let proof = body["verifier"].as_str().unwrap();
                        let hash = Sha256::digest(proof.as_bytes())
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>();
                        assert_eq!(hash, claim);
                        if step == 2 {
                            ("202 Accepted", serde_json::Value::Null)
                        } else {
                            (
                                "200 OK",
                                serde_json::json!({"provider":"figma","accessToken":"access","refreshToken":"refresh","expiresIn":3600}),
                            )
                        }
                    }
                    _ => {
                        assert!(header.starts_with("POST /oauth/integrations/figma/refresh "));
                        assert_eq!(body["refreshToken"], "refresh");
                        (
                            "200 OK",
                            serde_json::json!({"accessToken":"new","refreshToken":"rotated"}),
                        )
                    }
                };
                respond(&mut socket, status, response).await;
            }
        });
        let client = IntegrationOAuthClient::new(&base, Duration::from_secs(5)).unwrap();
        assert_eq!(client.providers().await.unwrap(), ["figma"]);
        assert!(matches!(
            client.begin("figma", BrokerConsent::Deny).await,
            Err(ServicesError::Forbidden)
        ));
        let transaction = client.begin("figma", BrokerConsent::Allow).await.unwrap();
        assert!(client.poll(&transaction).await.unwrap().is_none());
        let original = client.poll(&transaction).await.unwrap().unwrap();
        assert_eq!(original.refresh_token.as_deref(), Some("refresh"));
        let rotated = client
            .refresh("figma", "refresh", BrokerConsent::Allow)
            .await
            .unwrap();
        assert_eq!(rotated.refresh_token.as_deref(), Some("rotated"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_redirects_and_distinguishes_revocation_from_outage() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for step in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = request(&mut socket).await;
                let (status, body) = match step {
                    0 => (
                        "200 OK",
                        serde_json::json!({"state":"a".repeat(64),"authorizationUrl":format!("https://www.figma.com.evil.test/oauth?state={}", "a".repeat(64))}),
                    ),
                    1 => (
                        "401 Unauthorized",
                        serde_json::json!({"error":"refresh_revoked"}),
                    ),
                    _ => (
                        "503 Service Unavailable",
                        serde_json::json!({"error":"refresh_unavailable"}),
                    ),
                };
                respond(&mut socket, status, body).await;
            }
        });
        let client = IntegrationOAuthClient::new(&base, Duration::from_secs(5)).unwrap();
        assert!(matches!(
            client.begin("figma", BrokerConsent::Allow).await,
            Err(ServicesError::Response)
        ));
        assert!(matches!(
            client.refresh("figma", "old", BrokerConsent::Allow).await,
            Err(ServicesError::RefreshRevoked)
        ));
        assert!(matches!(
            client.refresh("figma", "old", BrokerConsent::Allow).await,
            Err(ServicesError::ExchangeUncertain)
        ));
        server.await.unwrap();
    }
    struct MemoryStore(tokio::sync::Mutex<Option<OAuthToken>>);
    struct Lease;
    impl engine_oauth::TokenLease for Lease {}
    #[async_trait::async_trait]
    impl TokenStore for MemoryStore {
        async fn acquire(
            &self,
            _: &CredentialScope,
        ) -> Result<Box<dyn engine_oauth::TokenLease>, OAuthError> {
            Ok(Box::new(Lease))
        }
        async fn load(&self, _: &CredentialScope) -> Result<Option<OAuthToken>, OAuthError> {
            Ok(self.0.lock().await.clone())
        }
        async fn save(&self, _: &CredentialScope, token: &OAuthToken) -> Result<(), OAuthError> {
            *self.0.lock().await = Some(token.clone());
            Ok(())
        }
        async fn delete(&self, _: &CredentialScope) -> Result<(), OAuthError> {
            *self.0.lock().await = None;
            Ok(())
        }
    }

    #[tokio::test]
    async fn uncertain_refresh_is_never_repeated() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = request(&mut socket).await;
            respond(
                &mut socket,
                "503 Service Unavailable",
                serde_json::json!({}),
            )
            .await;
        });
        let client = IntegrationOAuthClient::new(&base, Duration::from_secs(5)).unwrap();
        let scope = CredentialScope {
            user: "user".into(),
            integration: "figma".into(),
        };
        let store = MemoryStore(tokio::sync::Mutex::new(Some(
            token("access".into(), Some("refresh".into()), None).unwrap(),
        )));
        assert!(matches!(
            client
                .refresh_credential(&store, &scope, BrokerConsent::Allow)
                .await,
            Err(ServicesError::ExchangeUncertain)
        ));
        assert!(store.load(&scope).await.unwrap().unwrap().refresh_pending);
        assert!(matches!(
            client
                .refresh_credential(&store, &scope, BrokerConsent::Allow)
                .await,
            Err(ServicesError::ExchangeUncertain)
        ));
        server.await.unwrap();
    }
}
