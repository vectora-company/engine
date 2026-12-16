//! Optional client for the Vectora Services Library. Local resources remain usable offline.
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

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
}

impl ServicesClient {
    /// HTTPS is required except for loopback development servers.
    pub fn new(base: &str, token: String, timeout: Duration) -> Result<Self, ServicesError> {
        let mut base = Url::parse(base).map_err(|_| ServicesError::Invalid)?;
        let loopback = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if (base.scheme() != "https" && !(base.scheme() == "http" && loopback))
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || token.trim().is_empty()
            || token.chars().any(char::is_control)
            || timeout.is_zero()
        {
            return Err(ServicesError::Invalid);
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let http = Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ServicesError::Invalid)?;
        Ok(Self { base, token, http })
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
        let response = self
            .http
            .get(url)
            .header("X-Vectora-Token", &self.token)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        Self::read_response(response).await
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
}
