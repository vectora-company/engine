//! Versioned resource transport. Payload encryption and key custody belong to the caller.
use super::{CredentialConsent, ServicesClient, ServicesError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

const MAX_RESOURCE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum ResourceKind {
    Skills,
    Mcp,
    MemoryBuckets,
    Credentials,
}

impl ResourceKind {
    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Mcp => "mcp",
            Self::MemoryBuckets => "memory-buckets",
            Self::Credentials => "credentials",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ResourceRevision {
    pub kind: String,
    pub resource_id: String,
    pub revision: u64,
    pub digest: Option<String>,
    pub size_bytes: u64,
    pub deleted: u8,
    pub created_ms: u64,
}

#[derive(Deserialize)]
struct Listing {
    resources: Vec<ResourceRevision>,
}

#[derive(Deserialize)]
struct WriteResult {
    revision: u64,
    digest: Option<String>,
    deleted: bool,
}

pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl ServicesClient {
    fn resource_url(
        &self,
        scope: &str,
        kind: ResourceKind,
        id: &str,
    ) -> Result<url::Url, ServicesError> {
        if !valid_id(scope) || !valid_id(id) {
            return Err(ServicesError::Invalid);
        }
        self.endpoint(&["engine-resources", scope, kind.path(), id])
    }

    pub async fn resource_revisions(
        &self,
        scope: &str,
    ) -> Result<Vec<ResourceRevision>, ServicesError> {
        if !valid_id(scope) {
            return Err(ServicesError::Invalid);
        }
        let bytes = self
            .get(self.endpoint(&["engine-resources", scope])?)
            .await?;
        let listing: Listing =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        Ok(listing.resources)
    }

    /// Fetch a revision and verify the response digest before returning its bytes.
    pub async fn fetch_resource(
        &self,
        scope: &str,
        kind: ResourceKind,
        id: &str,
        revision: Option<u64>,
        consent: CredentialConsent,
    ) -> Result<Vec<u8>, ServicesError> {
        if kind == ResourceKind::Credentials && consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        let mut url = self.resource_url(scope, kind, id)?;
        if let Some(revision) = revision {
            if revision == 0 {
                return Err(ServicesError::Invalid);
            }
            url.query_pairs_mut()
                .append_pair("revision", &revision.to_string());
        }
        let response = self
            .http
            .get(url)
            .header("X-Vectora-Token", &self.token)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        let expected = response
            .headers()
            .get("x-content-sha256")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = Self::read_response(response).await?;
        if bytes.len() > MAX_RESOURCE || expected.as_deref() != Some(&sha256(&bytes)) {
            return Err(ServicesError::Checksum);
        }
        Ok(bytes)
    }

    /// Upload already-encrypted credentials only with explicit consent.
    pub async fn put_resource(
        &self,
        scope: &str,
        kind: ResourceKind,
        id: &str,
        expected: u64,
        bytes: Vec<u8>,
        consent: CredentialConsent,
    ) -> Result<u64, ServicesError> {
        if bytes.is_empty() || bytes.len() > MAX_RESOURCE || expected >= 100_000_000_000_000 {
            return Err(ServicesError::Invalid);
        }
        if kind == ResourceKind::Credentials && consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        let digest = sha256(&bytes);
        let mut request = self
            .http
            .put(self.resource_url(scope, kind, id)?)
            .header("X-Vectora-Token", &self.token)
            .header("x-expected-revision", expected)
            .header("x-content-sha256", &digest);
        if kind == ResourceKind::Credentials {
            request = request.header("x-credential-consent", "true");
        }
        let response = request
            .body(bytes)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        let body = Self::read_response(response).await?;
        let result: WriteResult =
            serde_json::from_slice(&body).map_err(|_| ServicesError::Response)?;
        if result.revision != expected + 1
            || result.deleted
            || result.digest.as_deref() != Some(&digest)
        {
            return Err(ServicesError::Response);
        }
        Ok(result.revision)
    }

    pub async fn delete_resource(
        &self,
        scope: &str,
        kind: ResourceKind,
        id: &str,
        expected: u64,
        consent: CredentialConsent,
    ) -> Result<u64, ServicesError> {
        if expected == 0 || expected >= 100_000_000_000_000 {
            return Err(ServicesError::Invalid);
        }
        if kind == ResourceKind::Credentials && consent != CredentialConsent::Include {
            return Err(ServicesError::Forbidden);
        }
        let mut request = self
            .http
            .delete(self.resource_url(scope, kind, id)?)
            .header("X-Vectora-Token", &self.token)
            .header("x-expected-revision", expected);
        if kind == ResourceKind::Credentials {
            request = request.header("x-credential-consent", "true");
        }
        let response = request.send().await.map_err(|_| ServicesError::Transport)?;
        let body = Self::read_response(response).await?;
        let result: WriteResult =
            serde_json::from_slice(&body).map_err(|_| ServicesError::Response)?;
        if result.revision != expected + 1 || !result.deleted || result.digest.is_some() {
            return Err(ServicesError::Response);
        }
        Ok(result.revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an explicitly authorized Services test account"]
    async fn live_services_resource_roundtrip() {
        assert_eq!(
            std::env::var("VECTORA_TEST_SERVICES_ALLOW_WRITE").as_deref(),
            Ok("1")
        );
        let url = std::env::var("VECTORA_TEST_SERVICES_URL").unwrap();
        let token = std::env::var("VECTORA_TEST_SERVICES_TOKEN").unwrap();
        let account = std::env::var("VECTORA_TEST_SERVICES_ACCOUNT").unwrap();
        let client = ServicesClient::new(&url, token, std::time::Duration::from_secs(15)).unwrap();
        assert_eq!(client.account().await.unwrap().id, account);
        let id = format!(
            "integration-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let data = b"{\"integration\":true}".to_vec();
        let kind = ResourceKind::Skills;
        let consent = CredentialConsent::Exclude;
        let revision = client
            .put_resource("account", kind, &id, 0, data.clone(), consent)
            .await
            .unwrap();
        assert_eq!(revision, 1);
        assert_eq!(
            client
                .fetch_resource("account", kind, &id, Some(revision), consent)
                .await
                .unwrap(),
            data
        );
        assert!(
            client
                .put_resource("account", kind, &id, 0, data.clone(), consent)
                .await
                .is_err()
        );
        assert_eq!(
            client
                .delete_resource("account", kind, &id, revision, consent)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            client
                .fetch_resource("account", kind, &id, Some(revision), consent)
                .await
                .unwrap(),
            data
        );
    }
    use std::time::Duration;

    #[tokio::test]
    async fn rejects_untrusted_paths_and_credentials_before_network() {
        let client = ServicesClient::new(
            "https://example.com",
            "token".into(),
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(matches!(
            client
                .fetch_resource(
                    "../other",
                    ResourceKind::Skills,
                    "id",
                    None,
                    CredentialConsent::Exclude
                )
                .await,
            Err(ServicesError::Invalid)
        ));
        assert!(matches!(
            client
                .fetch_resource(
                    "account",
                    ResourceKind::Credentials,
                    "id",
                    None,
                    CredentialConsent::Exclude
                )
                .await,
            Err(ServicesError::Forbidden)
        ));
        assert!(matches!(
            client
                .put_resource(
                    "account",
                    ResourceKind::Credentials,
                    "id",
                    0,
                    vec![1],
                    CredentialConsent::Exclude
                )
                .await,
            Err(ServicesError::Forbidden)
        ));
        assert!(matches!(
            client
                .delete_resource(
                    "account",
                    ResourceKind::Skills,
                    "id",
                    0,
                    CredentialConsent::Exclude
                )
                .await,
            Err(ServicesError::Invalid)
        ));
    }

    #[tokio::test]
    async fn checks_digest_on_download() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0; 4096];
            let n = socket.read(&mut buf).unwrap();
            let request = String::from_utf8_lossy(&buf[..n]);
            assert!(request.contains("/engine-resources/account/skills/id?revision=2"));
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nX-Content-SHA256: {}\r\nConnection: close\r\n\r\ntest", "0".repeat(64)).unwrap();
        });
        let client = ServicesClient::new(
            &format!("http://{address}"),
            "token".into(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(matches!(
            client
                .fetch_resource(
                    "account",
                    ResourceKind::Skills,
                    "id",
                    Some(2),
                    CredentialConsent::Exclude
                )
                .await,
            Err(ServicesError::Checksum)
        ));
        server.join().unwrap();
    }
}
