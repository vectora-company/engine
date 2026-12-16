//! Durable automation control plane for authenticated hosts.
use super::*;
use vectora_engine::storage::sqlite::automations::{AutomationFinish, AutomationJob, JobRevision};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/automations", post(schedule))
        .route("/v1/automations/{id}", get(read))
        .route("/v1/automations/{id}/claim", post(claim))
        .route("/v1/automations/{id}/finish", post(finish))
        .route("/v1/automations/{id}/cancel", post(cancel))
}

fn error(error: LedgerError) -> ApiError {
    match error {
        LedgerError::InvalidInput => ApiError::bad_request(),
        LedgerError::VersionConflict => ApiError::conflict(),
        _ => ApiError::unavailable(),
    }
}

async fn schedule(
    State(state): State<AppState>,
    Json(job): Json<AutomationJob>,
) -> Result<Json<JobRevision>, ApiError> {
    let revision = state
        .database
        .lock()
        .await
        .schedule_automation(&state.scope, job)
        .map_err(error)?;
    Ok(Json(revision))
}

async fn read(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<JobRevision>, ApiError> {
    let revision = state
        .database
        .lock()
        .await
        .automation(&state.scope, &id)
        .map_err(error)?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(revision))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    expected: u64,
    claim: String,
    lease_ms: u64,
}

async fn claim(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<Claim>,
) -> Result<Json<JobRevision>, ApiError> {
    if input.lease_ms > 3_600_000 {
        return Err(ApiError::bad_request());
    }
    let revision = state
        .database
        .lock()
        .await
        .claim_automation(
            &state.scope,
            &id,
            input.expected,
            &input.claim,
            now_ms(),
            input.lease_ms,
        )
        .map_err(error)?;
    Ok(Json(revision))
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum Outcome {
    Completed { result: Value },
    Failed { result: Value },
    RetrySafe { result: Value, retry_at_ms: u64 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    expected: u64,
    claim: String,
    outcome: Outcome,
}

async fn finish(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<Finish>,
) -> Result<Json<JobRevision>, ApiError> {
    let outcome = match input.outcome {
        Outcome::Completed { result } => AutomationFinish::Completed(result),
        Outcome::Failed { result } => AutomationFinish::Failed(result),
        Outcome::RetrySafe {
            result,
            retry_at_ms,
        } => AutomationFinish::RetrySafe {
            result,
            retry_at_ms,
        },
    };
    let revision = state
        .database
        .lock()
        .await
        .finish_automation(&state.scope, &id, input.expected, &input.claim, outcome)
        .map_err(error)?;
    Ok(Json(revision))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    expected: u64,
}

async fn cancel(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<Cancel>,
) -> Result<Json<JobRevision>, ApiError> {
    let revision = state
        .database
        .lock()
        .await
        .cancel_automation(&state.scope, &id, input.expected)
        .map_err(error)?;
    Ok(Json(revision))
}
