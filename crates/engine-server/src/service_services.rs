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
    let signers = state.config.trusted_skill_signers.clone();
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
            .map(|store| store.with_trusted_signers(signers))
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

/// OpenAPI descriptions for the optional Services routes.
pub(super) fn openapi_paths() -> Value {
    let response = |description: &str| {
        serde_json::json!({
            "description": description,
            "content": {"application/json": {"schema": {"type": "object"}}}
        })
    };
    let operation = |description: &str| {
        serde_json::json!({
            "responses": {
                "200": response(description),
                "401": {"description": "Token ausente ou inválido"},
                "403": {"description": "Acesso negado"},
                "503": {"description": "Services não configurado"}
            }
        })
    };
    let array_operation = |description: &str| {
        let mut result = operation(description);
        result["responses"]["200"]["content"]["application/json"]["schema"] =
            serde_json::json!({"type": "array", "items": {"type": "object"}});
        result
    };
    let kind = serde_json::json!({
        "name": "kind", "in": "path", "required": true,
        "schema": {"type": "string", "enum": ["skills", "mcp", "memory-buckets"]}
    });
    let id = serde_json::json!({
        "name": "id", "in": "path", "required": true,
        "schema": {"type": "string", "pattern": "^[A-Za-z0-9_-]{1,128}$"}
    });
    let install_body = serde_json::json!({
        "required": true, "content": {"application/json": {"schema": {
            "type": "object", "additionalProperties": false,
            "required": ["slug", "version"],
            "properties": {"slug": {"type": "string"}, "version": {"type": "string"}}
        }}}
    });
    let mut list = array_operation("Catálogo do tipo solicitado");
    list["parameters"] = serde_json::json!([kind.clone(), {
        "name": "q", "in": "query", "schema": {"type": "string"}
    }]);
    let mut install = operation("Artefato verificado e armazenado");
    install["parameters"] = serde_json::json!([kind.clone()]);
    install["requestBody"] = install_body.clone();
    let mut activate = operation("Skill ativada explicitamente");
    activate["requestBody"] = install_body;
    let mut read = operation("Recurso local em base64");
    read["parameters"] = serde_json::json!([kind.clone(), id.clone()]);
    let mut write = operation("Alteração local condicional");
    write["parameters"] = serde_json::json!([kind, id]);
    write["requestBody"] = serde_json::json!({
        "required": true, "content": {"application/json": {"schema": {
            "type": "object", "additionalProperties": false,
            "required": ["expected_digest", "payload_base64"],
            "properties": {
                "expected_digest": {"type": ["string", "null"], "pattern": "^[a-f0-9]{64}$"},
                "payload_base64": {"type": ["string", "null"], "contentEncoding": "base64"}
            }
        }}}
    });
    write["responses"]["409"] = serde_json::json!({"description": "Digest local mudou"});
    let mut register = operation("Registro MCP");
    register["requestBody"] = serde_json::json!({
        "required": true, "content": {"application/json": {"schema": {
            "type": "object", "additionalProperties": false, "required": ["slug"],
            "properties": {"slug": {"type": "string"}, "allow_process": {"type": "boolean", "default": false}}
        }}}
    });
    serde_json::json!({
        "/v1/services/account": {"get": operation("Conta autenticada")},
        "/v1/services/organizations": {"get": array_operation("Organizações da conta")},
        "/v1/services/library/{kind}": {"get": list},
        "/v1/services/library/{kind}/install": {"post": install},
        "/v1/services/installed": {"get": array_operation("Artefatos locais")},
        "/v1/services/library/skills/activate": {"post": activate},
        "/v1/services/library/mcp/register": {"post": register},
        "/v1/services/registered/mcp": {"get": array_operation("Registros MCP")},
        "/v1/services/sync": {
            "get": array_operation("Digests locais"),
            "post": operation("Uma passagem de sincronização")
        },
        "/v1/services/sync/{kind}/{id}": {"get": read, "put": write}
    })
}
