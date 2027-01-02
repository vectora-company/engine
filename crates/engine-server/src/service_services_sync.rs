//! Account-scoped synchronization. Credentials never enter the resource store.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use engine_services::services::{
    CredentialConsent, LocalSyncStore, ResourceKey, ResourceKind, SqliteSyncStore,
};

fn key(kind: &str, id: String) -> Result<ResourceKey, StatusCode> {
    let kind = match kind {
        "skills" => ResourceKind::Skills,
        "mcp" => ResourceKind::Mcp,
        "memory-buckets" => ResourceKind::MemoryBuckets,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(ResourceKey { kind, id })
}

fn store(state: &AppState) -> Result<SqliteSyncStore, StatusCode> {
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if config.account_id.is_empty() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let scope = serde_json::to_string(&(&config.account_id, "account"))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    SqliteSyncStore::open(&state.config.sqlite_path, &scope).map_err(status)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/services/sync", get(snapshot).post(run))
        .route("/v1/services/sync/{kind}/{id}", get(read).put(write))
}

async fn snapshot(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let result = tokio::task::spawn_blocking(move || {
        store(&state)?.snapshot().map_err(status).map(|rows| rows.into_iter()
            .map(|(key, digest)| serde_json::json!({"kind": key.kind, "id": key.id, "digest": digest}))
            .collect::<Vec<_>>())
    }).await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    Ok(Json(serde_json::json!(result)))
}

async fn read(
    State(state): State<AppState>,
    AxumPath((kind, id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, StatusCode> {
    let key = key(&kind, id)?;
    let value = tokio::task::spawn_blocking(move || store(&state)?.read(&key).map_err(status))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(
        serde_json::json!({"payload_base64": STANDARD.encode(value)}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    expected_digest: Option<String>,
    /// Null deletes a resource. Deletion requires a previously observed digest.
    payload_base64: Option<String>,
}

async fn write(
    State(state): State<AppState>,
    AxumPath((kind, id)): AxumPath<(String, String)>,
    Json(input): Json<Write>,
) -> Result<Json<Value>, StatusCode> {
    let key = key(&kind, id)?;
    if input.payload_base64.is_none() && input.expected_digest.is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if input
        .payload_base64
        .as_ref()
        .is_some_and(|s| s.len() > 11_184_812)
    {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let bytes = input
        .payload_base64
        .map(|s| STANDARD.decode(s).map_err(|_| StatusCode::BAD_REQUEST))
        .transpose()?;
    let changed = tokio::task::spawn_blocking(move || {
        let mut store = store(&state)?;
        store
            .compare_and_set(&key, input.expected_digest.as_deref(), bytes.as_deref())
            .map_err(status)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    if !changed {
        return Err(StatusCode::CONFLICT);
    }
    Ok(Json(serde_json::json!({"changed": true})))
}

async fn run(State(state): State<AppState>) -> Result<Json<Value>, StatusCode> {
    let client = client(&state)?;
    let config = state
        .config
        .services
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if client.account().await.map_err(status)?.id != config.account_id {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut store = tokio::task::spawn_blocking(move || store(&state))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    let report = client
        .sync_resources("account", &mut store, CredentialConsent::Exclude)
        .await
        .map_err(status)?;
    let keys = |keys: Vec<ResourceKey>| {
        keys.into_iter()
            .map(|k| serde_json::json!({"kind": k.kind, "id": k.id}))
            .collect::<Vec<_>>()
    };
    Ok(Json(
        serde_json::json!({"applied": keys(report.applied), "conflicts": keys(report.conflicts)}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_credentials_and_path_traversal() {
        assert!(key("credentials", "id".into()).is_err());
        assert!(key("skills", "../id".into()).is_err());
        assert!(key("memory-buckets", "valid-id".into()).is_ok());
    }
}
