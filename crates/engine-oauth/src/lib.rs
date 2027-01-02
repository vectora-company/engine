//! OAuth da Engine: authorization code, device flow e secret service.
//!
//! O descritor do módulo mora nesta crate, dona da operação; a
//! fachada `vectora-engine` reexporta esta crate como `oauth`,
//! preservando os caminhos `vectora_engine::oauth::*`.

#![forbid(unsafe_code)]

pub mod oauth;

#[cfg(target_os = "linux")]
pub use oauth::SecretServiceTokenStore;
pub use oauth::{
    CredentialIdentity, CredentialScope, DESCRIPTOR, DeviceAuthorization, OAuthConfig, OAuthError,
    OAuthManager, OAuthStates, OAuthToken, OAuthTransaction, RemoteRevocation, RevocationPolicy,
    TokenLease, TokenStore, UnpersistedCredential, file_token_lease,
    import_vectora_oauth_variables,
};

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
