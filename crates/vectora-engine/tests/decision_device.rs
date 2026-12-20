//! Opt-in checks against the operator's configured decision endpoints.
use serde_json::json;
use std::env;
use vectora_engine::decisions::{
    DecisionConfig, DecisionCoordinator, DecisionPurpose, DecisionStatus, noul_request,
};

async fn check(protocol: &str, url: String, key: String, model: Option<String>) {
    let config: DecisionConfig = serde_json::from_value(json!({
        "providers":{"device":{"remote":true,"client":{
            "protocol":protocol,"settings":{"base_url":url,"api_key":key}
        }}},
        "rules":{"goal_progress":{"provider":"device","model":model,"mode":"enforced",
            "min_confidence":0.0,"timeout_ms":180000,"allow_remote":true,
            "on_failure":"require_human"}}
    }))
    .unwrap();
    let coordinator = DecisionCoordinator::new(config).unwrap();
    let result = coordinator
        .evaluate(
            DecisionPurpose::GoalProgress,
            noul_request(
                json!({"task":"Classificar um ticket", "answer":"Cobrança"}),
                "A resposta atende ao objetivo?",
            ),
        )
        .await;
    assert_eq!(result.audit.status, DecisionStatus::EnforcedRecommendation);
    assert!(result.answers.is_some());
}

#[tokio::test]
#[ignore = "requires LAYA_BASE_URL and LAYA_API_KEY"]
async fn laya_governed_decision_on_device() {
    check(
        "laya",
        env::var("LAYA_BASE_URL").unwrap(),
        env::var("LAYA_API_KEY").unwrap(),
        env::var("LAYA_MODEL").ok(),
    )
    .await;
}

#[tokio::test]
#[ignore = "requires AI_BASE_URL, AI_API_KEY and AI_MODEL"]
async fn llama_governed_decision_on_device() {
    check(
        "llama_server",
        env::var("AI_BASE_URL").unwrap(),
        env::var("AI_API_KEY").unwrap(),
        Some(env::var("AI_MODEL").unwrap()),
    )
    .await;
}
