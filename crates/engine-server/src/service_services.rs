//! Optional Services operations behind the server's existing authentication.
use super::*;
use axum::extract::Query;
#[path = "service_services_sync.rs"]
mod sync;
use vectora_engine::services::{LibraryKind, LibraryStore, ServicesClient, ServicesError};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServicesConfig {
    pub base_url: String,
    pub token_file: PathBuf,
    /// Expected Services account; cached resources are isolated by this ID.
    pub account_id: String,
    pub library_directory: PathBuf,
    #[serde(default = "services_timeout")]
    pub timeout_secs: u64,
}
fn services_timeout() -> u64 {
    30
}

fn client(state: &AppState) -> Result<ServicesClient, StatusCode> {
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if !(1..=300).contains(&config.timeout_secs) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let metadata =
        std::fs::metadata(&config.token_file).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let token =
        std::fs::read_to_string(&config.token_file).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    ServicesClient::new(
        &config.base_url,
        token.trim().to_owned(),
        Duration::from_secs(config.timeout_secs),
    )
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
fn status(error: ServicesError) -> StatusCode {
    match error {
        ServicesError::Invalid => StatusCode::BAD_REQUEST,
        ServicesError::NotFound => StatusCode::NOT_FOUND,
        ServicesError::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        ServicesError::Unauthorized | ServicesError::Forbidden => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_GATEWAY,
    }
}
fn kind(raw: &str) -> Result<LibraryKind, StatusCode> {
    match raw {
        "skills" => Ok(LibraryKind::Skills),
        "mcp" => Ok(LibraryKind::Mcp),
        "memory-buckets" => Ok(LibraryKind::MemoryBuckets),
        _ => Err(StatusCode::BAD_REQUEST),
    }
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .merge(sync::routes())
        .route("/v1/services/account", get(account))
        .route("/v1/services/organizations", get(organizations))
        .route("/v1/services/library/{kind}", get(list))
        .route("/v1/services/library/{kind}/install", post(install))
        .route("/v1/services/installed", get(installed))
        .route("/v1/services/library/mcp/register", post(register_mcp))
        .route("/v1/services/registered/mcp", get(registered_mcp))
        .route("/v1/services/library/skills/activate", post(activate_skill))
}
async fn account(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let account = client(&state)?.account().await.map_err(status)?;
    Ok(Json(
        serde_json::to_value(account).map_err(|_| StatusCode::BAD_GATEWAY)?,
    ))
}
async fn organizations(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let organizations = client(&state)?.organizations().await.map_err(status)?;
    Ok(Json(
        serde_json::to_value(organizations).map_err(|_| StatusCode::BAD_GATEWAY)?,
    ))
}
#[derive(Deserialize)]
struct Search {
    q: Option<String>,
}
async fn list(
    State(state): State<AppState>,
    AxumPath(raw): AxumPath<String>,
    Query(query): Query<Search>,
) -> Result<Json<Value>, StatusCode> {
    let entries = client(&state)?
        .list(kind(&raw)?, query.q.as_deref())
        .await
        .map_err(status)?;
    Ok(Json(
        serde_json::to_value(entries).map_err(|_| StatusCode::BAD_GATEWAY)?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Install {
    slug: String,
    version: String,
}
async fn install(
    State(state): State<AppState>,
    AxumPath(raw): AxumPath<String>,
    Json(input): Json<Install>,
) -> Result<Json<Value>, StatusCode> {
    let kind = kind(&raw)?;
    let client = client(&state)?;
    let account = client.account().await.map_err(status)?;
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if config.account_id.is_empty() || account.id != config.account_id {
        return Err(StatusCode::FORBIDDEN);
    }
    let item = client.item(kind, &input.slug).await.map_err(status)?;
    let version = item
        .versions
        .into_iter()
        .find(|v| v.version == input.version && v.status == "ready")
        .ok_or(StatusCode::NOT_FOUND)?;
    let checksum = version.checksum.as_deref().ok_or(StatusCode::BAD_GATEWAY)?;
    let bytes = client
        .download(kind, &input.slug, &input.version, checksum)
        .await
        .map_err(status)?;
    let directory = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
        .library_directory
        .clone();
    let scope = serde_json::to_string(&(&state.scope, &config.account_id))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let artifact = tokio::task::spawn_blocking(move || {
        LibraryStore::new(directory)?.install(&scope, &item.entry, &version, &bytes)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(status)?;
    Ok(Json(
        serde_json::to_value(artifact).map_err(|_| StatusCode::BAD_GATEWAY)?,
    ))
}
async fn installed(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if config.account_id.is_empty() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let directory = config.library_directory.clone();
    let scope = serde_json::to_string(&(&state.scope, &config.account_id))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let artifacts = tokio::task::spawn_blocking(move || LibraryStore::new(directory)?.list(&scope))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(status)?;
    Ok(Json(
        serde_json::to_value(artifacts).map_err(|_| StatusCode::BAD_GATEWAY)?,
    ))
}

/// Explicit activation keeps downloaded content inert until the host trusts its source.
async fn activate_skill(
    State(state): State<AppState>,
    Json(input): Json<Install>,
) -> Result<Json<Value>, StatusCode> {
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if config.account_id.is_empty() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let artifact_scope = serde_json::to_string(&(&state.scope, &config.account_id))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let source = format!("services:{}", config.account_id);
    let directory = config.library_directory.clone();
    let database = state.config.sqlite_path.clone();
    let trusted = state.config.trusted_skill_sources.clone();
    let scope = state.scope.clone();
    let installed = tokio::task::spawn_blocking(move || {
        let library = LibraryStore::new(directory).map_err(status)?;
        let artifact = library
            .list(&artifact_scope)
            .map_err(status)?
            .into_iter()
            .find(|a| {
                a.entry.kind == LibraryKind::Skills
                    && a.entry.slug == input.slug
                    && a.version.version == input.version
            })
            .ok_or(StatusCode::NOT_FOUND)?;
        let mut store = vectora_engine::skill_store::SqliteSkillStore::open(&database, trusted)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        store
            .activate_library_skill(
                &scope,
                &source,
                &library,
                &artifact_scope,
                &artifact.entry,
                &artifact.version,
            )
            .map_err(|error| match error {
                vectora_engine::skill_store::SkillStoreError::Untrusted => StatusCode::FORBIDDEN,
                vectora_engine::skill_store::SkillStoreError::Invalid
                | vectora_engine::skill_store::SkillStoreError::Skill(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            })
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    Ok(Json(
        serde_json::to_value(installed).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterMcp {
    slug: String,
    #[serde(default)]
    allow_process: bool,
}

async fn register_mcp(
    State(state): State<AppState>,
    Json(input): Json<RegisterMcp>,
) -> Result<Json<Value>, StatusCode> {
    let client = client(&state)?;
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if client.account().await.map_err(status)?.id != config.account_id
        || config.account_id.is_empty()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let item = client
        .item(LibraryKind::Mcp, &input.slug)
        .await
        .map_err(status)?;
    let scope = serde_json::to_string(&(&state.scope, &config.account_id))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let database = state.config.sqlite_path.clone();
    let registration = tokio::task::spawn_blocking(move || {
        vectora_engine::services::McpRegistry::open(&database)?.install(
            &scope,
            &item.entry,
            input.allow_process,
        )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(status)?;
    Ok(Json(
        serde_json::to_value(registration).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}

async fn registered_mcp(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let scope = serde_json::to_string(&(&state.scope, &config.account_id))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let database = state.config.sqlite_path.clone();
    let entries = tokio::task::spawn_blocking(move || {
        vectora_engine::services::McpRegistry::open(&database)?.list(&scope)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(status)?;
    Ok(Json(
        serde_json::to_value(entries).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    ))
}
