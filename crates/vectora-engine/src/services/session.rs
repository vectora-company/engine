//! Explicit Services account sessions. The server issues opaque 30-day tokens
//! and has no refresh endpoint. Expired sessions require a new login.
use super::{ServicesClient, ServicesError, validate_base};
use reqwest::Client;
use serde::Deserialize;
use std::time::Duration;

/// Contains an opaque credential. Store the token in a host-protected store.
#[derive(Deserialize)]
pub struct ServicesSession {
    pub session_token: String,
    pub expires_at: String,
}

impl ServicesClient {
    /// Authenticate without sending any existing account credentials.
    pub async fn login(
        base: &str,
        email: &str,
        password: &str,
        timeout: Duration,
    ) -> Result<ServicesSession, ServicesError> {
        if email.trim().is_empty()
            || email.len() > 320
            || password.is_empty()
            || password.len() > 4096
        {
            return Err(ServicesError::Invalid);
        }
        let base = validate_base(base, timeout)?;
        let endpoint = base
            .join("auth/login")
            .map_err(|_| ServicesError::Invalid)?;
        let http = Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ServicesError::Invalid)?;
        let response = http
            .post(endpoint)
            .json(&serde_json::json!({ "email": email, "password": password }))
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        let bytes = Self::read_response(response).await?;
        let session: ServicesSession =
            serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
        if session.session_token.len() != 64
            || !session
                .session_token
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || session.expires_at.is_empty()
            || session.expires_at.len() > 64
        {
            return Err(ServicesError::Response);
        }
        Ok(session)
    }

    /// Revoke this session remotely. Local credentials remain host-owned.
    pub async fn logout(&self) -> Result<(), ServicesError> {
        let response = self
            .http
            .post(self.endpoint(&["auth", "logout"])?)
            .send()
            .await
            .map_err(|_| ServicesError::Transport)?;
        Self::read_response(response).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[tokio::test]
    async fn login_and_logout_use_the_real_protocol() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for index in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = vec![0; 8192];
                let size = socket.read(&mut bytes).await.unwrap();
                let request = String::from_utf8_lossy(&bytes[..size]);
                if index == 0 {
                    assert!(request.starts_with("POST /auth/login "));
                    assert!(!request.to_ascii_lowercase().contains("authorization:"));
                } else {
                    assert!(request.starts_with("POST /auth/logout "));
                    assert!(
                        request
                            .to_ascii_lowercase()
                            .contains(&format!("authorization: bearer {}", "a".repeat(64)))
                    );
                }
                let body = if index == 0 {
                    serde_json::json!({"session_token":"a".repeat(64),"expires_at":"2030-01-01T00:00:00Z"}).to_string()
                } else {
                    "{}".into()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let session = ServicesClient::login(
            &base,
            "test@example.test",
            "password",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        ServicesClient::new(&base, session.session_token, Duration::from_secs(5))
            .unwrap()
            .logout()
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_insecure_login_before_network() {
        assert!(matches!(
            ServicesClient::login("http://example.com", "a", "b", Duration::from_secs(1)).await,
            Err(ServicesError::Invalid)
        ));
        assert!(matches!(
            ServicesClient::login("https://example.com", "", "b", Duration::from_secs(1)).await,
            Err(ServicesError::Invalid)
        ));
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an isolated Services test account"]
    async fn login_and_revoke() {
        assert_eq!(
            std::env::var("VECTORA_TEST_SERVICES_ALLOW_WRITE").as_deref(),
            Ok("1")
        );
        let url = std::env::var("VECTORA_TEST_SERVICES_URL").unwrap();
        let password = std::env::var("VECTORA_TEST_SERVICES_PASSWORD").unwrap();
        let account = std::env::var("VECTORA_TEST_SERVICES_ACCOUNT").unwrap();
        let email = std::env::var("VECTORA_TEST_SERVICES_EMAIL").unwrap();
        let timeout = Duration::from_secs(15);
        assert!(matches!(
            ServicesClient::login(&url, &email, "wrong", timeout).await,
            Err(ServicesError::Unauthorized)
        ));
        let session = ServicesClient::login(&url, &email, &password, timeout)
            .await
            .unwrap();
        let client = ServicesClient::new(&url, session.session_token, timeout).unwrap();
        assert_eq!(client.account().await.unwrap().id, account);
        client.logout().await.unwrap();
        assert!(matches!(
            client.account().await,
            Err(ServicesError::Unauthorized)
        ));
    }
}
