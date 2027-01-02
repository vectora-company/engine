//! Fixture de consumidor externo dos contratos de chat e mídia.
//!
//! Importa somente caminhos atuais da fachada (`vectora_engine::chat::*`)
//! e chama os métodos inerentes de `MediaKind` e
//! `MediaExecutionContext` sem importar trait de extensão: a extração
//! para `engine-media` preserva API, identidade dos tipos e JSON.

use std::sync::Arc;

use vectora_engine::chat::{
    CapabilityResolver, CapabilityState, ChatRequest, ContentPart, ContentSite, MediaError,
    MediaExecutionContext, MediaKind, MediaMode, MediaPart, MediaRef, MediaStore, Message,
    MessageContent, MessageRole, ModalityCapabilities, PartialCapabilities, sha256_hex,
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000000000000000";
const PNG_SHA256: &str = "5daee16c92bf127b4a62d3cbc21eda8184697db161a453c99ed93c5695f3e4aa";
const PNG_BASE64: &str = "iVBORw0KGgowMDAwMDAwMDAwMDAwMDAw";

struct FixtureStore;

#[async_trait::async_trait]
impl MediaStore for FixtureStore {
    async fn read(&self, media_ref: &MediaRef) -> Result<Vec<u8>, MediaError> {
        if media_ref.asset_id == "asset-png" {
            Ok(PNG.to_vec())
        } else {
            Err(MediaError::Unavailable)
        }
    }

    async fn write_generated(
        &self,
        bytes: Vec<u8>,
        mime_type: &str,
        name: &str,
    ) -> Result<MediaRef, MediaError> {
        Ok(MediaRef {
            asset_id: "generated-png".into(),
            sha256: sha256_hex(&bytes),
            mime_type: mime_type.into(),
            size_bytes: bytes.len() as u64,
            name: name.into(),
        })
    }
}

fn image_part() -> ContentPart {
    MediaKind::Image.into_part(MediaPart {
        media_ref: MediaRef {
            asset_id: "asset-png".into(),
            sha256: PNG_SHA256.into(),
            mime_type: "image/png".into(),
            size_bytes: PNG.len() as u64,
            name: "pixel.png".into(),
        },
        text: None,
        previews: Vec::new(),
    })
}

fn context() -> MediaExecutionContext {
    let resolver = CapabilityResolver::new().with_override(
        "fixture-provider",
        "fixture-model",
        PartialCapabilities {
            vision: Some(CapabilityState::Supported),
            ..PartialCapabilities::default()
        },
    );
    MediaExecutionContext::new(resolver, Arc::new(FixtureStore))
        .with_max_media_bytes(1024)
        .with_max_total_media_bytes(4096)
        .with_max_media_parts(4)
}

fn request() -> ChatRequest {
    let mut message = Message::text(MessageRole::User, "");
    message.content = MessageContent::Parts(vec![
        ContentPart::Text {
            text: "descreva".into(),
        },
        image_part(),
    ]);
    ChatRequest::new("fixture-model", vec![message])
}

#[tokio::test]
async fn fixture_externa_preserva_metodos_inerentes_e_json_do_request() {
    let context = context();
    assert_eq!(context.max_media_bytes, 1024);
    assert_eq!(context.max_total_media_bytes, Some(4096));
    assert_eq!(context.max_media_parts, Some(4));

    let stored = context
        .store_generated_image(PNG.to_vec(), "image/png", "gerada.png")
        .await
        .unwrap();
    assert_eq!(stored.asset_id, "generated-png");
    assert_eq!(stored.sha256, PNG_SHA256);

    let prepared = context
        .prepare_content(
            "fixture-provider",
            "fixture-model",
            vec![image_part()],
            ContentSite::UserMessage,
        )
        .await;
    assert_eq!(prepared.decisions[0].mode, MediaMode::Native);

    let prepared = context
        .prepare_contents(
            "fixture-provider",
            "fixture-model",
            vec![vec![image_part()]],
            ContentSite::UserMessage,
        )
        .await;
    assert_eq!(prepared[0].decisions[0].mode, MediaMode::Native);

    let prepared = context
        .prepare_contents_with_max_media_bytes(
            "fixture-provider",
            "fixture-model",
            vec![vec![image_part()]],
            ContentSite::UserMessage,
            512,
        )
        .await;
    assert_eq!(prepared[0].decisions[0].mode, MediaMode::Native);

    let capabilities = ModalityCapabilities {
        vision: CapabilityState::Supported,
        ..ModalityCapabilities::UNKNOWN
    };
    let prepared = context
        .prepare_contents_with_capabilities(
            "fixture-provider",
            "fixture-model",
            vec![vec![image_part()]],
            ContentSite::UserMessage,
            512,
            capabilities,
        )
        .await;
    assert_eq!(prepared[0].decisions[0].mode, MediaMode::Native);

    let prepared = context.prepare_request("fixture-provider", request()).await;
    assert_eq!(prepared.decisions[0].mode, MediaMode::Native);
    assert_eq!(
        serde_json::to_value(&prepared.request).unwrap(),
        serde_json::json!({
            "contract_version": 1,
            "request": {
                "contract_version": 1,
                "model": "fixture-model",
                "messages": [{
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "descreva"},
                        {"type": "image_url", "image_url": {
                            "url": format!("data:image/png;base64,{PNG_BASE64}")}},
                    ],
                }],
                "options": {},
            },
        })
    );

    let fallback = context
        .prepare_request_text_fallback("fixture-provider", request())
        .await;
    assert_eq!(fallback.decisions[0].mode, MediaMode::Reference);
    let json = serde_json::to_value(&fallback.request).unwrap();
    assert_eq!(json["request"]["messages"][0]["content"][1]["type"], "text");
}
