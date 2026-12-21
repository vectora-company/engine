//! Execute reserved children using the same admission and policy path as ordinary runs.
use super::*;
use vectora_engine::{
    chat::{Message, MessageRole},
    delegation::{DelegationStatus, child_run_id},
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/runs/{run_id}/delegation/{child}/execute",
            post(execute),
        )
        .route(
            "/v1/runs/{run_id}/delegation/{child}/reconcile",
            post(reconcile),
        )
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct DelegationBinding {
    pub root: String,
    pub child: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecuteChild {
    prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconcileChild {
    success: bool,
    result: Value,
    cost: u64,
    evidence: String,
}

/// The authenticated host confirms external effects before releasing a reservation.
async fn reconcile(
    State(state): State<AppState>,
    AxumPath((root, child)): AxumPath<(String, String)>,
    Json(input): Json<ReconcileChild>,
) -> Result<impl IntoResponse, ApiError> {
    if input.evidence.trim().is_empty() || input.evidence.len() > 4096 {
        return Err(ApiError::bad_request());
    }
    let lock = run_lock(&state, &root).await;
    let _guard = lock.lock().await;
    let id = child_run_id(&root, &child);
    let run = state
        .runs
        .lock()
        .await
        .load_latest(&id)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if !matches!(
        run.lifecycle.status,
        RunStatus::RecoveryRequired | RunStatus::Cancelled
    ) {
        return Err(ApiError::conflict());
    }
    let mut store = state.delegations.lock().await;
    let checkpoint = store
        .load(&root)
        .map_err(delegation_error)?
        .ok_or_else(ApiError::not_found)?;
    let node = checkpoint
        .tree
        .node(&child)
        .ok_or_else(ApiError::not_found)?;
    let operation = match node.status {
        DelegationStatus::Running => DelegationOperation::FinishWithCost {
            child: child.clone(),
            success: input.success,
            cost: input.cost,
            result: json!({"run_id":id,"result":input.result,"evidence":input.evidence}),
        },
        DelegationStatus::Cancelled => DelegationOperation::SettleCancelled {
            child: child.clone(),
            cost: input.cost,
        },
        _ => return Err(ApiError::conflict()),
    };
    let key = child_run_id(&root, &child);
    let (checkpoint, _, _) = store
        .apply(
            &root,
            &format!("system:reconcile:{key}"),
            checkpoint.sequence,
            operation,
        )
        .map_err(delegation_error)?;
    Ok(Json(json!(checkpoint)))
}

async fn execute(
    State(state): State<AppState>,
    AxumPath((root, child)): AxumPath<(String, String)>,
    Json(input): Json<ExecuteChild>,
) -> Result<impl IntoResponse, ApiError> {
    if input.prompt.trim().is_empty() || input.prompt.len() > 128 * 1024 || child == root {
        return Err(ApiError::bad_request());
    }
    let lock = run_lock(&state, &root).await;
    let _guard = lock.lock().await;
    let parent = state
        .runs
        .lock()
        .await
        .load_latest(&root)
        .map_err(|_| ApiError::unavailable())?
        .ok_or_else(ApiError::not_found)?;
    if !matches!(
        parent.lifecycle.status,
        RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingProvider
            | RunStatus::ToolRunning
    ) {
        return Err(ApiError::conflict());
    }
    let reservation = {
        let mut store = state.delegations.lock().await;
        let checkpoint = store
            .load(&root)
            .map_err(delegation_error)?
            .ok_or_else(ApiError::not_found)?;
        let node = checkpoint
            .tree
            .node(&child)
            .ok_or_else(ApiError::not_found)?
            .clone();
        match node.status {
            DelegationStatus::Pending => {
                let (checkpoint, _, fresh) = store
                    .apply(
                        &root,
                        &format!("system:execute:{child}"),
                        checkpoint.sequence,
                        DelegationOperation::Start {
                            child: child.clone(),
                        },
                    )
                    .map_err(delegation_error)?;
                if !fresh {
                    return Err(ApiError::conflict());
                }
                checkpoint
                    .tree
                    .node(&child)
                    .ok_or_else(ApiError::unavailable)?
                    .clone()
            }
            DelegationStatus::Running => node,
            _ => return Err(ApiError::conflict()),
        }
    };
    let parent_id = reservation
        .parent
        .as_deref()
        .ok_or_else(ApiError::bad_request)?;
    let parent = if parent_id == root {
        parent
    } else {
        let id = child_run_id(&root, parent_id);
        state
            .runs
            .lock()
            .await
            .load_latest(&id)
            .map_err(|_| ApiError::unavailable())?
            .ok_or_else(ApiError::not_found)?
    };
    if !matches!(
        parent.lifecycle.status,
        RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingProvider
            | RunStatus::ToolRunning
    ) {
        return Err(ApiError::conflict());
    }
    let metadata = load_run_request_value(&state, &parent.lifecycle.identity).await?;
    let original: ChatRequest =
        serde_json::from_value(metadata["request"].clone()).map_err(|_| ApiError::unavailable())?;
    let contracts: Vec<ToolContract> =
        serde_json::from_value(metadata["tools"].clone()).map_err(|_| ApiError::unavailable())?;
    let tools: Vec<_> = contracts
        .into_iter()
        .filter(|t| reservation.tools.contains(&t.name))
        .collect();
    if tools.len() != reservation.tools.len() {
        return Err(ApiError::conflict());
    }
    let id = child_run_id(&root, &child);
    let mut identity = parent.lifecycle.identity.clone();
    identity.run_id = id.clone();
    identity.idempotency_key = id.clone();
    identity.turn_id = id.clone();
    identity
        .capabilities
        .retain(|cap| tools.iter().any(|t| &t.required_capability == cap));
    let mut request = original.clone();
    // Keep trusted system instructions and pass the parent transcript as user data.
    request.messages.retain(|m| m.role == MessageRole::System);
    let context =
        serde_json::to_string(&metadata["transcript"]).map_err(|_| ApiError::unavailable())?;
    request.messages.push(Message::text(
        MessageRole::User,
        format!(
            "Contexto da execução pai:\n{context}\n\nTarefa delegada:\n{}",
            input.prompt
        ),
    ));
    request.tools.clear();
    let budget = reservation.budget.min(u32::MAX as u64) as u32;
    request.options.max_tokens = Some(request.options.max_tokens.unwrap_or(budget).min(budget));
    let policy: RunPolicyInput =
        serde_json::from_value(metadata["policy"].clone()).map_err(|_| ApiError::unavailable())?;
    let provider = identity
        .provider
        .clone()
        .ok_or_else(ApiError::unavailable)?;
    let model = identity.model.clone().ok_or_else(ApiError::unavailable)?;
    let input = CreateRunRequest {
        identity,
        request,
        provider,
        model,
        tools,
        policy: Some(policy),
        context: None,
        route_with_decision: state
            .decisions
            .configured(vectora_engine::decisions::DecisionPurpose::SubagentRouting),
        routing_purpose: Some(vectora_engine::decisions::DecisionPurpose::SubagentRouting),
        delegation: Some(DelegationBinding {
            root: root.clone(),
            child: child.clone(),
        }),
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        "idempotency-key",
        id.parse().map_err(|_| ApiError::bad_request())?,
    );
    // Admission is idempotent. A different prompt for an existing child conflicts.
    create_run(State(state.clone()), headers, Json(input)).await?;
    drop(_guard);
    monitor(state, root.clone(), child.clone(), id.clone());
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"run_id": id, "parent_run_id": root, "child": child})),
    ))
}

fn monitor(state: AppState, root: String, child: String, id: String) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let node = {
                let store = state.delegations.lock().await;
                match store.load(&root) {
                    Ok(Some(checkpoint)) => checkpoint
                        .tree
                        .node(&child)
                        .map(|n| (n.status, checkpoint.sequence)),
                    _ => None,
                }
            };
            let Some((status, _)) = node else { return };
            if status == DelegationStatus::Cancelled {
                let _ = cancel_run(State(state.clone()), AxumPath(id.clone())).await;
                return;
            }
            if status != DelegationStatus::Running {
                return;
            }
            let run = match state.runs.lock().await.load_latest(&id) {
                Ok(Some(run)) => run,
                _ => return,
            };
            let status = run.lifecycle.status;
            if !matches!(
                status,
                RunStatus::Completed
                    | RunStatus::Degraded
                    | RunStatus::Failed
                    | RunStatus::Cancelled
            ) {
                // RecoveryRequired is uncertain and must be reconciled explicitly.
                if status == RunStatus::RecoveryRequired {
                    return;
                }
                continue;
            }
            let completion = load_run_request_value(&state, &run.lifecycle.identity)
                .await
                .ok()
                .map(|metadata| metadata["pending_completion"].clone())
                .unwrap_or(Value::Null);
            let mut store = state.delegations.lock().await;
            let Ok(Some(checkpoint)) = store.load(&root) else {
                return;
            };
            if !checkpoint
                .tree
                .node(&child)
                .is_some_and(|n| n.status == DelegationStatus::Running)
            {
                return;
            }
            let Some(node) = checkpoint.tree.node(&child) else {
                return;
            };
            let cost = node
                .budget
                .saturating_sub(checkpoint.tree.remaining(&child).unwrap_or(0));
            let _ = store.apply(
                &root,
                &format!("system:finish:{child}"),
                checkpoint.sequence,
                DelegationOperation::FinishWithCost {
                    child: child.clone(),
                    success: status == RunStatus::Completed,
                    cost,
                    result: json!({"run_id":id,"status":status,
                        "content":completion.get("content"),
                        "usage":completion.get("usage")}),
                },
            );
            return;
        }
    });
}
