//! Agent Client Protocol message mapping for a host backed by engine runs.
//! The transport owns JSON-RPC request correlation and authenticated permissions.
use crate::harness::{ConversationEvent, ConversationEventKind, ConversationTerminalStatus};
use engine_core::{Capability, ModuleDescriptor};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

pub const ACP_PROTOCOL_VERSION: u64 = 1;

/// Descritor do módulo `acp` no registro da Engine.
///
/// `crate_name` é `None` enquanto o módulo vive na fachada
/// `vectora-engine`; muda quando o módulo mudar de crate.
/// Capacidade, operação concreta e teste de contrato:
/// - `acp.message-mapping`: `initialize, session_update, AcpPrompt::text`; teste `contract_acp_message_mapping_text_only_portion`.
/// - `acp.permission-decision`: `permission_request, permission_decision`; teste `negotiation_and_permissions_fail_closed`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "acp",
    crate_name: None,
    capabilities: &[
        Capability::partial(
            "acp.message-mapping",
            1,
            "Só conteúdo de texto: sem imagem, áudio, contexto embutido nem MCP HTTP/SSE; o transporte JSON-RPC e a permissão autenticada são do host",
        ),
        Capability::implemented("acp.permission-decision", 1),
    ],
};

#[derive(Debug, Error, PartialEq)]
pub enum AcpError {
    #[error("unsupported protocol version")]
    Version,
    #[error("invalid parameters")]
    Params,
    #[error("unsupported method")]
    Method,
    #[error("unsupported content")]
    Content,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPrompt {
    pub session_id: String,
    pub prompt: Vec<AcpContent>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpContent {
    Text { text: String },
}

impl AcpPrompt {
    pub fn text(&self) -> Result<String, AcpError> {
        if self.session_id.is_empty() || self.prompt.is_empty() || self.prompt.len() > 256 {
            return Err(AcpError::Params);
        }
        let text = self
            .prompt
            .iter()
            .map(|p| match p {
                AcpContent::Text { text } => text.as_str(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        if text.trim().is_empty() || text.len() > 1024 * 1024 {
            return Err(AcpError::Params);
        }
        Ok(text)
    }
}

pub fn initialize(params: &Value) -> Result<Value, AcpError> {
    if params["protocolVersion"].as_u64() != Some(ACP_PROTOCOL_VERSION) {
        return Err(AcpError::Version);
    }
    Ok(json!({"protocolVersion":ACP_PROTOCOL_VERSION,
        "agentInfo":{"name":"vectora-engine","version":crate::VERSION},
        "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":false,"audio":false,"embeddedContext":false},
        "mcpCapabilities":{"http":false,"sse":false}}}))
}

/// Map persisted engine events to ACP session/update notifications.
/// Approval requests require a separate client request_permission round trip.
pub fn session_update(session: &str, event: &ConversationEvent) -> Option<Value> {
    let update = match &event.kind {
        ConversationEventKind::MessageDelta { text } => {
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
        }
        ConversationEventKind::ToolCallRequested {
            tool_call_id,
            tool_name,
            arguments,
            ..
        } => json!({"sessionUpdate":"tool_call","toolCallId":tool_call_id,"title":tool_name,
                "status":"pending","rawInput":arguments}),
        ConversationEventKind::ToolCallFinished {
            tool_call_id,
            succeeded,
            ..
        } => json!({"sessionUpdate":"tool_call_update","toolCallId":tool_call_id,
                "status":if *succeeded {"completed"} else {"failed"}}),
        ConversationEventKind::UsageUpdated { .. } => return None,
        _ => return None,
    };
    Some(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}),
    )
}

pub fn stop_reason(status: &ConversationTerminalStatus) -> Option<&'static str> {
    match status {
        ConversationTerminalStatus::Completed | ConversationTerminalStatus::Degraded => {
            Some("end_turn")
        }
        ConversationTerminalStatus::Cancelled => Some("cancelled"),
        ConversationTerminalStatus::Failed => None,
        ConversationTerminalStatus::RecoveryRequired => None,
    }
}

pub fn permission_request(session: &str, approval_id: &str, tool_name: &str) -> Value {
    json!({"sessionId":session,"toolCall":{"toolCallId":approval_id,"title":tool_name,"status":"pending"},
        "options":[{"optionId":"allow_once","name":"Allow once","kind":"allow_once"},
        {"optionId":"reject_once","name":"Reject","kind":"reject_once"}]})
}

pub fn permission_decision(result: &Value) -> Result<bool, AcpError> {
    match result["outcome"]["outcome"].as_str() {
        Some("cancelled") => Ok(false),
        Some("selected") => match result["outcome"]["optionId"].as_str() {
            Some("allow_once") => Ok(true),
            Some("reject_once") => Ok(false),
            _ => Err(AcpError::Params),
        },
        _ => Err(AcpError::Params),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiation_and_permissions_fail_closed() {
        assert!(initialize(&json!({"protocolVersion":2})).is_err());
        assert!(initialize(&json!({"protocolVersion":1})).is_ok());
        assert_eq!(
            permission_decision(&json!({"outcome":{"outcome":"selected","optionId":"allow_once"}})),
            Ok(true)
        );
        assert!(
            permission_decision(
                &json!({"outcome":{"outcome":"selected","optionId":"allow_always"}})
            )
            .is_err()
        );
    }

    #[test]
    fn contract_acp_message_mapping_text_only_portion() {
        let capability = DESCRIPTOR.capability("acp.message-mapping").unwrap();
        assert_eq!(capability.state, engine_core::CapabilityState::Partial);
        assert!(capability.limitation.unwrap().contains("texto"));
        let initialized = initialize(&json!({"protocolVersion": 1})).unwrap();
        let prompt = &initialized["agentCapabilities"]["promptCapabilities"];
        assert_eq!(prompt["image"], false);
        assert_eq!(prompt["audio"], false);
        assert_eq!(prompt["embeddedContext"], false);
        let prompt = AcpPrompt {
            session_id: "s1".into(),
            prompt: vec![AcpContent::Text {
                text: "olá".into()
            }],
        };
        assert_eq!(prompt.text().unwrap(), "olá");
    }
}
