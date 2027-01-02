//! Governed SystemOne inference. Recommendations never grant tool permissions.
use engine_core::{Capability, ModuleDescriptor};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::chat::{
    ChatError, DecisionQuestion, DecisionQuestionKind, DecisionRequest, DecisionResponse,
    LayaClient, LayaSettings, LlamaServerClient, LlamaServerSettings,
};

/// Descritor do módulo `decisions` no registro da Engine.
///
/// `crate_name` é `None` enquanto o módulo vive na fachada
/// `vectora-engine`; muda quando o módulo mudar de crate.
/// Capacidade, operação concreta e teste de contrato:
/// - `decisions.governed-evaluation`: `DecisionCoordinator::evaluate`; teste `modes_confidence_and_privacy_are_enforced`.
/// - `decisions.shadow-evaluation`: `DecisionCoordinator::evaluate em DecisionMode de sombra`; teste `shadow_preserves_low_confidence_observations`.
/// - `decisions.request-builders`: `choice_request, score_request, noul_request`; teste `validates_choice_and_score_contracts`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "decisions",
    crate_name: None,
    capabilities: &[
        Capability::implemented("decisions.governed-evaluation", 1),
        Capability::implemented("decisions.shadow-evaluation", 1),
        Capability::implemented("decisions.request-builders", 1),
    ],
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum DecisionPurpose {
    ToolRisk,
    TaskRouting,
    SubagentRouting,
    GoalProgress,
    ContextRetention,
    EvidenceSupport,
    RetryDisposition,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionMode {
    Shadow,
    Advisory,
    Enforced,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionFailurePolicy {
    Abstain,
    RequireHuman,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "protocol", content = "settings", rename_all = "snake_case")]
pub enum DecisionClientConfig {
    Laya(LayaSettings),
    LlamaServer(LlamaServerSettings),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionProviderConfig {
    /// Explicit operator classification. Private-network endpoints may be remote.
    #[serde(default = "remote_default")]
    pub remote: bool,
    pub client: DecisionClientConfig,
}

fn default_positive_threshold() -> f64 {
    0.5
}

fn remote_default() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRule {
    pub provider: String,
    pub model: Option<String>,
    pub mode: DecisionMode,
    pub min_confidence: f64,
    #[serde(default = "default_positive_threshold")]
    pub positive_threshold: f64,
    pub timeout_ms: u64,
    #[serde(default)]
    pub allow_remote: bool,
    pub on_failure: DecisionFailurePolicy,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionConfig {
    #[serde(default = "default_run_timeout_ms")]
    pub run_timeout_ms: u64,
    pub providers: BTreeMap<String, DecisionProviderConfig>,
    pub rules: BTreeMap<DecisionPurpose, DecisionRule>,
}

fn default_run_timeout_ms() -> u64 {
    60_000
}

impl Default for DecisionConfig {
    fn default() -> Self {
        Self {
            run_timeout_ms: default_run_timeout_ms(),
            providers: BTreeMap::new(),
            rules: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Error)]
pub enum DecisionConfigError {
    #[error("invalid decision configuration")]
    Invalid,
    #[error("invalid decision provider configuration")]
    Provider,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionValue {
    Choice {
        choice: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: f64,
        confidence: f64,
        probabilities: Vec<f64>,
    },
    Noul {
        probability: f64,
    },
}

impl DecisionValue {
    pub fn confidence(&self) -> f64 {
        match self {
            Self::Choice { confidence, .. } | Self::Score { confidence, .. } => *confidence,
            Self::Noul { probability } => probability.max(1.0 - probability),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    Observed,
    Recommended,
    EnforcedRecommendation,
    LowConfidence,
    RemoteDenied,
    Timeout,
    ProviderError,
    InvalidResponse,
    InvalidRequest,
    NotConfigured,
}

/// Safe to persist. Contains no state, prompt, credentials or raw provider response.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct DecisionAudit {
    pub purpose: DecisionPurpose,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub mode: Option<DecisionMode>,
    pub status: DecisionStatus,
    pub confidence: Option<f64>,
    pub elapsed_ms: u64,
    pub require_human: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct DecisionEvaluation {
    pub audit: DecisionAudit,
    /// Absent for shadow, failures and low confidence.
    pub answers: Option<BTreeMap<String, DecisionValue>>,
    /// Validated shadow predictions for evaluation only. Consumers must never apply them.
    #[serde(default)]
    pub observed_answers: Option<BTreeMap<String, DecisionValue>>,
}

#[async_trait]
pub trait DecisionBackend: Send + Sync {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ChatError>;
}

#[async_trait]
impl DecisionBackend for LayaClient {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ChatError> {
        LayaClient::decide(self, request).await
    }
}

#[async_trait]
impl DecisionBackend for LlamaServerClient {
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ChatError> {
        LlamaServerClient::decide(self, request).await
    }
}

pub struct DecisionProvider {
    pub backend: Box<dyn DecisionBackend>,
    pub remote: bool,
}

pub struct DecisionCoordinator {
    providers: BTreeMap<String, DecisionProvider>,
    rules: BTreeMap<DecisionPurpose, DecisionRule>,
    configuration_fingerprint: String,
    run_timeout_ms: u64,
}

impl DecisionCoordinator {
    pub fn new(config: DecisionConfig) -> Result<Self, DecisionConfigError> {
        if config.run_timeout_ms == 0 || config.run_timeout_ms > 1_800_000 {
            return Err(DecisionConfigError::Invalid);
        }
        let run_timeout_ms = config.run_timeout_ms;
        // Only the digest is retained; credentials never enter the audit.
        let fingerprint = crate::chat::sha256_hex(
            &serde_json::to_vec(&config).map_err(|_| DecisionConfigError::Invalid)?,
        );
        let mut providers = BTreeMap::new();
        for (name, provider) in config.providers {
            let backend: Box<dyn DecisionBackend> = match provider.client {
                DecisionClientConfig::Laya(settings) => {
                    Box::new(LayaClient::new(settings).map_err(|_| DecisionConfigError::Provider)?)
                }
                DecisionClientConfig::LlamaServer(settings) => Box::new(
                    LlamaServerClient::new(settings).map_err(|_| DecisionConfigError::Provider)?,
                ),
            };
            providers.insert(
                name,
                DecisionProvider {
                    backend,
                    remote: provider.remote,
                },
            );
        }
        let mut coordinator = Self::with_backends(providers, config.rules)?;
        coordinator.configuration_fingerprint = fingerprint;
        coordinator.run_timeout_ms = run_timeout_ms;
        Ok(coordinator)
    }

    pub fn with_backends(
        providers: BTreeMap<String, DecisionProvider>,
        rules: BTreeMap<DecisionPurpose, DecisionRule>,
    ) -> Result<Self, DecisionConfigError> {
        if providers.keys().any(|name| name.trim().is_empty())
            || rules.values().any(|r| {
                !providers.contains_key(&r.provider)
                    || !r.positive_threshold.is_finite()
                    || !(0.0..=1.0).contains(&r.positive_threshold)
                    || !r.min_confidence.is_finite()
                    || !(0.0..=1.0).contains(&r.min_confidence)
                    || r.timeout_ms == 0
                    || r.timeout_ms > 1_800_000
                    || r.model.as_ref().is_some_and(|m| m.trim().is_empty())
            })
        {
            return Err(DecisionConfigError::Invalid);
        }
        // Custom backends have no serializable configuration. Invalidate their
        // cached decisions on each coordinator construction.
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| DecisionConfigError::Invalid)?
            .as_nanos();
        let configuration_fingerprint = crate::chat::sha256_hex(
            &serde_json::to_vec(&(std::process::id(), nonce, &rules))
                .map_err(|_| DecisionConfigError::Invalid)?,
        );
        Ok(Self {
            providers,
            rules,
            configuration_fingerprint,
            run_timeout_ms: default_run_timeout_ms(),
        })
    }

    pub fn run_timeout_ms(&self) -> u64 {
        self.run_timeout_ms
    }

    /// Changes whenever the provider configuration or any rule changes.
    pub fn configuration_fingerprint(&self) -> &str {
        &self.configuration_fingerprint
    }

    pub fn positive_threshold(&self, purpose: DecisionPurpose) -> f64 {
        self.rules
            .get(&purpose)
            .map_or(0.5, |rule| rule.positive_threshold)
    }

    pub fn configured(&self, purpose: DecisionPurpose) -> bool {
        self.rules.contains_key(&purpose)
    }

    /// The caller supplies only state authorized for the selected destination.
    /// Cancellation drops the in-flight future; remote execution may continue.
    pub async fn evaluate(
        &self,
        purpose: DecisionPurpose,
        mut request: DecisionRequest,
    ) -> DecisionEvaluation {
        let started = Instant::now();
        let rule = self.rules.get(&purpose);
        let mut audit = DecisionAudit {
            purpose,
            provider: rule.map(|r| r.provider.clone()),
            model: rule.and_then(|r| r.model.clone()),
            mode: rule.map(|r| r.mode),
            status: DecisionStatus::NotConfigured,
            confidence: None,
            elapsed_ms: 0,
            require_human: false,
        };
        let Some(rule) = rule else {
            return DecisionEvaluation {
                audit,
                answers: None,
                observed_answers: None,
            };
        };
        let provider = &self.providers[&rule.provider];
        let mut answers = None;
        let mut observed_answers = None;
        if provider.remote && !rule.allow_remote {
            audit.status = DecisionStatus::RemoteDenied;
        } else if request.validate().is_err() {
            audit.status = DecisionStatus::InvalidRequest;
        } else {
            request.model = rule.model.clone();
            let questions = request.questions.clone();
            match tokio::time::timeout(
                Duration::from_millis(rule.timeout_ms),
                provider.backend.decide(request),
            )
            .await
            {
                Err(_) => audit.status = DecisionStatus::Timeout,
                Ok(Err(error)) => {
                    audit.status = match error {
                        ChatError::Timeout => DecisionStatus::Timeout,
                        ChatError::InvalidRequest(_) => DecisionStatus::InvalidRequest,
                        ChatError::InvalidResponse
                        | ChatError::Protocol(_)
                        | ChatError::ResponseTooLarge => DecisionStatus::InvalidResponse,
                        _ => DecisionStatus::ProviderError,
                    }
                }
                Ok(Ok(response)) => match typed_answers(&questions, response) {
                    None => audit.status = DecisionStatus::InvalidResponse,
                    Some(values) => {
                        let confidence = values
                            .values()
                            .map(DecisionValue::confidence)
                            .reduce(f64::min);
                        audit.confidence = confidence;
                        if confidence.is_none_or(|c| c < rule.min_confidence) {
                            audit.status = DecisionStatus::LowConfidence;
                            if rule.mode == DecisionMode::Shadow {
                                observed_answers = Some(values);
                            }
                        } else {
                            audit.status = match rule.mode {
                                DecisionMode::Shadow => DecisionStatus::Observed,
                                DecisionMode::Advisory => DecisionStatus::Recommended,
                                DecisionMode::Enforced => DecisionStatus::EnforcedRecommendation,
                            };
                            if rule.mode == DecisionMode::Shadow {
                                observed_answers = Some(values);
                            } else {
                                answers = Some(values);
                            }
                        }
                    }
                },
            }
        }
        audit.elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        audit.require_human = matches!(
            audit.status,
            DecisionStatus::LowConfidence
                | DecisionStatus::RemoteDenied
                | DecisionStatus::Timeout
                | DecisionStatus::ProviderError
                | DecisionStatus::InvalidResponse
                | DecisionStatus::InvalidRequest
        ) && rule.on_failure == DecisionFailurePolicy::RequireHuman
            && rule.mode != DecisionMode::Shadow;
        DecisionEvaluation {
            audit,
            answers,
            observed_answers,
        }
    }
}

fn typed_answers(
    questions: &BTreeMap<String, DecisionQuestion>,
    response: DecisionResponse,
) -> Option<BTreeMap<String, DecisionValue>> {
    if questions.is_empty() || response.answers.len() != questions.len() {
        return None;
    }
    let mut result = BTreeMap::new();
    for (id, question) in questions {
        let value = response.answers.get(id)?;
        if !crate::chat::decision_answer_matches(question, value) {
            return None;
        }
        fn field<T: serde::de::DeserializeOwned>(value: &Value, key: &str) -> Option<T> {
            serde_json::from_value(value.get(key)?.clone()).ok()
        }
        let answer = match question.kind {
            DecisionQuestionKind::Choice => DecisionValue::Choice {
                choice: field(value, "choice")?,
                confidence: field(value, "confidence")?,
                probabilities: field(value, "probabilities")?,
            },
            DecisionQuestionKind::Score => DecisionValue::Score {
                score: field(value, "score")?,
                confidence: field(value, "confidence")?,
                probabilities: field(value, "probabilities")?,
            },
            DecisionQuestionKind::Noul => DecisionValue::Noul {
                probability: field(value, "noul")?,
            },
        };
        result.insert(id.clone(), answer);
    }
    Some(result)
}

/// Construct a constrained choice. The host supplies the valid alternatives.
pub fn choice_request(
    state: Value,
    question: &str,
    choices: BTreeMap<String, Value>,
) -> DecisionRequest {
    DecisionRequest {
        model: None,
        state,
        questions: BTreeMap::from([(
            "decision".into(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Choice,
                instructions: Some(Value::String(question.into())),
                criteria: Some(serde_json::to_value(choices).expect("JSON values serialize")),
            },
        )]),
    }
}

pub fn score_request(state: Value, question: &str, levels: Vec<Value>) -> DecisionRequest {
    DecisionRequest {
        model: None,
        state,
        questions: BTreeMap::from([(
            "decision".into(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Score,
                instructions: Some(Value::String(question.into())),
                criteria: Some(Value::Array(levels)),
            },
        )]),
    }
}

pub fn noul_request(state: Value, question: &str) -> DecisionRequest {
    DecisionRequest {
        model: None,
        state,
        questions: BTreeMap::from([(
            "decision".into(),
            DecisionQuestion {
                kind: DecisionQuestionKind::Noul,
                instructions: Some(Value::String(question.into())),
                criteria: None,
            },
        )]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Backend {
        calls: Arc<AtomicUsize>,
        delay: Duration,
        answer: Value,
    }

    #[async_trait]
    impl DecisionBackend for Backend {
        async fn decide(&self, _: DecisionRequest) -> Result<DecisionResponse, ChatError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            Ok(DecisionResponse {
                answers: BTreeMap::from([("decision".into(), self.answer.clone())]),
                usage: None,
            })
        }
    }

    fn coordinator(
        mode: DecisionMode,
        remote: bool,
        allow_remote: bool,
        delay: u64,
        answer: Value,
    ) -> (DecisionCoordinator, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let providers = BTreeMap::from([(
            "test".into(),
            DecisionProvider {
                backend: Box::new(Backend {
                    calls: calls.clone(),
                    delay: Duration::from_millis(delay),
                    answer,
                }),
                remote,
            },
        )]);
        let rules = BTreeMap::from([(
            DecisionPurpose::ToolRisk,
            DecisionRule {
                provider: "test".into(),
                model: None,
                mode,
                min_confidence: 0.7,
                positive_threshold: 0.5,
                timeout_ms: 20,
                allow_remote,
                on_failure: DecisionFailurePolicy::RequireHuman,
            },
        )]);
        (
            DecisionCoordinator::with_backends(providers, rules).unwrap(),
            calls,
        )
    }

    #[tokio::test]
    async fn modes_confidence_and_privacy_are_enforced() {
        for (mode, status, has_answers) in [
            (DecisionMode::Shadow, DecisionStatus::Observed, false),
            (DecisionMode::Advisory, DecisionStatus::Recommended, true),
            (
                DecisionMode::Enforced,
                DecisionStatus::EnforcedRecommendation,
                true,
            ),
        ] {
            let (c, _) = coordinator(mode, false, false, 0, json!({"noul":0.95}));
            let result = c
                .evaluate(
                    DecisionPurpose::ToolRisk,
                    noul_request(json!("private"), "safe?"),
                )
                .await;
            assert_eq!(result.audit.status, status);
            assert_eq!(result.answers.is_some(), has_answers);
            assert_eq!(
                result.observed_answers.is_some(),
                mode == DecisionMode::Shadow
            );
            assert!(!serde_json::to_string(&result).unwrap().contains("private"));
        }
        let (c, calls) = coordinator(DecisionMode::Enforced, true, false, 0, json!({"noul":0.95}));
        let r = c
            .evaluate(
                DecisionPurpose::ToolRisk,
                noul_request(json!(null), "safe?"),
            )
            .await;
        assert_eq!(r.audit.status, DecisionStatus::RemoteDenied);
        assert!(r.audit.require_human);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn shadow_preserves_low_confidence_observations() {
        let (coordinator, _) =
            coordinator(DecisionMode::Shadow, false, false, 0, json!({"noul":0.5}));
        let result = coordinator
            .evaluate(
                DecisionPurpose::ToolRisk,
                noul_request(json!(null), "safe?"),
            )
            .await;
        assert_eq!(result.audit.status, DecisionStatus::LowConfidence);
        assert!(result.answers.is_none());
        assert!(result.observed_answers.is_some());
        assert!(!result.audit.require_human);
    }

    #[tokio::test]
    async fn rejects_invalid_low_confidence_and_timeout() {
        for (answer, delay, status) in [
            (json!({"noul": 1.5}), 0, DecisionStatus::InvalidResponse),
            (json!({"noul": 0.5}), 0, DecisionStatus::LowConfidence),
            (json!({"noul": 0.9}), 100, DecisionStatus::Timeout),
        ] {
            let (c, _) = coordinator(DecisionMode::Enforced, false, false, delay, answer);
            let r = c
                .evaluate(
                    DecisionPurpose::ToolRisk,
                    noul_request(json!(null), "safe?"),
                )
                .await;
            assert_eq!(r.audit.status, status);
            assert!(r.audit.require_human && r.answers.is_none());
        }
    }

    #[tokio::test]
    async fn validates_before_contacting_provider_and_supports_absent_rules() {
        let (c, calls) = coordinator(DecisionMode::Enforced, false, false, 0, json!({"noul":0.9}));
        let mut request = noul_request(json!(null), "safe?");
        request.questions.clear();
        let r = c.evaluate(DecisionPurpose::ToolRisk, request.clone()).await;
        assert_eq!(r.audit.status, DecisionStatus::InvalidRequest);
        assert!(r.audit.require_human);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let r = c.evaluate(DecisionPurpose::GoalProgress, request).await;
        assert_eq!(r.audit.status, DecisionStatus::NotConfigured);
    }

    #[tokio::test]
    async fn cancellation_drops_in_flight_evaluation() {
        let (coordinator, calls) = coordinator(
            DecisionMode::Enforced,
            false,
            false,
            1000,
            json!({"noul":0.9}),
        );
        let result = tokio::time::timeout(
            Duration::from_millis(2),
            coordinator.evaluate(
                DecisionPurpose::ToolRisk,
                noul_request(json!(null), "safe?"),
            ),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn configuration_fingerprint_changes_with_policy() {
        let first = DecisionCoordinator::new(DecisionConfig::default()).unwrap();
        let second = DecisionCoordinator::new(DecisionConfig {
            run_timeout_ms: 1000,
            ..DecisionConfig::default()
        })
        .unwrap();
        assert_ne!(
            first.configuration_fingerprint(),
            second.configuration_fingerprint()
        );
        assert!(
            DecisionCoordinator::new(DecisionConfig {
                run_timeout_ms: 0,
                ..DecisionConfig::default()
            })
            .is_err()
        );
    }

    #[test]
    fn rejects_invalid_configuration() {
        let rule = DecisionRule {
            provider: "missing".into(),
            model: None,
            mode: DecisionMode::Enforced,
            min_confidence: 0.7,
            positive_threshold: 0.5,
            timeout_ms: 1000,
            allow_remote: false,
            on_failure: DecisionFailurePolicy::RequireHuman,
        };
        assert!(
            DecisionCoordinator::with_backends(
                BTreeMap::new(),
                BTreeMap::from([(DecisionPurpose::ToolRisk, rule)])
            )
            .is_err()
        );
    }

    #[test]
    fn validates_choice_and_score_contracts() {
        let choice = choice_request(
            json!("x"),
            "route",
            BTreeMap::from([("a".into(), json!(null)), ("b".into(), json!(null))]),
        );
        let response = |answer| DecisionResponse {
            answers: BTreeMap::from([("decision".into(), answer)]),
            usage: None,
        };
        assert!(
            typed_answers(
                &choice.questions,
                response(json!({"choice":"a","confidence":0.9,"probabilities":{"a":0.9,"b":0.1}}))
            )
            .is_some()
        );
        assert!(
            typed_answers(
                &choice.questions,
                response(
                    json!({"choice":"other","confidence":0.9,"probabilities":{"a":0.9,"b":0.1}})
                )
            )
            .is_none()
        );
        let score = score_request(json!(null), "risk", vec![json!("low"), json!("high")]);
        assert!(typed_answers(&score.questions, response(json!({"score":1,"confidence":0.9,"probabilities":[0.1,0.9],"legend":["low","high"]}))).is_some());
        assert!(typed_answers(&score.questions, response(json!({"score":1,"confidence":0.9,"probabilities":[0.8,0.9],"legend":["low","high"]}))).is_none());
    }
}
