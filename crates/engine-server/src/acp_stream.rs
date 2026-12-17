//! Bounded SSE decoding and correlation for the Engine event stream.
use vectora_engine::harness::ConversationEvent;

const MAX_FRAME: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ConversationEvent>, ()> {
        if self.buffer.len().saturating_add(chunk.len()) > MAX_FRAME {
            return Err(());
        }
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(end) = self.buffer.windows(2).position(|w| w == b"\n\n") {
            let frame: Vec<_> = self.buffer.drain(..end + 2).collect();
            let frame = std::str::from_utf8(&frame).map_err(|_| ())?;
            let mut data = Vec::new();
            let mut id = None;
            for line in frame.lines() {
                if let Some(value) = line.strip_prefix("data:") {
                    data.push(value.strip_prefix(' ').unwrap_or(value));
                } else if let Some(value) = line.strip_prefix("id:") {
                    id = Some(value.trim_start());
                } else if matches!(line, "event: gap" | "event: error") {
                    return Err(());
                }
            }
            if data.is_empty() {
                continue;
            }
            let event: ConversationEvent =
                serde_json::from_str(&data.join("\n")).map_err(|_| ())?;
            event.validate().map_err(|_| ())?;
            if id.is_some_and(|id| id != event.event_id) {
                return Err(());
            }
            events.push(event);
        }
        Ok(events)
    }
}

pub(crate) fn correlated(
    event: &ConversationEvent,
    run: &str,
    conversation: &str,
    last_sequence: Option<u64>,
) -> bool {
    event.run_id.as_deref() == Some(run)
        && event.conversation_id == conversation
        && last_sequence.is_none_or(|last| event.sequence > last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event() -> serde_json::Value {
        json!({"contract_version":1,"event_id":"e1","conversation_id":"session",
            "run_id":"run","sequence":2,"timestamp_ms":1,"source":"test",
            "kind":{"type":"message_delta","data":{"text":"hello"}}})
    }

    #[test]
    fn accepts_fragmented_frames_and_rejects_cross_run_or_replay() {
        let frame = format!("id: e1\nevent: message_delta\ndata: {}\n\n", event());
        let mut decoder = Decoder::default();
        let split = frame.len() / 2;
        assert!(decoder.push(&frame.as_bytes()[..split]).unwrap().is_empty());
        let events = decoder.push(&frame.as_bytes()[split..]).unwrap();
        assert!(correlated(&events[0], "run", "session", Some(1)));
        assert!(!correlated(&events[0], "other", "session", None));
        assert!(!correlated(&events[0], "run", "session", Some(2)));
    }

    #[test]
    fn rejects_gaps_bad_payloads_and_mismatched_ids() {
        for frame in [
            "event: gap\ndata: {}\n\n".to_owned(),
            "data: {broken}\n\n".to_owned(),
            format!("id: other\ndata: {}\n\n", event()),
        ] {
            assert!(Decoder::default().push(frame.as_bytes()).is_err());
        }
        assert!(Decoder::default().push(&vec![b'x'; MAX_FRAME + 1]).is_err());
    }
}
