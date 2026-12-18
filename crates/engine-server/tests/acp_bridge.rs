use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::Mutex,
};

#[derive(Default)]
struct Fixture {
    entries: Vec<Value>,
    admissions: Vec<Value>,
}
type Shared = Arc<Mutex<Fixture>>;

async fn new_session(State(s): State<Shared>) -> Json<Value> {
    s.lock()
        .await
        .entries
        .push(json!({"sequence":1,"entry":{"type":"created"}}));
    Json(json!({"sequence":1}))
}
async fn entries(
    State(s): State<Shared>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, u64>>,
) -> Json<Value> {
    let after = query.get("after").copied().unwrap_or(0);
    let s = s.lock().await;
    Json(json!(
        s.entries
            .iter()
            .filter(|row| row["sequence"].as_u64().unwrap() > after)
            .collect::<Vec<_>>()
    ))
}
async fn append(State(s): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    let mut s = s.lock().await;
    let sequence = s.entries.len() + 1;
    let row = json!({"sequence":sequence,"entry":body["entry"]});
    s.entries.push(row.clone());
    Json(row)
}
async fn admit(State(s): State<Shared>, Json(body): Json<Value>) -> StatusCode {
    let mut s = s.lock().await;
    s.admissions.push(body);
    if s.admissions.len() == 1 {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::ACCEPTED
    }
}
async fn transcript(State(s): State<Shared>) -> Json<Value> {
    let s = s.lock().await;
    Json(json!({"messages":s.admissions.last().unwrap()["request"]["messages"]}))
}
async fn events(
    Path(run): Path<String>,
    State(s): State<Shared>,
) -> impl axum::response::IntoResponse {
    let s = s.lock().await;
    let session = s.admissions.last().unwrap()["identity"]["thread_id"]
        .as_str()
        .unwrap();
    let mut frames = String::new();
    for (sequence, kind) in [
        (1, json!({"type":"message_delta","data":{"text":"hello"}})),
        (2, json!({"type":"terminal","data":{"status":"completed"}})),
    ] {
        let id = format!("e{sequence}");
        let event = json!({"contract_version":1,"event_id":id,"conversation_id":session,
            "run_id":run,"sequence":sequence,"timestamp_ms":1,"source":"fixture","kind":kind});
        frames.push_str(&format!("id: {id}\ndata: {event}\n\n"));
    }
    ([(header::CONTENT_TYPE, "text/event-stream")], frames)
}

#[tokio::test]
async fn real_stdio_client_recovers_admission_after_failure() {
    let state = Shared::default();
    let app = Router::new()
        .route("/v1/sessions", post(new_session))
        .route("/v1/sessions/{id}/entries", get(entries).post(append))
        .route("/v1/runs", post(admit))
        .route("/v1/runs/{id}/events", get(events))
        .route("/v1/runs/{id}/transcript", get(transcript))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let template =
        std::env::temp_dir().join(format!("engine-acp-template-{}.json", std::process::id()));
    std::fs::write(&template, "{}").unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_vectora-engine-acp"))
        .env("ENGINE_SERVER_URL", base)
        .env("ENGINE_SERVER_TOKEN", "test")
        .env("ENGINE_ACP_RUN_TEMPLATE", &template)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    async fn send(input: &mut tokio::process::ChildStdin, v: Value) {
        input.write_all(format!("{v}\n").as_bytes()).await.unwrap();
    }
    async fn receive(
        output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    ) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), output.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    )
    .await;
    assert_eq!(receive(&mut output).await["result"]["protocolVersion"], 1);
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}),
    )
    .await;
    let session = receive(&mut output).await["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":3,"method":"session/prompt",
        "params":{"sessionId":session,"prompt":[{"type":"text","text":"question"}]}}),
    )
    .await;
    assert!(receive(&mut output).await.get("error").is_some());
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":4,"method":"session/load","params":{"sessionId":session}}),
    )
    .await;
    loop {
        let message = receive(&mut output).await;
        if message["id"] == 4 {
            break;
        }
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if state.lock().await.entries.len() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("turno não foi concluído");
    let state = state.lock().await;
    assert_eq!(state.admissions.len(), 2);
    assert_eq!(state.admissions[0], state.admissions[1]);
    assert_eq!(state.entries[1]["entry"]["type"], "turn_started");
    assert_eq!(state.entries[2]["entry"]["type"], "turn_finished");
    assert_eq!(state.entries[2]["entry"]["messages"][0]["content"], "hello");
    drop(state);
    child.kill().await.unwrap();
    server.abort();
    let _ = std::fs::remove_file(template);
}
