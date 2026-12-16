//! Deterministic, loss-aware projection of a chat history into a model window.
use crate::chat::{Message, MessageRole};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;

pub const PROJECTION_VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextBudget {
    pub window_tokens: usize,
    pub reserved_output_tokens: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ContextProjection {
    pub version: u16,
    pub source_digest: String,
    pub retained_indices: Vec<usize>,
    pub omitted_indices: Vec<usize>,
    pub input_tokens: usize,
    pub budget: ContextBudget,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ContextWindowError {
    #[error("invalid context budget")]
    Budget,
    #[error("tool calls and results are incomplete or inconsistent")]
    ToolSequence,
    #[error("required instructions and latest turn exceed the input budget")]
    RequiredTooLarge,
    #[error("projection does not match the original history")]
    SourceMismatch,
    #[error("byte-bounded estimation does not support media")]
    Media,
}

/// Conservative estimate for explicitly configured byte-tokenized models.
/// Hosts using other tokenizers should call `project_context` with their tokenizer.
/// Media requires a provider-specific counter.
pub fn project_byte_bounded_request(
    request: &mut crate::chat::ChatRequest,
    budget: ContextBudget,
) -> Result<ContextProjection, ContextWindowError> {
    use crate::chat::{ContentPart, MessageContent};
    if request.messages.iter().any(|m| match &m.content {
        MessageContent::Text(_) => false,
        MessageContent::Parts(parts) => {
            parts.iter().any(|p| !matches!(p, ContentPart::Text { .. }))
        }
    }) {
        return Err(ContextWindowError::Media);
    }
    let overhead = serde_json::to_vec(&(&request.tools, &request.extensions))
        .expect("JSON values serialize")
        .len()
        .saturating_add(32);
    let adjusted = ContextBudget {
        window_tokens: budget
            .window_tokens
            .checked_sub(overhead)
            .ok_or(ContextWindowError::Budget)?,
        reserved_output_tokens: budget.reserved_output_tokens,
    };
    let mut projection = project_context(&request.messages, adjusted, |m| {
        serde_json::to_vec(m)
            .expect("chat message serializes")
            .len()
            .saturating_add(16)
    })?;
    projection.input_tokens = projection.input_tokens.saturating_add(overhead);
    projection.budget = budget;
    request.messages = projection.replay(&request.messages)?;
    let output =
        u32::try_from(budget.reserved_output_tokens).map_err(|_| ContextWindowError::Budget)?;
    if output == 0 {
        return Err(ContextWindowError::Budget);
    }
    request.options.max_tokens = Some(request.options.max_tokens.map_or(output, |n| n.min(output)));
    Ok(projection)
}

fn digest(messages: &[Message]) -> String {
    let bytes = serde_json::to_vec(messages).expect("chat messages serialize to JSON");
    blake3::hash(&bytes).to_hex().to_string()
}

/// The host supplies a model-specific token counter including message framing
/// and media costs. System messages and the latest user turn are mandatory.
/// Whole turns are retained, so tool calls never become detached from results.
pub fn project_context(
    messages: &[Message],
    budget: ContextBudget,
    count: impl Fn(&Message) -> usize,
) -> Result<ContextProjection, ContextWindowError> {
    let available = budget
        .window_tokens
        .checked_sub(budget.reserved_output_tokens)
        .filter(|n| *n > 0)
        .ok_or(ContextWindowError::Budget)?;
    let mut pending = HashSet::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut pinned = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        if message.role == MessageRole::Tool {
            let id = message
                .tool_call_id
                .as_deref()
                .ok_or(ContextWindowError::ToolSequence)?;
            if !pending.remove(id) || !message.tool_calls.is_empty() {
                return Err(ContextWindowError::ToolSequence);
            }
        } else {
            if !pending.is_empty() || message.tool_call_id.is_some() {
                return Err(ContextWindowError::ToolSequence);
            }
            if !message.tool_calls.is_empty() {
                if message.role != MessageRole::Assistant {
                    return Err(ContextWindowError::ToolSequence);
                }
                for call in &message.tool_calls {
                    if call.id.is_empty() || !pending.insert(call.id.as_str()) {
                        return Err(ContextWindowError::ToolSequence);
                    }
                }
            }
        }
        if message.role == MessageRole::System {
            pinned.push(index);
        } else {
            if groups.is_empty() || message.role == MessageRole::User {
                groups.push(Vec::new());
            }
            groups.last_mut().unwrap().push(index);
        }
    }
    if !pending.is_empty() {
        return Err(ContextWindowError::ToolSequence);
    }
    let mut total = pinned
        .iter()
        .fold(0usize, |n, &i| n.saturating_add(count(&messages[i])));
    let mut retained = pinned;
    for (offset, group) in groups.iter().rev().enumerate() {
        let cost = group
            .iter()
            .fold(0usize, |n, &i| n.saturating_add(count(&messages[i])));
        if total.saturating_add(cost) > available {
            if offset == 0 {
                return Err(ContextWindowError::RequiredTooLarge);
            }
            break;
        }
        total = total.saturating_add(cost);
        retained.extend(group);
    }
    if total > available {
        return Err(ContextWindowError::RequiredTooLarge);
    }
    retained.sort_unstable();
    let omitted = (0..messages.len())
        .filter(|i| retained.binary_search(i).is_err())
        .collect();
    Ok(ContextProjection {
        version: PROJECTION_VERSION,
        source_digest: digest(messages),
        retained_indices: retained,
        omitted_indices: omitted,
        input_tokens: total,
        budget,
    })
}

impl ContextProjection {
    /// Replays a stored projection only against the exact original history.
    pub fn replay(&self, messages: &[Message]) -> Result<Vec<Message>, ContextWindowError> {
        if self.version != PROJECTION_VERSION
            || self.source_digest != digest(messages)
            || self.retained_indices.iter().any(|&i| i >= messages.len())
            || self.retained_indices.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(ContextWindowError::SourceMismatch);
        }
        Ok(self
            .retained_indices
            .iter()
            .map(|&i| messages[i].clone())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ToolArguments, ToolCall};
    #[test]
    fn retains_system_and_complete_latest_turn() {
        let mut messages = vec![
            Message::text(MessageRole::System, "policy"),
            Message::text(MessageRole::User, "old"),
            Message::text(MessageRole::Assistant, "answer"),
            Message::text(MessageRole::User, "new"),
            Message::text(MessageRole::Assistant, ""),
            Message::text(MessageRole::Tool, "result"),
        ];
        messages[4].tool_calls.push(ToolCall {
            id: "call".into(),
            name: "read".into(),
            arguments: ToolArguments::from_json("{}"),
        });
        messages[5].tool_call_id = Some("call".into());
        let budget = ContextBudget {
            window_tokens: 5,
            reserved_output_tokens: 1,
        };
        let projection = project_context(&messages, budget, |_| 1).unwrap();
        assert_eq!(projection.retained_indices, vec![0, 3, 4, 5]);
        assert_eq!(projection.omitted_indices, vec![1, 2]);
        assert_eq!(projection.replay(&messages).unwrap().len(), 4);
        messages[3] = Message::text(MessageRole::User, "changed");
        assert_eq!(
            projection.replay(&messages),
            Err(ContextWindowError::SourceMismatch)
        );
        messages.pop();
        assert_eq!(
            project_context(&messages, budget, |_| 1),
            Err(ContextWindowError::ToolSequence)
        );
    }
    #[test]
    fn never_drops_required_content_to_fit() {
        let messages = vec![
            Message::text(MessageRole::System, "policy"),
            Message::text(MessageRole::User, "input"),
        ];
        assert_eq!(
            project_context(
                &messages,
                ContextBudget {
                    window_tokens: 1,
                    reserved_output_tokens: 0
                },
                |_| 1
            ),
            Err(ContextWindowError::RequiredTooLarge)
        );
    }
}
