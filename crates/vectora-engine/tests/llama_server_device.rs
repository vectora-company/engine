use std::{env, time::Duration};

use futures_util::StreamExt;
use vectora_engine::chat::{
    ChatError, ChatEventKind, ChatRequest, LlamaServerClient, LlamaServerSettings, Message,
    MessageRole,
};

fn configured_client(api_key: Option<String>) -> LlamaServerClient {
    let base_url = env::var("AI_BASE_URL").expect("AI_BASE_URL must be loaded from .env");
    let settings = LlamaServerSettings {
        base_url,
        api_key,
        headers: Default::default(),
        connect_timeout_ms: 10_000,
        read_timeout_ms: 60_000,
        total_timeout_ms: 300_000,
        retry_connect_attempts: 0,
        max_response_bytes: 16 * 1024 * 1024,
        max_media_bytes: 16 * 1024 * 1024,
        max_event_bytes: 1024 * 1024,
    };
    LlamaServerClient::new(settings).expect("llama-server settings should be valid")
}

fn api_key() -> String {
    env::var("AI_API_KEY").expect("AI_API_KEY must be loaded from .env")
}

fn model() -> String {
    env::var("AI_MODEL").expect("AI_MODEL must be loaded from .env")
}

fn request(prompt: &str) -> ChatRequest {
    let mut request = ChatRequest::new(model(), vec![Message::text(MessageRole::User, prompt)]);
    request.options.max_tokens = Some(48);
    request.options.temperature = Some(0.0);
    request
}

#[tokio::test]
#[ignore = "requires the configured remote llama-server and can consume device resources"]
async fn discovers_configured_model_on_device() {
    let client = configured_client(Some(api_key()));
    let models = client
        .models()
        .await
        .expect("model discovery should succeed");

    assert!(
        models.data.iter().any(|available| available.id == model()),
        "configured model was not returned by llama-server"
    );
}

#[tokio::test]
#[ignore = "requires the configured remote llama-server and can consume device resources"]
async fn completes_chat_with_configured_model() {
    let client = configured_client(Some(api_key()));
    let completion = client
        .complete(request(
            "Responda brevemente em português confirmando que a integração funciona.",
        ))
        .await
        .expect("chat completion should succeed");

    assert!(!completion.content.trim().is_empty());
    assert!(
        completion.usage.is_some(),
        "llama-server should report token usage"
    );
}

#[tokio::test]
#[ignore = "requires the configured remote llama-server and can consume device resources"]
async fn streams_chat_events_from_configured_model() {
    let client = configured_client(Some(api_key()));
    let mut stream = client
        .stream(request("Responda apenas com a palavra pronto."))
        .await
        .expect("chat stream should start");
    let mut text = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);

    loop {
        let event = tokio::time::timeout_at(deadline, stream.next())
            .await
            .expect("chat stream should finish before the deadline")
            .expect("chat stream should emit a completion event")
            .expect("chat stream event should be valid");
        match event.event {
            ChatEventKind::TextDelta { text: delta } => text.push_str(&delta),
            ChatEventKind::Completed { .. } => break,
            _ => {}
        }
    }

    assert!(
        !text.trim().is_empty(),
        "stream should contain generated text"
    );
}

#[tokio::test]
#[ignore = "requires the configured remote llama-server"]
async fn rejects_chat_with_invalid_api_key() {
    let client = configured_client(Some("invalid-integration-test-key".to_owned()));

    assert!(matches!(
        client
            .complete(request(
                "Esta chamada deve ser rejeitada pela autenticação."
            ))
            .await,
        Err(ChatError::Authentication)
    ));
}
