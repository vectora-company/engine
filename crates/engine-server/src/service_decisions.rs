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
    next_evaluation: Option<u64>,
    next_consumption: Option<u64>,
}

#[derive(Default, Deserialize)]
struct HistoryCursor {
    #[serde(default)]
    evaluation: u64,
    #[serde(default)]
    consumption: u64,
}

#[derive(Deserialize, Serialize)]
struct DecisionConsumption {
    key: String,
    disposition: String,
}

async fn list(
    State(state): State<AppState>,
    AxumPath(run_id): AxumPath<String>,
    axum::extract::Query(cursor): axum::extract::Query<HistoryCursor>,
) -> Result<Json<DecisionHistory>, ApiError> {
    state
        .runs
        .lock()
        .await
        .load_latest(&run_id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    let db = state.database.lock().await;
    let evaluations = db
        .read(
            &state.scope,
            &format!("decisions:{run_id}"),
            cursor.evaluation,
            1000,
        )
        .map_err(|_| ApiError::unavailable())?;
    let consumption = db
        .read(
            &state.scope,
            &format!("decision-usage:{run_id}"),
            cursor.consumption,
            1000,
        )
        .map_err(|_| ApiError::unavailable())?;
    let next_evaluation = (evaluations.len() == 1000).then(|| evaluations.last().unwrap().sequence);
    let next_consumption =
        (consumption.len() == 1000).then(|| consumption.last().unwrap().sequence);
    let records = evaluations
        .into_iter()
        .map(|event| serde_json::from_value(event.payload).map_err(|_| ApiError::unavailable()))
        .collect::<Result<Vec<_>, _>>()?;
    let consumption = consumption
        .into_iter()
        .map(|event| serde_json::from_value(event.payload).map_err(|_| ApiError::unavailable()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(DecisionHistory {
        evaluations: records,
        consumption,
        next_evaluation,
        next_consumption,
    }))
}

fn find_record<T: serde::de::DeserializeOwned>(
    db: &SqliteLedger,
    scope: &str,
    aggregate: &str,
    matches: impl Fn(&T) -> bool,
) -> Result<(Option<T>, u64), ApiError> {
    let mut sequence = 0;
    loop {
        let page = db
            .read(scope, aggregate, sequence, 1000)
            .map_err(|_| ApiError::unavailable())?;
        let full = page.len() == 1000;
        for event in page {
            sequence = event.sequence;
            let record: T =
                serde_json::from_value(event.payload).map_err(|_| ApiError::unavailable())?;
            if matches(&record) {
                return Ok((Some(record), sequence));
            }
        }
        if !full {
            return Ok((None, sequence));
        }
    }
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
    let (previous, version) =
        find_record::<DecisionConsumption>(&db, &state.scope, &aggregate, |record| {
            record.key == key
        })?;
    if let Some(previous) = previous {
        return if previous.disposition == disposition {
            Ok(())
        } else {
            Err(ApiError::conflict())
        };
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
        expected_version: version,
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
    let bytes = serde_json::to_vec(&(
        state.decisions.configuration_fingerprint(),
        purpose,
        &request,
    ))
    .map_err(|_| ApiError::bad_request())?;
    let fingerprint = vectora_engine::chat::sha256_hex(&bytes);
    let aggregate = format!("decisions:{run}");
    let find = |db: &SqliteLedger| -> Result<(Option<DecisionEvaluation>, u64), ApiError> {
        let (record, version) =
            find_record::<CachedDecision>(db, &state.scope, &aggregate, |record| {
                record.key == key
            })?;
        if let Some(record) = record {
            if record.fingerprint != fingerprint {
                return Err(ApiError::conflict());
            }
            return Ok((Some(record.evaluation), version));
        }
        Ok((None, version))
    };
    let existing = {
        let db = state.database.lock().await;
        find(&db)?
    };
    if let Some(evaluation) = existing.0 {
        return Ok(evaluation);
    }
    // A persisted wall-clock deadline bounds all decisions for this run,
    // including after a process restart. Expired runs fail closed.
    let remaining = decision_budget(state, run).await?;
    let evaluation = tokio::time::timeout(remaining, state.decisions.evaluate(purpose, request))
        .await
        .map_err(|_| ApiError::conflict())?;
    let mut db = state.database.lock().await;
    let (existing, version) = find(&db)?;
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

/// Only path-like fields are disclosed to the decision provider. All other
/// argument values are represented by their JSON type.
fn risk_arguments(arguments: &vectora_engine::chat::ToolArguments) -> Result<Value, ApiError> {
    use vectora_engine::chat::ToolArguments;
    let ToolArguments::Object { value } = arguments else {
        return Err(ApiError::bad_request());
    };
    if value.len() > 128 {
        return Err(ApiError::bad_request());
    }
    let mut result = serde_json::Map::new();
    for (key, value) in value {
        if key.len() > 128 {
            return Err(ApiError::bad_request());
        }
        let path = matches!(
            key.to_ascii_lowercase().as_str(),
            "path" | "file_path" | "destination" | "target_path"
        );
        let summary = if path {
            value
                .as_str()
                .map(|s| json!(s.chars().take(512).collect::<String>()))
        } else {
            None
        }
        .unwrap_or_else(|| {
            json!(match value {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            })
        });
        result.insert(key.clone(), summary);
    }
    Ok(Value::Object(result))
}

async fn decision_budget(state: &AppState, run: &str) -> Result<Duration, ApiError> {
    let budget_ms = state.decisions.run_timeout_ms();
    let aggregate = format!("decision-budget:{run}");
    let now = now_ms();
    let mut db = state.database.lock().await;
    let events = db
        .read(&state.scope, &aggregate, 0, 1)
        .map_err(|_| ApiError::unavailable())?;
    let deadline = if let Some(event) = events.first() {
        event.payload["deadline_ms"]
            .as_u64()
            .ok_or_else(ApiError::unavailable)?
    } else {
        let deadline = now.saturating_add(budget_ms);
        db.append(EventDraft {
            scope: state.scope.clone(),
            aggregate: aggregate.clone(),
            event_id: aggregate.clone(),
            idempotency_key: aggregate,
            event_type: "decision_budget.v1".into(),
            payload: json!({"deadline_ms":deadline}),
            expected_version: 0,
        })
        .map_err(|_| ApiError::unavailable())?;
        deadline
    };
    let ms = deadline
        .checked_sub(now)
        .filter(|ms| *ms > 0)
        .ok_or_else(ApiError::conflict)?;
    Ok(Duration::from_millis(ms.min(budget_ms)))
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
            json!({"tool":tool.name,"effect":tool.effect,"arguments":risk_arguments(&call.arguments)?}),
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
        Some(DecisionValue::Noul { probability }) if *probability >= state.decisions.positive_threshold(purpose));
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

#[cfg(test)]
mod tests {
    use super::*;
    use vectora_engine::chat::ToolArguments;

    #[test]
    fn risk_summary_keeps_paths_and_redacts_other_values() {
        let arguments = ToolArguments::from_json(
            r#"{"path":"/etc/config","token":"secret","nested":{"password":"hidden"},"count":4}"#,
        );
        let summary = risk_arguments(&arguments).unwrap();
        assert_eq!(summary["path"], "/etc/config");
        assert_eq!(summary["token"], "string");
        assert_eq!(summary["nested"], "object");
        assert_eq!(summary["count"], "number");
        assert!(!summary.to_string().contains("secret"));
        assert!(risk_arguments(&ToolArguments::from_json("invalid")).is_err());
    }
}
