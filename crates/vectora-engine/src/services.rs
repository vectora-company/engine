//! Optional client for the Vectora Services Library. Local resources remain usable offline.
use std::time::Duration;

use futures_util::SinkExt;
use futures_util::StreamExt;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio_websockets::{ClientBuilder, Limits, Message, WebSocketStream, tls::MaybeTlsStream};
use url::Url;

mod backup;
mod credential_sync;
mod devices;
mod gateway_supervisor;
mod host_catalog;
mod library_store;
mod mcp_registry;
mod memory_bucket;
mod oauth_broker;
mod reconciliation;
mod resource_sync;
mod session;
mod sqlite_sync;
mod sync_buckets;
mod sync_mcp;
mod sync_skills;
pub use backup::{BackupContents, BackupResource, CredentialConsent, EncryptedBackup};
pub use devices::ServiceDevice;
pub use gateway_supervisor::{GatewayHandler, GatewayReply, GatewayRunPolicy};
pub use host_catalog::{CatalogConfig, CatalogOperation};
pub use library_store::{InstalledArtifact, LibraryStore};
pub use mcp_registry::{McpConnection, McpRegistration, McpRegistry, RegisteredTransport};
pub use memory_bucket::{BucketRecord, ImportedBucket, MemoryBucket};
pub use oauth_broker::{BrokerConsent, BrokerTransaction};
pub use reconciliation::{
    LocalSyncStore, ResourceKey, SyncAction, SyncBase, SyncReport, reconcile_resources,
};
pub use resource_sync::{ResourceKind, ResourceRevision};
pub use session::ServicesSession;
pub use sqlite_sync::SqliteSyncStore;
pub use sync_buckets::BucketTarget;

const MAX_RESPONSE: usize = 25 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ServicesError {
    #[error("invalid Services configuration or resource identifier")]
    Invalid,
    #[error("Services authentication required")]
    Unauthorized,
    #[error("Services denied access")]
    Forbidden,
    #[error("Services resource not found")]
    NotFound,
    #[error("Services rate limit exceeded")]
    RateLimited,
    #[error("Services request failed")]
    Transport,
    #[error("Services response is invalid or too large")]
    Response,
    #[error("resource checksum mismatch")]
    Checksum,
    #[error("issued credential could not be persisted")]
    CredentialPersistence(#[source] crate::oauth::OAuthError),
    #[error("Services returned HTTP {0}")]
    Status(u16),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryKind {
    Skills,
    Mcp,
    MemoryBuckets,
}

impl LibraryKind {
    fn path(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Mcp => "mcp",
            Self::MemoryBuckets => "memory-buckets",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub id: String,
    pub kind: LibraryKind,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub origin: String,
    pub version: Option<String>,
    pub verified: bool,
    pub vectora_verified: bool,
    #[serde(flatten)]
    pub details: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryVersion {
    pub id: String,
    pub version: String,
    pub size_bytes: Option<u64>,
    pub checksum: Option<String>,
    pub status: String,
}

#[derive(Deserialize)]
struct Listing {
    entries: Vec<LibraryEntry>,
}

#[derive(Deserialize)]
pub struct LibraryItem {
    pub entry: LibraryEntry,
    pub versions: Vec<LibraryVersion>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub full_name: Option<String>,
    pub role: String,
    pub country: Option<String>,
    pub language: Option<String>,
    pub email_verified: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Organization {
    pub id: String,
    pub name: String,
    pub status: String,
    pub seat_limit: u32,
    pub seats_used: u32,
    pub role: String,
    pub member_status: String,
}

#[derive(Deserialize)]
struct Organizations {
    organizations: Vec<Organization>,
}

#[derive(Deserialize)]
struct OAuthProviders {
    providers: Vec<String>,
}

/// The host must persist this transaction with the account and device before
/// opening the authorization URL. Results require a confidential broker.
pub struct ServiceOAuthStart {
    pub provider: String,
    pub state: String,
    pub authorization_url: Url,
}

/// The gateway returns this secret only on registration. Store it in a
/// protected host credential store and never include it in logs.
#[derive(Deserialize)]
pub struct GatewayRegistration {
    pub token: String,
    pub subdomain: String,
    pub websocket_url: String,
    pub connector_secret: String,
}

#[derive(Deserialize)]
pub struct GatewayHealth {
    pub connected: bool,
    pub queued: u64,
}

/// Requests are delivered to the host for authorization. No local service is
/// exposed automatically.
#[derive(Deserialize)]
pub struct GatewayRequest {
    pub id: String,
    pub method: String,
    pub path: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: String,
    #[serde(rename = "enqueuedAt")]
    pub enqueued_at: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GatewayMessage {
    Request(GatewayRequest),
    Queued { items: Vec<GatewayRequest> },
    Ping,
    Health { connected: bool, queued: u64 },
}

pub struct GatewayConnection {
    socket: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
}

impl GatewayConnection {
    pub async fn receive(&mut self) -> Result<Option<GatewayMessage>, ServicesError> {
        loop {
            let message = self
                .socket
                .next()
                .await
                .ok_or(ServicesError::Transport)?
                .map_err(|_| ServicesError::Transport)?;
            if message.is_close() {
                return Ok(None);
            } else if message.is_ping() {
                self.socket
                    .send(Message::pong(message.into_payload()))
                    .await
                    .map_err(|_| ServicesError::Transport)?;
            } else if message.is_pong() {
                continue;
            } else if let Some(text) = message.as_text() {
                return serde_json::from_str(text)
                    .map(Some)
                    .map_err(|_| ServicesError::Response);
            } else {
                return Err(ServicesError::Response);
            }
        }
    }

    pub async fn respond(
        &mut self,
        id: &str,
        status: u16,
        headers: &std::collections::BTreeMap<String, String>,
        body: &str,
    ) -> Result<(), ServicesError> {
        if id.is_empty() || !(100..=599).contains(&status) || body.len() > MAX_RESPONSE {
            return Err(ServicesError::Invalid);
        }
        let message = serde_json::json!({"type":"response","id":id,"status":status,"headers":headers,"body":body});
        self.send(message).await
    }

    pub async fn pong(&mut self) -> Result<(), ServicesError> {
        self.send(serde_json::json!({"type":"pong"})).await
    }

    async fn send(&mut self, message: serde_json::Value) -> Result<(), ServicesError> {
        let text = message.to_string();
        if text.len() > MAX_RESPONSE {
            return Err(ServicesError::Invalid);
        }
        self.socket
            .send(Message::text(text))
            .await
            .map_err(|_| ServicesError::Transport)
    }
}

/// A relay token is a credential and intentionally has no Debug implementation.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelaySession {
    pub token: String,
    pub expires_at: String,
    pub grant_revision: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayDecision {
    pub allowed: bool,
    pub grant_revision: u64,
    pub expires_at: String,
}

/// An authenticated client. The account token is never included in Debug output.
pub struct ServicesClient {
    base: Url,
    token: String,
    http: Client,
    timeout: Duration,
}

fn validate_base(base: &str, timeout: Duration) -> Result<Url, ServicesError> {
    let mut base = Url::parse(base).map_err(|_| ServicesError::Invalid)?;
    let loopback = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (base.scheme() != "https" && !(base.scheme() == "http" && loopback))
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
        || timeout.is_zero()
    {
        return Err(ServicesError::Invalid);
    }
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }
    Ok(base)
}

impl ServicesClient {
    /// HTTPS is required except for loopback development servers.
    pub fn new(base: &str, token: String, timeout: Duration) -> Result<Self, ServicesError> {
        let base = validate_base(base, timeout)?;
        if token.trim().is_empty() || token.chars().any(char::is_control) {
            return Err(ServicesError::Invalid);
        }
        let mut headers = reqwest::header::HeaderMap::new();
        let mut authorization = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| ServicesError::Invalid)?;
        authorization.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, authorization);
        let http = Client::builder()
            .default_headers(headers)
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ServicesError::Invalid)?;
        Ok(Self {
            base,
            token,
            http,
            timeout,
        })
    }

    fn url(&self, kind: LibraryKind, operation: Option<&str>) -> Result<Url, ServicesError> {
        let mut url = self.base.clone();
        let mut path = url
            .path_segments_mut()
            .map_err(|_| ServicesError::Invalid)?;
        path.pop_if_empty().push("library").push(kind.path());
        if let Some(operation) = operation {
            path.push(operation);
        }
        drop(path);
        Ok(url)
    }

    async fn get(&self, url: Url) -> Result<Vec<u8>, ServicesError> {
        // Only reads are retried. Mutations may have reached the server even
        // when the response is lost and must be reconciled by the caller.
        let request = async {
            for attempt in 0..=2 {
                let response = self
                    .http
                    .get(url.clone())
                    .header("X-Vectora-Token", &self.token)
                    .send()
                    .await;
                match response {
                    Ok(response) => {
                        let status = response.status();
                        let transient = matches!(status.as_u16(), 502 | 503 | 504 | 429);
                        if transient && attempt < 2 {
                            let delay = match response.headers().get(reqwest::header::RETRY_AFTER) {
                                Some(value) => {
                                    match value.to_str().ok().and_then(|v| v.parse::<u64>().ok()) {
                                        Some(seconds) if seconds <= 2 => {
                                            Duration::from_secs(seconds)
                                        }
                                        _ => return Self::read_response(response).await,
                                    }
                                }
                                None => Duration::from_millis(100 * (1 << attempt)),
                            };
                            drop(response);
                            tokio::time::sleep(delay).await;
                            continue;
                        }
                        return Self::read_response(response).await;
                    }
                    Err(_) if attempt < 2 => {
                        tokio::time::sleep(Duration::from_millis(100 * (1 << attempt))).await;
                    }
                    Err(_) => return Err(ServicesError::Transport),
                }
            }
            Err(ServicesError::Transport)
        };
        tokio::time::timeout(self.timeout, request)
            .await
            .map_err(|_| ServicesError::Transport)?
    }

    async fn read_response(response: reqwest::Response) -> Result<Vec<u8>, ServicesError> {
        match response.status() {
            StatusCode::UNAUTHORIZED => return Err(ServicesError::Unauthorized),
            StatusCode::FORBIDDEN => return Err(ServicesError::Forbidden),
            StatusCode::NOT_FOUND => return Err(ServicesError::NotFound),
            StatusCode::TOO_MANY_REQUESTS => return Err(ServicesError::RateLimited),
            status if !status.is_success() => return Err(ServicesError::Status(status.as_u16())),
            _ => {}
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE as u64)
        {
            return Err(ServicesError::Response);
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ServicesError::Transport)?;
            if chunk.len() > MAX_RESPONSE - bytes.len() {
                return Err(ServicesError::Response);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url, ServicesError> {
        let mut url = self.base.clone();
        let mut path = url
            .path_segments_mut()
            .map_err(|_| ServicesError::Invalid)?;
        path.pop_if_empty();
        for segment in segments {
            path.push(segment);
        }
        drop(path);
        Ok(url)
    }

    async fn post(
        &self,
        segments: &[&str],
        body: serde_json::Value,
    ) -> Result<Vec<u8>, ServicesError> {
        let response = self
            .http
            .post(self.endpoint(segments)?)
            .header("X-Vectora-Token", &self.token)
            .json(&body)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        Self::read_response(response).await
    }

    pub async fn account(&self) -> Result<Account, ServicesError> {
        let bytes = self.get(self.endpoint(&["auth", "me"])?).await?;
        serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)
    }

    pub async fn organizations(&self) -> Result<Vec<Organization>, ServicesError> {
        let bytes = self.get(self.endpoint(&["organizations"])?).await?;
        let result: Organizations =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        Ok(result.organizations)
    }

    pub async fn oauth_providers(&self) -> Result<Vec<String>, ServicesError> {
        let bytes = self
            .get(self.endpoint(&["oauth", "integrations", "providers"])?)
            .await?;
        let result: OAuthProviders =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        Ok(result.providers)
    }

    pub async fn start_oauth(
        &self,
        provider: &str,
        return_to: &str,
    ) -> Result<ServiceOAuthStart, ServicesError> {
        if !matches!(provider, "github" | "gitlab" | "google") {
            return Err(ServicesError::Invalid);
        }
        let target = Url::parse(return_to).map_err(|_| ServicesError::Invalid)?;
        let host = target.host_str().ok_or(ServicesError::Invalid)?;
        if target.scheme() != "https"
            || !(host == "vectora.chat" || host.ends_with(".vectora.chat"))
            || !target.username().is_empty()
            || target.password().is_some()
            || target.fragment().is_some()
        {
            return Err(ServicesError::Invalid);
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| ServicesError::Transport)?;
        let state =
            base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, random);
        let mut url = self.endpoint(&["oauth", "integrations", provider, "start"])?;
        url.query_pairs_mut()
            .append_pair("state", &state)
            .append_pair("return_to", return_to);
        let response = self
            .http
            .get(url)
            .header("X-Vectora-Token", &self.token)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        if response.status() != StatusCode::FOUND {
            Self::read_response(response).await?;
            return Err(ServicesError::Response);
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(ServicesError::Response)?;
        let authorization_url = Url::parse(location).map_err(|_| ServicesError::Response)?;
        if authorization_url.scheme() != "https"
            || !authorization_url.username().is_empty()
            || authorization_url.password().is_some()
            || !authorization_url
                .query_pairs()
                .any(|(key, value)| key == "state" && value == state)
        {
            return Err(ServicesError::Response);
        }
        Ok(ServiceOAuthStart {
            provider: provider.into(),
            state,
            authorization_url,
        })
    }

    /// Call on a client configured with the gateway origin. Registration
    /// rotates the connector secret for this account and fingerprint.
    pub async fn register_gateway(
        &self,
        fingerprint: &str,
    ) -> Result<GatewayRegistration, ServicesError> {
        if fingerprint.trim().is_empty() || fingerprint.len() > 256 {
            return Err(ServicesError::Invalid);
        }
        let bytes = self
            .post(
                &["register"],
                serde_json::json!({
                    "fingerprint": fingerprint, "vectora_token": self.token
                }),
            )
            .await?;
        let registration: GatewayRegistration =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        let ws = Url::parse(&registration.websocket_url).map_err(|_| ServicesError::Response)?;
        if registration.token.is_empty()
            || registration.connector_secret.is_empty()
            || ws.scheme() != "wss"
            || ws.host_str() != self.base.host_str()
            || ws.port() != self.base.port()
            || !ws.username().is_empty()
            || ws.password().is_some()
            || ws.query().is_some()
            || ws.fragment().is_some()
            || ws.path() != format!("/ws/{}", registration.token)
        {
            return Err(ServicesError::Response);
        }
        Ok(registration)
    }

    /// Reauthorize an existing registration without rotating its secret.
    pub async fn authorize_gateway(
        &self,
        fingerprint: &str,
        token: &str,
    ) -> Result<(), ServicesError> {
        if fingerprint.trim().is_empty() || fingerprint.len() > 256 || token.trim().is_empty() {
            return Err(ServicesError::Invalid);
        }
        self.post(
            &["authorize"],
            serde_json::json!({
                "fingerprint": fingerprint, "vectora_token": self.token, "token": token
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn gateway_health(&self, token: &str) -> Result<GatewayHealth, ServicesError> {
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ServicesError::Invalid);
        }
        let bytes = self.get(self.endpoint(&["health", token])?).await?;
        serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)
    }

    /// Connect only to the configured gateway origin. The host decides how to
    /// handle each incoming request and whether any local target is permitted.
    pub async fn connect_gateway(
        &self,
        registration: &GatewayRegistration,
        timeout: Duration,
    ) -> Result<GatewayConnection, ServicesError> {
        let url = Url::parse(&registration.websocket_url).map_err(|_| ServicesError::Invalid)?;
        if timeout.is_zero()
            || url.scheme() != "wss"
            || url.host_str() != self.base.host_str()
            || url.port() != self.base.port()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || registration.token.is_empty()
            || url.path() != format!("/ws/{}", registration.token)
            || registration.connector_secret.is_empty()
            || registration.connector_secret.chars().any(char::is_control)
        {
            return Err(ServicesError::Invalid);
        }
        let builder = ClientBuilder::new()
            .uri(url.as_str())
            .map_err(|_| ServicesError::Invalid)?
            .limits(Limits::default().max_payload_len(Some(MAX_RESPONSE)))
            .add_header(
                reqwest::header::AUTHORIZATION,
                reqwest::header::HeaderValue::from_str(&format!(
                    "Bearer {}",
                    registration.connector_secret
                ))
                .map_err(|_| ServicesError::Invalid)?,
            )
            .map_err(|_| ServicesError::Invalid)?;
        let (socket, _) = tokio::time::timeout(timeout, builder.connect())
            .await
            .map_err(|_| ServicesError::Transport)?
            .map_err(|_| ServicesError::Transport)?;
        Ok(GatewayConnection { socket })
    }

    pub async fn open_relay(
        &self,
        organization: Option<&str>,
    ) -> Result<RelaySession, ServicesError> {
        let bytes = self
            .post(
                &["remote-relay", "sessions"],
                serde_json::json!({"organizationId": organization}),
            )
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)
    }

    pub async fn check_relay(&self, token: &str) -> Result<RelayDecision, ServicesError> {
        if token.trim().is_empty() {
            return Err(ServicesError::Invalid);
        }
        let bytes = self
            .post(
                &["remote-relay", "sessions", "check"],
                serde_json::json!({"token": token}),
            )
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)
    }

    pub async fn list(
        &self,
        kind: LibraryKind,
        search: Option<&str>,
    ) -> Result<Vec<LibraryEntry>, ServicesError> {
        let mut url = self.url(kind, None)?;
        if let Some(q) = search {
            url.query_pairs_mut().append_pair("q", q);
        }
        let data: Listing =
            serde_json::from_slice(&self.get(url).await?).map_err(|_| ServicesError::Response)?;
        if data.entries.iter().any(|entry| entry.kind != kind) {
            return Err(ServicesError::Response);
        }
        Ok(data.entries)
    }

    pub async fn item(&self, kind: LibraryKind, slug: &str) -> Result<LibraryItem, ServicesError> {
        if slug.trim().is_empty() {
            return Err(ServicesError::Invalid);
        }
        let mut url = self.url(kind, Some("item"))?;
        url.query_pairs_mut().append_pair("slug", slug);
        let item: LibraryItem =
            serde_json::from_slice(&self.get(url).await?).map_err(|_| ServicesError::Response)?;
        if item.entry.kind != kind || item.entry.slug != slug {
            return Err(ServicesError::Response);
        }
        Ok(item)
    }

    /// Download bytes only after checking the expected SHA-256. Redirects are rejected.
    pub async fn download(
        &self,
        kind: LibraryKind,
        slug: &str,
        version: &str,
        sha256: &str,
    ) -> Result<Vec<u8>, ServicesError> {
        if slug.trim().is_empty()
            || version.trim().is_empty()
            || sha256.len() != 64
            || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ServicesError::Invalid);
        }
        let mut url = self.url(kind, Some("download"))?;
        url.query_pairs_mut()
            .append_pair("slug", slug)
            .append_pair("version", version);
        let bytes = self.get(url).await?;
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if !digest.eq_ignore_ascii_case(sha256) {
            return Err(ServicesError::Checksum);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_insecure_or_ambiguous_configuration() {
        for url in [
            "http://example.com",
            "https://user:pass@example.com",
            "https://example.com/?token=x",
        ] {
            assert!(ServicesClient::new(url, "token".into(), Duration::from_secs(1)).is_err());
        }
        assert!(
            ServicesClient::new(
                "http://127.0.0.1:1234",
                "token".into(),
                Duration::from_secs(1)
            )
            .is_ok()
        );
    }
    #[tokio::test]
    async fn retries_transient_reads_but_not_authentication_failures() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for status in ["503 Service Unavailable", "200 OK", "401 Unauthorized"] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 4096];
                let size = socket.read(&mut buf).unwrap();
                assert!(buf[..size].starts_with(b"GET /auth/me "));
                write!(socket, "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\nRetry-After: 0\r\n\r\n{{}}").unwrap();
            }
        });
        let client = ServicesClient::new(
            &format!("http://{address}"),
            "token".into(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            client
                .get(client.endpoint(&["auth", "me"]).unwrap())
                .await
                .unwrap(),
            b"{}"
        );
        assert!(matches!(
            client.account().await,
            Err(ServicesError::Unauthorized)
        ));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn library_requests_encode_queries_and_reject_bad_checksums() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for index in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = socket.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                assert!(
                    request
                        .to_lowercase()
                        .contains("x-vectora-token: test-token")
                );
                if index == 0 {
                    assert!(request.contains("/library/skills?q=hello+world"));
                } else {
                    assert!(request.contains("/library/skills/download?slug=test&version=1.0.0"));
                }
                let body = if index == 0 {
                    r#"{"entries":[]}"#
                } else {
                    "untrusted"
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let client = ServicesClient::new(
            &format!("http://{address}"),
            "test-token".into(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(
            client
                .list(LibraryKind::Skills, Some("hello world"))
                .await
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            client
                .download(LibraryKind::Skills, "test", "1.0.0", &"0".repeat(64))
                .await,
            Err(ServicesError::Checksum)
        ));
        server.join().unwrap();
    }
    #[test]
    fn gateway_messages_follow_services_wire_format() {
        let message: GatewayMessage = serde_json::from_value(serde_json::json!({
            "type":"request", "id":"r1", "method":"GET", "path":"/example",
            "headers":{}, "body":""
        }))
        .unwrap();
        assert!(matches!(message, GatewayMessage::Request(request) if request.id == "r1"));
        let queued: GatewayMessage =
            serde_json::from_value(serde_json::json!({"type":"queued","items":[]})).unwrap();
        assert!(matches!(queued, GatewayMessage::Queued { items } if items.is_empty()));
    }

    #[tokio::test]
    async fn rejects_untrusted_oauth_return_targets_before_network() {
        let client = ServicesClient::new(
            "https://example.com",
            "token".into(),
            Duration::from_secs(1),
        )
        .unwrap();
        for target in [
            "http://vectora.chat/callback",
            "https://vectora.chat.evil/callback",
            "https://evil@vectora.chat/callback",
        ] {
            assert!(matches!(
                client.start_oauth("github", target).await,
                Err(ServicesError::Invalid)
            ));
        }
        assert!(matches!(
            client
                .start_oauth("../other", "https://vectora.chat/callback")
                .await,
            Err(ServicesError::Invalid)
        ));
    }
}
