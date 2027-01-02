//! OAuth Device Authorization Grant (RFC 8628) for explicitly configured providers.
use super::*;
use futures_util::StreamExt;
use tokio::sync::watch;

const MAX_RESPONSE: usize = 64 * 1024;

/// Display these fields to the user. The device code remains private.
pub struct DeviceAuthorization {
    pub user_code: String,
    pub verification_uri: Url,
    pub verification_uri_complete: Option<Url>,
    pub expires_at_ms: u64,
    device_code: String,
    interval_secs: u64,
    scope: CredentialScope,
    client_id: String,
    token_endpoint: Url,
}

#[derive(Deserialize)]
struct DeviceResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: u64,
    interval: Option<u64>,
}

async fn bounded_json(response: reqwest::Response) -> Result<serde_json::Value, OAuthError> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(OAuthError::Provider);
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| OAuthError::Provider)?;
        if chunk.len() > MAX_RESPONSE.saturating_sub(body.len()) {
            return Err(OAuthError::Provider);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| OAuthError::Provider)
}

impl<S: TokenStore> OAuthManager<S> {
    /// Start only when the host has explicitly configured a device endpoint.
    pub async fn begin_device_authorization(
        &self,
        endpoint: &Url,
        scope: CredentialScope,
    ) -> Result<DeviceAuthorization, OAuthError> {
        if !endpoint_valid(endpoint)
            || scope.user.trim().is_empty()
            || scope.integration.trim().is_empty()
        {
            return Err(OAuthError::Config);
        }
        let response = self
            .http
            .post(endpoint.clone())
            .form(&[
                ("client_id", self.config.client_id.as_str()),
                ("scope", self.config.scopes.join(" ").as_str()),
            ])
            .send()
            .await
            .map_err(|_| OAuthError::Provider)?;
        if !response.status().is_success() {
            return Err(OAuthError::Provider);
        }
        let data: DeviceResponse = serde_json::from_value(bounded_json(response).await?)
            .map_err(|_| OAuthError::Provider)?;
        let verification_uri =
            Url::parse(&data.verification_uri).map_err(|_| OAuthError::Provider)?;
        let verification_uri_complete = data
            .verification_uri_complete
            .as_deref()
            .map(Url::parse)
            .transpose()
            .map_err(|_| OAuthError::Provider)?;
        if data.device_code.is_empty()
            || data.user_code.is_empty()
            || data.expires_in == 0
            || data.expires_in > 86400
            || !endpoint_valid(&verification_uri)
            || verification_uri_complete
                .as_ref()
                .is_some_and(|url| !endpoint_valid(url))
            || data.interval.is_some_and(|n| n == 0 || n > 3600)
        {
            return Err(OAuthError::Provider);
        }
        Ok(DeviceAuthorization {
            user_code: data.user_code,
            verification_uri,
            verification_uri_complete,
            expires_at_ms: now().saturating_add(data.expires_in.saturating_mul(1000)),
            device_code: data.device_code,
            interval_secs: data.interval.unwrap_or(5),
            scope,
            client_id: self.config.client_id.clone(),
            token_endpoint: self.config.token_endpoint.clone(),
        })
    }

    /// Consumes the authorization. Dropping the future or signalling cancellation
    /// stops polling. Tokens are persisted only after successful authorization.
    pub async fn finish_device_authorization(
        &self,
        transaction: DeviceAuthorization,
        mut cancellation: watch::Receiver<bool>,
    ) -> Result<(), OAuthError> {
        if transaction.client_id != self.config.client_id
            || transaction.token_endpoint != self.config.token_endpoint
        {
            return Err(OAuthError::State);
        }
        let mut interval = transaction.interval_secs;
        loop {
            if *cancellation.borrow() {
                return Err(OAuthError::Cancelled);
            }
            let remaining = transaction.expires_at_ms.saturating_sub(now());
            if remaining == 0 {
                return Err(OAuthError::Expired);
            }
            tokio::select! {
                biased;
                _ = cancellation.changed() => return Err(OAuthError::Cancelled),
                _ = tokio::time::sleep(std::time::Duration::from_millis(interval.saturating_mul(1000).min(remaining))) => {}
            }
            if now() >= transaction.expires_at_ms {
                return Err(OAuthError::Expired);
            }
            let mut form = vec![
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", transaction.device_code.as_str()),
                ("client_id", self.config.client_id.as_str()),
            ];
            if let Some(secret) = &self.config.client_secret {
                form.push(("client_secret", secret));
            }
            let response = tokio::select! {
                biased;
                _ = cancellation.changed() => return Err(OAuthError::Cancelled),
                result = self.http.post(self.config.token_endpoint.clone()).form(&form).send() =>
                    result.map_err(|_| OAuthError::Provider)?,
            };
            let success = response.status().is_success();
            let body = bounded_json(response).await?;
            if !success {
                match body.get("error").and_then(|e| e.as_str()) {
                    Some("authorization_pending") => continue,
                    Some("slow_down") => {
                        interval = interval.saturating_add(5);
                        continue;
                    }
                    Some("access_denied") => return Err(OAuthError::Denied),
                    Some("expired_token") => return Err(OAuthError::Expired),
                    _ => return Err(OAuthError::Provider),
                }
            }
            let access = body
                .get("access_token")
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .ok_or(OAuthError::Provider)?;
            let token = OAuthToken {
                refresh_pending: false,
                access_token: access.into(),
                refresh_token: body
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                expires_at_ms: body
                    .get("expires_in")
                    .and_then(|v| v.as_u64())
                    .map(|seconds| now().saturating_add(seconds.saturating_mul(1000))),
            };
            let _lease = self.store.acquire(&transaction.scope).await?;
            return super::persist_credential(self.store.as_ref(), &transaction.scope, &token)
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Default)]
    struct Store(Mutex<Option<OAuthToken>>);
    struct Lease;
    impl TokenLease for Lease {}
    #[async_trait]
    impl TokenStore for Store {
        async fn acquire(&self, _: &CredentialScope) -> Result<Box<dyn TokenLease>, OAuthError> {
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
    async fn device_flow_polls_and_persists_without_exposing_device_code() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for (status, body) in [
                (
                    "200 OK",
                    r#"{"device_code":"private","user_code":"ABCD","verification_uri":"https://example.org/verify","expires_in":30,"interval":1}"#,
                ),
                ("400 Bad Request", r#"{"error":"authorization_pending"}"#),
                (
                    "200 OK",
                    r#"{"access_token":"token","refresh_token":"refresh","expires_in":3600}"#,
                ),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 8192];
                let _ = socket.read(&mut request).await.unwrap();
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let store = Arc::new(Store::default());
        let manager = OAuthManager::new(
            OAuthConfig {
                authorization_endpoint: format!("{base}/authorize").parse().unwrap(),
                token_endpoint: format!("{base}/token").parse().unwrap(),
                revocation_endpoint: None,
                client_id: "client".into(),
                client_secret: None,
                redirect_uri: format!("{base}/callback").parse().unwrap(),
                scopes: vec!["read".into()],
            },
            store.clone(),
        )
        .unwrap();
        let scope = CredentialScope {
            user: "user".into(),
            integration: "provider".into(),
        };
        let transaction = manager
            .begin_device_authorization(&format!("{base}/device").parse().unwrap(), scope.clone())
            .await
            .unwrap();
        assert_eq!(transaction.user_code, "ABCD");
        let (_sender, receiver) = watch::channel(false);
        manager
            .finish_device_authorization(transaction, receiver)
            .await
            .unwrap();
        assert_eq!(
            store.load(&scope).await.unwrap().unwrap().access_token,
            "token"
        );
        server.await.unwrap();
    }
}
