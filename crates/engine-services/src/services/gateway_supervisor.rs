//! Opt-in gateway connection supervision. The host owns routing and effect deduplication.
use super::{
    GatewayMessage, GatewayRegistration, GatewayRequest, MAX_RESPONSE, RelaySession,
    ServicesClient, ServicesError,
};
use async_trait::async_trait;
use std::{collections::BTreeMap, time::Duration};
use tokio::sync::watch;

pub struct GatewayReply {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// The host must authenticate the requested destination, apply current policy,
/// and durably deduplicate effects by request ID before executing them.
#[async_trait]
pub trait GatewayHandler: Send + Sync {
    async fn authorize(&self, request: &GatewayRequest) -> bool;
    async fn handle(&self, request: GatewayRequest) -> GatewayReply;
}

#[derive(Clone, Copy)]
pub struct GatewayRunPolicy {
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub max_connections: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
}

fn valid_request(request: &GatewayRequest) -> bool {
    let path = request.path.split('?').next().unwrap_or_default();
    !request.id.is_empty()
        && request.id.len() <= 256
        && !request.id.chars().any(char::is_control)
        && matches!(
            request.method.as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
        )
        && path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('%')
        && !path.contains('\\')
        && !path.split('/').any(|part| part == "." || part == "..")
        && !request.path.chars().any(char::is_control)
        && request.path.len() <= 4096
        && request.body.len() <= MAX_RESPONSE
        && request.headers.len() <= 128
}

fn empty_reply(status: u16) -> GatewayReply {
    GatewayReply {
        status,
        headers: BTreeMap::new(),
        body: String::new(),
    }
}

impl ServicesClient {
    /// Connect and serve explicitly authorized requests. On transport failure,
    /// reconnect with bounded backoff. Cancellation drops any in-flight host
    /// future, so hosts must reconcile uncertain effects before retrying.
    pub async fn serve_gateway<H: GatewayHandler>(
        &self,
        registration: &GatewayRegistration,
        relay: Option<(&ServicesClient, &RelaySession)>,
        policy: GatewayRunPolicy,
        handler: &H,
        mut cancelled: watch::Receiver<bool>,
    ) -> Result<(), ServicesError> {
        if policy.connect_timeout.is_zero()
            || policy.request_timeout.is_zero()
            || !(1..=100).contains(&policy.max_connections)
            || policy.initial_backoff.is_zero()
            || policy.initial_backoff > policy.max_backoff
        {
            return Err(ServicesError::Invalid);
        }
        if *cancelled.borrow() {
            return Ok(());
        }
        let worker = async {
            let mut delay = policy.initial_backoff;
            for attempt in 0..policy.max_connections {
                let connection = self
                    .connect_gateway(registration, policy.connect_timeout)
                    .await;
                match connection {
                    Ok(mut socket) => loop {
                        let message = match socket.receive().await {
                            Ok(Some(message)) => message,
                            Ok(None) | Err(ServicesError::Transport) => break,
                            Err(error) => return Err(error),
                        };
                        let requests = match message {
                            GatewayMessage::Ping => {
                                if socket.pong().await.is_err() {
                                    break;
                                }
                                continue;
                            }
                            GatewayMessage::Health { .. } => continue,
                            GatewayMessage::Request(request) => vec![request],
                            GatewayMessage::Queued { items } if items.len() <= 1000 => items,
                            GatewayMessage::Queued { .. } => return Err(ServicesError::Response),
                        };
                        let mut disconnected = false;
                        for request in requests {
                            if !valid_request(&request) {
                                return Err(ServicesError::Response);
                            }
                            let id = request.id.clone();
                            let allowed = if let Some((client, session)) = relay {
                                let decision = client.check_relay(&session.token).await?;
                                decision.allowed
                                    && decision.grant_revision == session.grant_revision
                            } else {
                                true
                            };
                            let reply = if !allowed {
                                empty_reply(403)
                            } else {
                                tokio::time::timeout(policy.request_timeout, async {
                                    if handler.authorize(&request).await {
                                        handler.handle(request).await
                                    } else {
                                        empty_reply(403)
                                    }
                                })
                                .await
                                .unwrap_or_else(|_| empty_reply(504))
                            };
                            if !(100..=599).contains(&reply.status)
                                || reply.body.len() > MAX_RESPONSE
                                || reply.headers.len() > 128
                            {
                                return Err(ServicesError::Response);
                            }
                            if socket
                                .respond(&id, reply.status, &reply.headers, &reply.body)
                                .await
                                .is_err()
                            {
                                disconnected = true;
                                break;
                            }
                        }
                        if disconnected {
                            break;
                        }
                    },
                    Err(ServicesError::Transport) => {}
                    Err(error) => return Err(error),
                }
                if attempt + 1 < policy.max_connections {
                    tokio::time::sleep(delay).await;
                    delay = delay.saturating_mul(2).min(policy.max_backoff);
                }
            }
            Err(ServicesError::Transport)
        };
        tokio::select! {
            result = worker => result,
            _ = async {
                while cancelled.changed().await.is_ok() {
                    if *cancelled.borrow() { break; }
                }
            } => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_gateway_destinations() {
        let mut request = GatewayRequest {
            id: "request-1".into(),
            method: "GET".into(),
            path: "/v1/status?q=ok".into(),
            headers: BTreeMap::new(),
            body: String::new(),
            enqueued_at: None,
        };
        assert!(valid_request(&request));
        for path in [
            "//example.org",
            "/v1/../secret",
            "/v1/%2e%2e/secret",
            "/v1/\\secret",
        ] {
            request.path = path.into();
            assert!(!valid_request(&request));
        }
        request.path = "/v1/status".into();
        request.method = "CONNECT".into();
        assert!(!valid_request(&request));
    }
}
