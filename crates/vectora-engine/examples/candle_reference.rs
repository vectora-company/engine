//! Measure a local Candle model using the public chat contract.
use futures_util::StreamExt;
use std::{env, time::Instant};
use vectora_engine::chat::{
    CHAT_CONTRACT_VERSION, CandleClient, CandleSettings, ChatEventKind, ChatRequest,
    GenerationOptions, Message, MessageRole,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let weights = env::var("VECTORA_CANDLE_GGUF")?;
    let tokenizer = env::var("VECTORA_CANDLE_TOKENIZER")?;
    let start = Instant::now();
    let client = CandleClient::load(CandleSettings {
        model_id: "reference".into(),
        weights: weights.into(),
        tokenizer: tokenizer.into(),
        context_tokens: 512,
        max_output_tokens: 16,
        chat_template: Default::default(),
    })?;
    println!("load_ms={}", start.elapsed().as_millis());
    let request = ChatRequest {
        contract_version: CHAT_CONTRACT_VERSION,
        model: "reference".into(),
        messages: vec![Message::text(MessageRole::User, "Once upon a time")],
        options: GenerationOptions {
            temperature: Some(0.0),
            max_tokens: Some(16),
        },
        tools: vec![],
        extensions: Default::default(),
    };
    let start = Instant::now();
    let mut stream = client.stream(request)?;
    let mut text = String::new();
    let mut completed = false;
    while let Some(event) = stream.next().await {
        match event?.event {
            ChatEventKind::TextDelta { text: delta } => text.push_str(&delta),
            ChatEventKind::Completed { .. } => completed = true,
            _ => {}
        }
    }
    if text.is_empty() || !completed {
        return Err("incomplete generation".into());
    }
    println!(
        "generation_ms={} text={text:?}",
        start.elapsed().as_millis()
    );
    if let Ok(status) = std::fs::read_to_string("/proc/self/status")
        && let Some(line) = status.lines().find(|line| line.starts_with("VmHWM:"))
    {
        println!("{line}");
    }
    Ok(())
}
