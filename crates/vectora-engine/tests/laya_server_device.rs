use std::{collections::BTreeMap, env};

use serde_json::json;
use vectora_engine::chat::{
    ChatError, DecisionQuestion, DecisionQuestionKind, DecisionRequest, LayaClient, LayaSettings,
};

fn configured_client(api_key: Option<String>) -> LayaClient {
    let settings = LayaSettings {
        base_url: env::var("LAYA_BASE_URL").expect("LAYA_BASE_URL must be loaded from .env"),
        api_key,
        headers: Default::default(),
        connect_timeout_ms: 10_000,
        read_timeout_ms: 60_000,
        total_timeout_ms: 300_000,
        max_response_bytes: 16 * 1024 * 1024,
        max_request_bytes: 2 * 1024 * 1024,
    };
    LayaClient::new(settings).expect("Laya settings should be valid")
}

fn api_key() -> String {
    env::var("LAYA_API_KEY").expect("LAYA_API_KEY must be loaded from .env")
}

fn decision_request() -> DecisionRequest {
    let questions = BTreeMap::from([
        (
            "route".to_owned(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Choice,
                instructions: Some(json!("Classifique o assunto principal do ticket.")),
                criteria: Some(json!({
                    "billing": "cobrança, pagamento ou fatura",
                    "shipping": "entrega, envio ou rastreamento"
                })),
            },
        ),
        (
            "urgency".to_owned(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Score,
                instructions: Some(json!("Avalie a urgência do ticket.")),
                criteria: Some(json!(["low", "medium", "high"])),
            },
        ),
        (
            "needs_human".to_owned(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Noul,
                instructions: Some(json!("O ticket precisa de atendimento humano?")),
                criteria: None,
            },
        ),
    ]);

    DecisionRequest {
        // The native Termux server has one loaded model and routes without a selector.
        model: None,
        state: json!({
            "ticket": "O cliente relata uma cobrança duplicada na fatura e pede ajuda."
        }),
        questions,
    }
}

#[tokio::test]
#[ignore = "requires the configured remote Laya Server"]
async fn checks_laya_server_health() {
    let client = configured_client(Some(api_key()));

    let health = client
        .health()
        .await
        .expect("Laya health check should succeed");

    assert_eq!(health.status, "ok");
    assert_eq!(health.model_ready, Some(true));
}

#[tokio::test]
#[ignore = "requires the configured remote Laya Server and uses device inference"]
async fn returns_choice_score_and_noul_decisions() {
    let client = configured_client(Some(api_key()));
    let response = client
        .decide(decision_request())
        .await
        .expect("System One decision should succeed");

    let route = &response.answers["route"];
    assert!(matches!(
        route["choice"].as_str(),
        Some("billing" | "shipping")
    ));
    assert!(
        route["confidence"]
            .as_f64()
            .is_some_and(|value| (0.0..=1.0).contains(&value))
    );

    let urgency = &response.answers["urgency"];
    assert!(
        urgency["score"]
            .as_f64()
            .is_some_and(|value| (0.0..=2.0).contains(&value))
    );

    let needs_human = &response.answers["needs_human"];
    assert!(needs_human["value"].is_boolean());
    assert!(
        needs_human["probability"]
            .as_f64()
            .is_some_and(|value| (0.0..=1.0).contains(&value))
    );
    assert!(needs_human["noul"].as_f64().is_some());
}

#[tokio::test]
#[ignore = "requires the configured remote Laya Server"]
async fn rejects_decision_with_invalid_api_key() {
    let client = configured_client(Some("invalid-integration-test-key".to_owned()));

    assert!(matches!(
        client.decide(decision_request()).await,
        Err(ChatError::Authentication)
    ));
}
