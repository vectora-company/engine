//! Cliente MCP da Engine: transporte stdio/HTTP e adaptação de
//! ferramentas para registros confiáveis do host.
//!
//! O descritor do módulo mora nesta crate, dona da operação; a
//! fachada `vectora-engine` reexporta esta crate como `mcp`,
//! preservando os caminhos `vectora_engine::mcp::*`. Os tipos de
//! chat vêm de `engine-chat`, os contratos de ferramenta de
//! `engine-harness` e as credenciais OAuth de `engine-oauth`.

#![forbid(unsafe_code)]

pub mod mcp;

pub use mcp::{
    DESCRIPTOR, HttpCredential, HttpTransport, McpClient, McpError, McpTransport, OAuthCredential,
    ReconnectingMcpClient, RemotePrompt, RemotePromptArgument, RemoteResource, RemoteTool,
    ServerIdentity, StdioTransport,
};

/// Versão deste pacote.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
