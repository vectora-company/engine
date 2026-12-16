//! Operator-authorized workspace access. Disabled unless a root is configured.
use super::*;
use vectora_engine::{
    chat::{ToolArguments, ToolCall},
    workspace::Workspace,
};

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
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspace/read", post(read))
        .route("/v1/workspace/preview", post(preview))
        .route("/v1/workspace/replace", post(replace))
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
        workspace
            .execute(&ToolCall {
                id: "server-read".into(),
                name: "workspace_read".into(),
                arguments: ToolArguments::from_json(&json!({"path":input.path}).to_string()),
            })
            .map(str::to_owned)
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
        workspace.replace(
            Path::new(&input.path),
            input.expected_sha256.as_deref(),
            &input.content,
        )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::CONFLICT)?;
    Ok(Json(json!({"sha256":digest})))
}
