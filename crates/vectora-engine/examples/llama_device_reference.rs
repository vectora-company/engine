//! Reproducible remote llama-server reference. Credentials come from the environment.
use futures_util::StreamExt;
use serde_json::json;
use std::{env, time::Instant};
use vectora_engine::chat::{
    ChatEventKind, ChatRequest, LlamaServerClient, LlamaServerSettings, Message, MessageRole,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let model = env::var("AI_MODEL")?;
    let client = LlamaServerClient::new(LlamaServerSettings {
        base_url: env::var("AI_BASE_URL")?,
        api_key: Some(env::var("AI_API_KEY")?),
        headers: Default::default(),
        connect_timeout_ms: 10_000,
        read_timeout_ms: 60_000,
        total_timeout_ms: 300_000,
        retry_connect_attempts: 0,
        max_response_bytes: 16 * 1024 * 1024,
        max_media_bytes: 16 * 1024 * 1024,
        max_event_bytes: 1024 * 1024,
    })?;
    let mut request = ChatRequest::new(
        model.clone(),
        vec![Message::text(
            MessageRole::User,
            "Explique em três frases o que é uma árvore binária.",
        )],
    );
    // Request usage in the final SSE frame when supported by llama-server.
    request
        .extensions
        .insert("stream_options".into(), json!({"include_usage":true}));
    request.options.temperature = Some(0.0);
    request.options.max_tokens = Some(64);
    let started = Instant::now();
    let mut stream = client.stream(request).await?;
    let mut first = None;
    let mut usage = None;
    let mut completed = false;
    while let Some(event) = stream.next().await {
        match event?.event {
            ChatEventKind::TextDelta { text } if !text.is_empty() => {
                first.get_or_insert_with(|| started.elapsed().as_millis());
            }
            ChatEventKind::Usage { usage: u } => usage = Some(u),
            ChatEventKind::Completed { .. } => {
                completed = true;
                break;
            }
            _ => {}
        }
    }
    if !completed {
        return Err("stream ended without completion".into());
    }
    let elapsed = started.elapsed().as_millis();
    let client_peak_kib = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("VmHWM:")
                    .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            })
        });
    println!(
        "{}",
        json!({"model":model,"elapsed_ms":elapsed,"first_token_ms":first,
        "usage":usage,"client_peak_rss_kib":client_peak_kib,"server_peak_rss_kib":null,
        "max_output_tokens":64,"temperature":0.0})
    );
    Ok(())
}
