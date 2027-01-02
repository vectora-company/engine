//! Operator-authorized workspace access. Disabled unless a root is configured.
use super::*;
use engine_chat::chat::{ToolArguments, ToolCall};
use engine_workspace::workspace::Workspace;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadRequest {
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewRequest {
    path: String,
    content: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceRequest {
    path: String,
    expected_sha256: Option<String>,
    content: String,
    confirmed: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestRequest {
    executable: PathBuf,
    arguments: Vec<String>,
    files: Vec<PathBuf>,
    confirmed: bool,
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/read", post(read))
        .route("/v1/workspace/list", post(list))
        .route("/v1/workspace/preview", post(preview))
        .route("/v1/workspace/replace", post(replace))
        .route("/v1/workspace/test", post(test))
}
async fn list(
    State(state): State<AppState>,
    Json(input): Json<ReadRequest>,
) -> Result<Json<Value>, StatusCode> {
    let workspace = workspace(&state)?;
    let result = tokio::task::spawn_blocking(move || {
        workspace.execute(&ToolCall {
            id: "server-list".into(),
            name: "workspace_list".into(),
            arguments: ToolArguments::from_json(&json!({"path":input.path}).to_string()),
        })
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::FORBIDDEN)?;
    let entries: Value =
        serde_json::from_str(&result).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"entries":entries})))
}
async fn test(
    State(state): State<AppState>,
    Json(input): Json<TestRequest>,
) -> Result<Json<Value>, StatusCode> {
    if !input.confirmed
        || !state
            .config
            .workspace_executables
            .contains(&input.executable)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    #[cfg(target_os = "linux")]
    {
        use engine_workspace::workspace_sandbox::{SandboxPolicy, SandboxRequest};
        let workspace = workspace(&state)?;
        let policy = SandboxPolicy {
            executables: state.config.workspace_executables.clone(),
            timeout_ms: 60_000,
            cpu_seconds: 30,
            memory_bytes: 1024 * 1024 * 1024,
            output_bytes: 1024 * 1024,
        };
        let result = workspace
            .run_sandbox(
                SandboxRequest {
                    executable: input.executable,
                    arguments: input.arguments,
                    files: input.files,
                },
                &policy,
            )
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        Ok(Json(json!({"exit_code":result.exit_code,
            "stdout":String::from_utf8_lossy(&result.stdout),
            "stderr":String::from_utf8_lossy(&result.stderr)})))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (input.arguments, input.files);
        Err(StatusCode::SERVICE_UNAVAILABLE)
    }
}
async fn preview(
    State(state): State<AppState>,
    Json(input): Json<PreviewRequest>,
) -> Result<Json<Value>, StatusCode> {
    let workspace = workspace(&state)?;
    let (digest, diff) = tokio::task::spawn_blocking(move || {
        workspace.preview(Path::new(&input.path), &input.content)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(Json(json!({"sha256":digest,"diff":diff})))
}
fn workspace(state: &AppState) -> Result<Workspace, StatusCode> {
    let root = state
        .config
        .workspace_root
        .as_deref()
        .ok_or(StatusCode::FORBIDDEN)?;
    Workspace::open(root).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
async fn read(
    State(state): State<AppState>,
    Json(input): Json<ReadRequest>,
) -> Result<Json<Value>, StatusCode> {
    let workspace = workspace(&state)?;
    let result = tokio::task::spawn_blocking(move || {
        workspace.execute(&ToolCall {
            id: "server-read".into(),
            name: "workspace_read".into(),
            arguments: ToolArguments::from_json(&json!({"path":input.path}).to_string()),
        })
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(Json(json!({"content":result})))
}
async fn replace(
    State(state): State<AppState>,
    Json(input): Json<ReplaceRequest>,
) -> Result<Json<Value>, StatusCode> {
    if !state.config.workspace_writes || !input.confirmed {
        return Err(StatusCode::FORBIDDEN);
    }
    let workspace = workspace(&state)?;
    let digest = tokio::task::spawn_blocking(move || {
        workspace.apply_edit(
            &engine_workspace::workspace::WorkspaceEdit {
                path: input.path.into(),
                expected_sha256: input.expected_sha256,
                content: input.content,
            },
            input.confirmed,
        )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::CONFLICT)?;
    Ok(Json(json!({"sha256":digest})))
}
