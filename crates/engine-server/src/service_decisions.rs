//! Decision execution, durable audit and constrained runtime consumers.
use super::*;
use vectora_engine::decisions::{
    self, DecisionEvaluation, DecisionMode, DecisionPurpose, DecisionValue,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvaluateInput {
    purpose: DecisionPurpose,
    request: vectora_engine::chat::DecisionRequest,
}

#[derive(Deserialize, Serialize)]
pub(super) struct CachedDecision {
    pub key: String,
    pub fingerprint: String,
    pub evaluation: DecisionEvaluation,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/decisions/evaluate", post(evaluate))
        .route("/v1/runs/{run_id}/decisions", get(list))
}

async fn evaluate(
    State(state): State<AppState>,
    Json(input): Json<EvaluateInput>,
) -> Result<Json<DecisionEvaluation>, ApiError> {
    if !state.decisions.configured(input.purpose) {
        return Err(ApiError::bad_request());
    }
    Ok(Json(
        state.decisions.evaluate(input.purpose, input.request).await,
    ))
}

#[derive(Deserialize, Serialize)]
struct DecisionHistory {
    evaluations: Vec<CachedDecision>,
    consumption: Vec<DecisionConsumption>,
}

#[derive(Deserialize, Serialize)]
struct DecisionConsumption {
    key: String,
    disposition: String,
}

async fn list(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<DecisionHistory>, ApiError> {
    state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let events = state
        .database
        .lock()
        .await
        .read(&state.scope, &format!("decisions:{run_id}"), 0, 1000)
        .map_err(|_| ApiError::unavailable())?;
    let records = events
        .into_iter()
        .map(|event| serde_json::from_value(event.payload).map_err(|_| ApiError::unavailable()))
        .collect::<Result<Vec<_>, _>>()?;
    let consumption = state
        .database
        .lock()
        .await
        .read(&state.scope, &format!("decision-usage:{run_id}"), 0, 1000)
        .map_err(|_| ApiError::unavailable())?
        .into_iter()
        .map(|event| serde_json::from_value(event.payload).map_err(|_| ApiError::unavailable()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(DecisionHistory {
        evaluations: records,
        consumption,
    }))
}

/// Record the consumer's actual disposition once, including on replay.
pub(super) async fn consume(
    state: &AppState,
    run: &str,
    key: &str,
    disposition: &str,
) -> Result<(), ApiError> {
    let aggregate = format!("decision-usage:{run}");
    let mut db = state.database.lock().await;
    let events = db
        .read(&state.scope, &aggregate, 0, 1000)
        .map_err(|_| ApiError::unavailable())?;
    if events.len() >= 1000 {
        return Err(ApiError::conflict());
    }
    for event in &events {
        let previous: DecisionConsumption =
            serde_json::from_value(event.payload.clone()).map_err(|_| ApiError::unavailable())?;
        if previous.key == key {
            return if previous.disposition == disposition {
                Ok(())
            } else {
                Err(ApiError::conflict())
            };
        }
    }
    let id = format!(
        "decision-use:{run}:{}",
        vectora_engine::chat::sha256_hex(key.as_bytes())
    );
    db.append(EventDraft {
        scope: state.scope.clone(),
        aggregate,
        event_id: id.clone(),
        idempotency_key: id,
        event_type: "decision_consumption.v1".into(),
        payload: json!({"key":key,"disposition":disposition}),
        expected_version: events.len() as u64,
    })
    .map_err(|_| ApiError::unavailable())?;
    Ok(())
}

fn disposition(evaluation: &DecisionEvaluation, positive: bool) -> &'static str {
    if evaluation.audit.require_human {
        "require_human"
    } else if evaluation.answers.is_none() {
        "observed_or_abstained"
    } else if evaluation.audit.mode == Some(DecisionMode::Enforced) {
        if positive { "allowed" } else { "blocked" }
    } else {
        "recommended"
    }
}

/// Persist the validated result before consuming it. Replays reuse the same result.
pub(super) async fn cached(
    state: &AppState,
    run: &str,
    key: &str,
    purpose: DecisionPurpose,
    request: vectora_engine::chat::DecisionRequest,
) -> Result<DecisionEvaluation, ApiError> {
    let bytes = serde_json::to_vec(&(purpose, &request)).map_err(|_| ApiError::bad_request())?;
    let fingerprint = vectora_engine::chat::sha256_hex(&bytes);
    let aggregate = format!("decisions:{run}");
    let find = |events: Vec<vectora_engine::storage::sqlite::LedgerEvent>| -> Result<(Option<DecisionEvaluation>, u64), ApiError> {
        let mut found = None;
        let count = events.len() as u64;
        if count >= 1000 { return Err(ApiError::conflict()); }
        for event in events {
            let record: CachedDecision = serde_json::from_value(event.payload).map_err(|_| ApiError::unavailable())?;
            if record.key == key {
                if record.fingerprint != fingerprint { return Err(ApiError::conflict()); }
                found = Some(record.evaluation);
            }
        }
        Ok((found, count))
    };
    let existing = {
        let db = state.database.lock().await;
        find(
            db.read(&state.scope, &aggregate, 0, 1000)
                .map_err(|_| ApiError::unavailable())?,
        )?
    };
    if let Some(evaluation) = existing.0 {
        return Ok(evaluation);
    }
    let evaluation = state.decisions.evaluate(purpose, request).await;
    let mut db = state.database.lock().await;
    let (existing, version) = find(
        db.read(&state.scope, &aggregate, 0, 1000)
            .map_err(|_| ApiError::unavailable())?,
    )?;
    if let Some(existing) = existing {
        return Ok(existing);
    }
    let id = vectora_engine::chat::sha256_hex(key.as_bytes());
    let record = CachedDecision {
        key: key.into(),
        fingerprint,
        evaluation: evaluation.clone(),
    };
    db.append(EventDraft {
        scope: state.scope.clone(),
        aggregate,
        event_id: format!("decision:{run}:{id}"),
        idempotency_key: format!("decision:{run}:{id}"),
        event_type: "decision_evaluation.v1".into(),
        payload: serde_json::to_value(record).map_err(|_| ApiError::unavailable())?,
        expected_version: version,
    })
    .map_err(|_| ApiError::unavailable())?;
    Ok(evaluation)
}

pub(super) fn blocks(evaluation: &DecisionEvaluation, positive: bool) -> bool {
    evaluation.audit.require_human
        || (evaluation.audit.mode == Some(DecisionMode::Enforced)
            && evaluation.answers.is_some()
            && !positive)
}

/// A route may only choose among server-configured provider/model pairs.
pub(super) async fn route(
    state: &AppState,
    run: &str,
    purpose: DecisionPurpose,
    requested_provider: &str,
    requested_model: &str,
    task: Value,
) -> Result<(String, String), ApiError> {
    if !state.decisions.configured(purpose) {
        return Ok((requested_provider.into(), requested_model.into()));
    }
    let mut choices = BTreeMap::new();
    let mut candidates = BTreeMap::new();
    for (provider, config) in &state.config.providers {
        for model in &config.models {
            let key = format!("candidate_{}", candidates.len());
            choices.insert(key.clone(), json!({"provider":provider,"model":model}));
            candidates.insert(key, (provider.clone(), model.clone()));
        }
    }
    if candidates.is_empty() || candidates.len() > 128 {
        return Err(ApiError::bad_request());
    }
    let request = decisions::choice_request(
        json!({"task":task,"requested_provider":requested_provider,"requested_model":requested_model}),
        "Escolha o modelo mais adequado entre os candidatos autorizados.",
        choices,
    );
    let evaluation = cached(state, run, &format!("route:{purpose:?}"), purpose, request).await?;
    let key = format!("route:{purpose:?}");
    let decision_disposition = if evaluation.audit.require_human {
        "require_human"
    } else if evaluation.answers.is_some() {
        "routed"
    } else {
        "observed_or_abstained"
    };
    consume(state, run, &key, decision_disposition).await?;
    if evaluation.audit.require_human {
        return Err(ApiError::conflict());
    }
    if let Some(answers) = evaluation.answers
        && let Some(DecisionValue::Choice { choice, .. }) = answers.get("decision")
    {
        return candidates
            .get(choice)
            .cloned()
            .ok_or_else(ApiError::conflict);
    }
    Ok((requested_provider.into(), requested_model.into()))
}

pub(super) async fn tool_risk(
    state: &AppState,
    identity: &RunIdentity,
    completion: &ChatCompletion,
    tools: &[ToolContract],
) -> Result<bool, ApiError> {
    let purpose = DecisionPurpose::ToolRisk;
    if !state.decisions.configured(purpose) {
        return Ok(false);
    }
    let mut blocked = false;
    for call in &completion.tool_calls {
        let Some(tool) = tools.iter().find(|tool| tool.name == call.name) else {
            continue;
        };
        let request = decisions::score_request(
            json!({"tool":tool.name,"effect":tool.effect}),
            "Avalie o risco desta ferramenta. Use os níveis de menor para maior risco.",
            vec![
                json!("low"),
                json!("medium"),
                json!("high"),
                json!("critical"),
            ],
        );
        let evaluation = cached(
            state,
            &identity.run_id,
            &format!("risk:{}:{}", identity.turn_id, call.id),
            purpose,
            request,
        )
        .await?;
        let low = matches!(evaluation.answers.as_ref().and_then(|a| a.get("decision")),
            Some(DecisionValue::Score { score, .. }) if *score < 2.0);
        consume(
            state,
            &identity.run_id,
            &format!("risk:{}:{}", identity.turn_id, call.id),
            disposition(&evaluation, low),
        )
        .await?;
        blocked |= blocks(&evaluation, low);
    }
    Ok(blocked)
}

pub(super) async fn predicate(
    state: &AppState,
    identity: &RunIdentity,
    key: &str,
    purpose: DecisionPurpose,
    data: Value,
    question: &str,
) -> Result<bool, ApiError> {
    if !state.decisions.configured(purpose) {
        return Ok(false);
    }
    let evaluation = cached(
        state,
        &identity.run_id,
        key,
        purpose,
        decisions::noul_request(data, question),
    )
    .await?;
    let positive = matches!(evaluation.answers.as_ref().and_then(|a| a.get("decision")),
        Some(DecisionValue::Noul { probability }) if *probability >= 0.5);
    consume(
        state,
        &identity.run_id,
        key,
        disposition(&evaluation, positive),
    )
    .await?;
    Ok(blocks(&evaluation, positive))
}

pub(super) fn task_text(request: &ChatRequest) -> Value {
    use vectora_engine::chat::{MessageContent, MessageRole};
    request
        .messages
        .iter()
        .rev()
        .find_map(|message| match (&message.role, &message.content) {
            (MessageRole::User, MessageContent::Text(text)) => {
                Some(text.chars().take(16_384).collect::<String>())
            }
            _ => None,
        })
        .map(Value::String)
        .unwrap_or(Value::Null)
}

/// Bounded conversation content sent only to the explicitly authorized provider.
pub(super) fn message_context(request: &ChatRequest) -> Vec<Value> {
    use vectora_engine::chat::{MessageContent, MessageRole};
    request
        .messages
        .iter()
        .rev()
        .take(16)
        .filter_map(|message| {
            if matches!(message.role, MessageRole::System) {
                return None;
            }
            match &message.content {
                MessageContent::Text(text) => Some(json!({
                    "role": message.role, "content": text.chars().take(2048).collect::<String>()
                })),
                _ => None,
            }
        })
        .collect()
}
