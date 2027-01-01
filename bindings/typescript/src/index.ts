import { Buffer } from "node:buffer";

export type JsonValue =
  null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue };

interface OpenAiCompatibleCommonSettings {
  api_key?: string;
  headers?: Record<string, string>;
  connect_timeout_ms?: number;
  read_timeout_ms?: number;
  total_timeout_ms?: number;
  retry_connect_attempts?: number;
  max_response_bytes?: number;
  max_event_bytes?: number;
  media_context?: MediaExecutionContext;
}

export type OpenAiCompatibleSettings = OpenAiCompatibleCommonSettings &
  (
    | {
        profile: "openai";
        /** Defaults to OpenAI's Chat Completions endpoint when omitted. */
        base_url?: string;
        api_key: string;
      }
    | {
        profile: "openrouter";
        /** Defaults to OpenRouter's endpoint when omitted. */
        base_url?: string;
        api_key: string;
        /** Optional OpenRouter attribution metadata. */
        app_url?: string;
        app_title?: string;
      }
    | { profile?: never; base_url: string }
  );

/** Settings for the llama.cpp v1.0.0 `llama-server` HTTP profile. */
export type LlamaServerSettings = OpenAiCompatibleCommonSettings & {
  base_url: string;
  max_media_bytes?: number;
};

/** Settings for the standalone Laya `laya-serve` decision API. */
export interface LayaSettings {
  base_url: string;
  api_key?: string;
  headers?: Record<string, string>;
  connect_timeout_ms?: number;
  read_timeout_ms?: number;
  total_timeout_ms?: number;
  max_response_bytes?: number;
  max_request_bytes?: number;
}

export type SpeechFormat = "wav" | "pcm16" | "pcm_f32";
export interface SpeechRequest {
  model: string;
  input: string;
  voice?: string;
  format?: SpeechFormat;
  instructions?: string;
  speed?: number;
}
export interface NativeSpeechRequest {
  request: SpeechRequest;
  lang?: string;
  seed?: number;
  top_k?: number;
  top_p?: number;
  temperature?: number;
  repeat_penalty?: number;
  n_predict?: number;
}
export interface EphemeralNativeSpeechRequest {
  request: NativeSpeechRequest;
  speaker_ref_b64?: string;
}
export interface SpeechResponse {
  audio: Uint8Array;
  content_type: string;
  format: SpeechFormat;
  sample_rate_hz?: number;
}
export interface SpeechStreamInfo {
  content_type: string;
  format: SpeechFormat;
  sample_rate_hz?: number;
}
export interface RealtimeSessionRequest {
  model: string;
  intent?: "transcription" | "conversation";
  input_sample_rate_hz?: number;
}
export interface RealtimeEvent {
  type: string;
  [key: string]: JsonValue | undefined;
}

export type DecisionQuestionKind = "choice" | "score" | "noul";
export interface DecisionQuestion {
  type: DecisionQuestionKind;
  instructions?: JsonValue;
  criteria?: JsonValue;
}
export interface DecisionRequest {
  /** Optional SystemOne selector; required by adapters that need model discovery. */
  model?: string;
  state: JsonValue;
  questions: Record<string, DecisionQuestion>;
}
/** Ephemeral media is isolated from the serializable decision request. */
export interface EphemeralDecisionRequest {
  request: DecisionRequest;
  files?: string[];
  images?: string[];
}
export interface DecisionResponse {
  answers: Record<string, JsonValue>;
  usage?: { input_tokens?: number; output_tokens?: number };
}

export interface LlamaServerArchitecture {
  input_modalities?: string[];
  output_modalities?: string[];
  [key: string]: JsonValue | undefined;
}

export interface LlamaServerModel {
  id: string;
  architecture?: LlamaServerArchitecture;
  created?: number;
  owned_by?: string;
  meta?: JsonValue;
  [key: string]: JsonValue | LlamaServerArchitecture | undefined;
}

export interface LlamaServerModelList {
  object?: string;
  data: LlamaServerModel[];
  [key: string]: JsonValue | LlamaServerModel[] | undefined;
}

export interface LlamaServerModelMediaCapabilities {
  provider: string;
  model: string;
  capabilities: {
    vision?: "supported" | "unsupported" | "unknown" | null;
    pdf?: "supported" | "unsupported" | "unknown" | null;
    audio_input?: "supported" | "unsupported" | "unknown" | null;
    video_input?: "supported" | "unsupported" | "unknown" | null;
    tool_result_images?: "supported" | "unsupported" | "unknown" | null;
  };
}

export interface LlamaServerHealth {
  status: string;
}

export interface LayaHealth {
  status: string;
}

export interface NativeChatSettings {
  provider: "anthropic" | "google" | "cohere" | "ollama" | "openai_responses";
  base_url?: string;
  api_key?: string;
  headers?: Record<string, string>;
  connect_timeout_ms?: number;
  read_timeout_ms?: number;
  total_timeout_ms?: number;
  media_context?: MediaExecutionContext;
}

export type FallbackClientSettings =
  | {
      protocol: "open_ai_compatible";
      settings: Omit<OpenAiCompatibleSettings, "media_context">;
    }
  | { protocol: "native"; settings: Omit<NativeChatSettings, "media_context"> };

export interface FallbackCandidateSettings {
  model_id: string;
  client: FallbackClientSettings;
}

export interface FallbackChatSettings {
  /** Caller-ordered candidates; include only configured and eligible providers. */
  candidates: FallbackCandidateSettings[];
  /** Default media assets for this call; explicit context takes precedence. */
  media_context?: MediaExecutionContext;
}

/** Ephemeral assets keyed by the consumer's opaque asset IDs. */
export interface ProviderMediaLimits {
  provider: string;
  model: string;
  limits: {
    image_bytes?: number;
    audio_bytes?: number;
    video_bytes?: number;
    document_bytes?: number;
    file_bytes?: number;
  };
}

export interface MediaExecutionContext {
  assets: Record<string, Uint8Array>;
  max_media_bytes?: number;
  /** Maximum raw media bytes materialized for one request. */
  max_total_media_bytes?: number;
  /** Maximum number of media assets materialized for one request. */
  max_media_parts?: number;
  provider_limits?: ProviderMediaLimits[];
  gateway_metadata?: LlamaServerModelMediaCapabilities[];
}

export interface PreparedContent {
  parts: JsonValue[];
  decisions: MediaDecision[];
}

export interface ChatRequest {
  contract_version: number;
  model: string;
  messages: JsonValue[];
  options?: JsonValue;
  tools?: ToolDefinition[];
  extensions?: Record<string, JsonValue>;
}

/** Request envelope for transient provider sends; never put in persisted chat history. */
export interface EphemeralChatRequest {
  contract_version: 1;
  request: ChatRequest;
}

export interface ToolDefinition {
  name: string;
  description?: string;
  parameters: JsonValue;
}

export interface ChatEvent {
  contract_version: number;
  type:
    | "text_delta"
    | "reasoning_delta"
    | "tool_call_delta"
    | "model_switched"
    | "media_routed"
    | "usage"
    | "completed";
  [key: string]: JsonValue;
}

export interface MediaDecision {
  message_index: number;
  part_index: number;
  name: string;
  mime_type: string;
  size_bytes: number;
  sha256: string;
  mode: "native" | "image" | "text" | "reference";
  reason: string;
  model: string;
}

export interface MediaRef {
  asset_id: string;
  sha256: string;
  mime_type: string;
  size_bytes: number;
  name: string;
}

export interface ChatCompletion {
  contract_version: number;
  id: string | null;
  selected_model_id?: string;
  content: string;
  reasoning?: string;
  tool_calls: JsonValue[];
  finish_reason: JsonValue;
  usage: JsonValue;
  media_decisions?: MediaDecision[];
}

/** Stable categories supplied by the Rust chat runtime. */
export type ChatErrorCode =
  | "invalid_request"
  | "contract_version"
  | "authentication"
  | "quota"
  | "rate_limited"
  | "provider"
  | "server"
  | "overloaded"
  | "capability"
  | "fallback_exhausted"
  | "connection"
  | "timeout"
  | "response_too_large"
  | "protocol"
  | "cancelled";

export class EngineChatError extends Error {
  readonly code: ChatErrorCode;
  constructor(code: ChatErrorCode, message: string) {
    super(message);
    this.name = "EngineChatError";
    this.code = code;
  }
}

function parseChatValue<T>(serialized: string): T {
  const value = JSON.parse(serialized);
  if (value && typeof value === "object" && "__vectora_error" in value) {
    const failure = value.__vectora_error as {
      code: ChatErrorCode;
      message: string;
    };
    throw new EngineChatError(failure.code, failure.message);
  }
  return value as T;
}

function chatStreamId(value: string): string {
  if (value.startsWith("{")) parseChatValue<never>(value);
  return value;
}

export interface TurnAccumulatorSettings {
  turn_id: string;
  max_text_bytes?: number;
  max_tool_calls?: number;
  max_tool_argument_bytes?: number;
}

export type EmbeddingProtocol =
  "open_ai_compatible" | "open_router" | "cohere" | "voyage" | "ollama";
export type RerankProtocol = "cohere" | "voyage" | "open_router";

export interface ProviderHttpSettings {
  base_url?: string;
  api_key?: string;
  headers?: Record<string, string>;
  connect_timeout_ms?: number;
  read_timeout_ms?: number;
  total_timeout_ms?: number;
  max_response_bytes?: number;
}

export interface EmbeddingSettings {
  protocol: EmbeddingProtocol;
  settings: ProviderHttpSettings;
}

export interface RerankSettings {
  protocol: RerankProtocol;
  settings: ProviderHttpSettings;
}

export type TranscriptionProtocol = "open_ai" | "open_ai_compatible";
export interface TranscriptionSettings {
  protocol: TranscriptionProtocol;
  settings: ProviderHttpSettings;
  media_context?: MediaExecutionContext;
}
export type TranscriptionResponseFormat =
  "json" | "text" | "srt" | "verbose_json" | "vtt" | "diarized_json";
export type TimestampGranularity = "segment" | "word";
export type TranscriptionChunkingStrategy =
  | { type: "auto" }
  | {
      type: "server_vad";
      prefix_padding_ms?: number;
      silence_duration_ms?: number;
      threshold?: number;
    };
export interface TranscriptionRequest {
  contract_version: number;
  model: string;
  media_ref: MediaRef;
  language?: string;
  prompt?: string;
  temperature?: number;
  response_format?: TranscriptionResponseFormat;
  timestamp_granularities?: TimestampGranularity[];
  chunking_strategy?: TranscriptionChunkingStrategy;
}
export interface TranscriptionSegment {
  start: number;
  end: number;
  text: string;
  id?: number;
  speaker_id?: string;
}
export interface TranscriptionWord {
  start: number;
  end: number;
  word: string;
  speaker_id?: string;
}
export interface TranscriptionResponse {
  contract_version: number;
  response_format: TranscriptionResponseFormat;
  /** Text/SRT/VTT formats preserve the complete provider body here. */
  text: string;
  language?: string;
  duration_seconds?: number;
  segments: TranscriptionSegment[];
  words: TranscriptionWord[];
  usage?: JsonValue;
  [key: string]: unknown;
}

export type ImageGenerationProtocol =
  "open_ai" | "open_ai_compatible" | "open_router";
export type ImageOutputMode = "return_bytes" | "store_in_media_context";
export interface ImageGenerationSettings {
  protocol: ImageGenerationProtocol;
  settings: ProviderHttpSettings;
  media_context?: MediaExecutionContext;
}
export interface ImageGenerationRequest {
  contract_version?: number;
  model: string;
  prompt: string;
  count?: number;
  size?: string;
  quality?: string;
  output_format?: "png" | "jpeg" | "webp";
  /** Defaults to return_bytes. */
  output_mode?: ImageOutputMode;
  max_image_bytes?: number;
}
export interface GeneratedImage {
  sha256: string;
  mime_type: string;
  size_bytes: number;
  revised_prompt?: string;
  /** Present by default; omitted when stored in the consumer media context. */
  bytes?: Uint8Array;
  media_ref?: MediaRef;
}
export interface ImageGenerationResponse {
  contract_version: number;
  images: GeneratedImage[];
  usage?: JsonValue;
}

export interface EmbeddingRequest {
  contract_version: number;
  model: string;
  input_type: "document" | "query";
  texts: string[];
  dimensions?: number;
}

export interface EmbeddingResponse {
  contract_version: number;
  embeddings: number[][];
  dimensions: number;
  usage?: { input_tokens: number; cost?: number };
  selected_model_id?: string;
  model_switches: { from_model_id: string; to_model_id: string }[];
}

/** Runtime-only typed content used with the consumer-owned asset map. */
export interface EphemeralLlamaServerEmbeddingRequest {
  contract_version: number;
  model: string;
  inputs: { content: JsonValue[] }[];
}

/** Runtime-only Jina rerank request; media bytes resolve from the supplied asset map. */
export interface EphemeralLlamaServerRerankRequest {
  contract_version: number;
  model: string;
  query: JsonValue[];
  documents: { content: JsonValue[] }[];
  top_n?: number;
}

export interface RerankRequest {
  contract_version: number;
  model: string;
  query: string;
  documents: string[];
  top_n?: number;
  max_tokens_per_doc?: number;
  truncation?: boolean;
}

export interface RerankResponse {
  contract_version: number;
  results: { index: number; relevance_score: number }[];
  usage?: { input_tokens: number; cost?: number };
  selected_model_id?: string;
  model_switches: { from_model_id: string; to_model_id: string }[];
}

export type RunStatus =
  | "planned"
  | "running"
  | "waiting_approval"
  | "waiting_provider"
  | "tool_running"
  | "verifying"
  | "completed"
  | "degraded"
  | "failed"
  | "cancelled"
  | "recovery_required";

export interface RunIdentity {
  contract_version: number;
  run_id: string;
  idempotency_key: string;
  thread_id: string;
  turn_id: string;
  actor_id?: string | null;
  scope_id?: string | null;
  provider?: string | null;
  model?: string | null;
  capabilities?: string[];
}

export interface CapabilityGrant {
  capability: string;
  scope_id: string;
  policy_digest: string;
  issued_at_ms: number;
  expires_at_ms: number;
}

/** Host-authenticated assertion; local validation does not authenticate issuer. */
export interface HostIdentityContext {
  contract_version: number;
  issuer: string;
  subject: string;
  identity_id: string;
  identity_revision: string;
  identity_digest: string;
  scope_id: string;
  policy_digest: string;
  issued_at_ms: number;
  expires_at_ms: number;
  grants: CapabilityGrant[];
}

export type ConversationTerminalStatus =
  "completed" | "degraded" | "failed" | "cancelled" | "recovery_required";

export type ConversationEventKind =
  | { type: "turn_queued" | "turn_accepted"; data: { turn_id: string } }
  | { type: "run_started"; data: { run_id: string } }
  | { type: "step_started"; data: { step_id: string; capability: string } }
  | { type: "progress"; data: { code: string } }
  | {
      type: "tool_call_started";
      data: { step_id: string; tool_call_id: string; tool_name: string };
    }
  | {
      type: "tool_call_finished";
      data: { step_id: string; tool_call_id: string; succeeded: boolean };
    }
  | { type: "approval_requested"; data: { approval_id: string } }
  | {
      type: "approval_resolved";
      data: { approval_id: string; approved: boolean };
    }
  | { type: "message_delta"; data: { text: string } }
  | {
      type: "usage_updated";
      data: {
        input_tokens: number;
        output_tokens: number;
        cost_micros?: number | null;
      };
    }
  | { type: "terminal"; data: { status: ConversationTerminalStatus } };

/** Versioned transport-independent conversation event; validation is structural only. */
export interface ConversationEvent {
  contract_version: number;
  event_id: string;
  conversation_id: string;
  turn_id?: string | null;
  run_id?: string | null;
  step_id?: string | null;
  sequence: number;
  timestamp_ms: number;
  source: string;
  kind: ConversationEventKind;
}

export interface RunLifecycle {
  contract_version: number;
  identity: RunIdentity;
  status: RunStatus;
  sequence: number;
}

export interface RunTransition {
  contract_version: number;
  run_id: string;
  sequence: number;
  from: RunStatus;
  to: RunStatus;
}

export type VerificationOutcome =
  "passed" | "failed" | "infra_error" | "not_run";
export type VerificationStatus = VerificationOutcome;
export type GateVerdict = "passed" | "degraded" | "blocked" | "unverified";

export interface VerificationEvidence {
  evidence_id: string;
  origin: string;
  artifact_ref: string;
  sha256?: string | null;
  redacted: boolean;
  expires_at_unix_ms?: number | null;
}

export interface VerificationCheck {
  check_id: string;
  outcome: VerificationOutcome;
  evidence?: VerificationEvidence[];
}

export interface VerificationReport {
  contract_version: number;
  run_id: string;
  evaluated_at_unix_ms: number;
  checks: VerificationCheck[];
}

export interface EvidenceDispositionPolicy {
  contract_version: number;
  required_checks: string[];
  require_evidence: boolean;
  failed_check: "degraded" | "blocked";
  inconclusive: "degraded" | "blocked" | "unverified";
}

export interface GateEvaluation {
  contract_version: number;
  run_id: string;
  verification_status: VerificationStatus;
  verdict: GateVerdict;
  reason_code: string;
}

export interface DurableRunLifecycleState {
  contract_version: number;
  scope: string;
  ledger_sequence: number;
  lifecycle: RunLifecycle;
  verification?: DurableVerificationRecord;
}

export interface DurableVerificationRecord {
  operation_id: string;
  report: VerificationReport;
  policy: EvidenceDispositionPolicy;
  evaluation: GateEvaluation;
  transition: RunTransition;
}

export interface DurableRunAdmission {
  reservation: RunReservation;
  admission_event: LedgerEvent;
  state: DurableRunLifecycleState;
}

export interface DurableRunTransition {
  state: DurableRunLifecycleState;
  transition?: RunTransition;
}

export interface DurableRunVerification {
  state: DurableRunLifecycleState;
  transition?: RunTransition;
}

export type ToolEffect = "read_only" | "external_effect" | "destructive";
export type ToolIdempotency = "not_guaranteed" | "idempotent" | "requires_key";
export interface ToolContract {
  contract_version: number;
  schema_version: string;
  name: string;
  description?: string;
  input_schema: JsonValue;
  output_schema?: JsonValue;
  required_capability: string;
  timeout_ms: number;
  effect: ToolEffect;
  idempotency: ToolIdempotency;
}
export interface ToolDispatchSettings {
  max_calls_per_turn?: number;
}
export type ToolDecision =
  | {
      decision: "invoke";
      call: JsonValue;
      schema_version: string;
      required_capability: string;
      timeout_ms: number;
      effect: ToolEffect;
      idempotency: ToolIdempotency;
      idempotency_key?: string;
    }
  | { decision: "deny"; call_id: string; tool_name: string; code: string };
export interface ToolDispatch {
  contract_version: number;
  run_id: string;
  turn_id: string;
  execution_mode: "concurrent_read_only" | "sequential";
  decisions: ToolDecision[];
}

export type ApprovalMode =
  "require_all_effects" | "require_destructive" | "capability_only";
export interface PolicySnapshot {
  contract_version: number;
  run_id: string;
  thread_id: string;
  turn_id: string;
  actor_id?: string | null;
  scope_id?: string | null;
  policy_digest: string;
  revision: string;
  disabled_tools?: string[];
  denied_capabilities?: string[];
  untrusted_content?: boolean;
  approval_mode?: ApprovalMode;
  expires_at_ms?: number | null;
}
export interface ApprovalRequest {
  contract_version: number;
  run_id: string;
  thread_id: string;
  turn_id: string;
  call_id: string;
  tool_name: string;
  scope_id?: string | null;
  policy_digest: string;
  arguments_digest: string;
  binding_digest: string;
}
export interface ApprovalGrant {
  contract_version: number;
  binding_digest: string;
  approved_by: string;
  issued_at_ms: number;
  expires_at_ms: number;
}
export type ToolAuthorizationDecision =
  | { decision: "allow"; call_id: string; tool_name: string }
  | { decision: "require_approval"; request: ApprovalRequest }
  | { decision: "deny"; call_id: string; tool_name: string; code: string };
export interface PolicyEvaluation {
  contract_version: number;
  run_id: string;
  turn_id: string;
  status: "ready" | "awaiting_approval";
  decisions: ToolAuthorizationDecision[];
  dispatch?: ToolDispatch;
}
export interface DurableToolPolicyState {
  contract_version: number;
  scope: string;
  ledger_sequence: number;
  snapshot: PolicySnapshot;
  approval_requests: ApprovalRequest[];
  approval_grants: ApprovalGrant[];
}
export interface DurablePolicyEvaluation {
  state: DurableToolPolicyState;
  evaluation: PolicyEvaluation;
}

export interface ModelToolLoopSettings {
  max_model_turns?: number;
  max_tool_calls?: number;
  max_tool_result_bytes?: number;
  max_tool_results_bytes_per_turn?: number;
}
export type ModelToolLoopPhase =
  | "awaiting_model"
  | "awaiting_tool_results"
  | "cancelling"
  | "cancelled"
  | "recovery_required"
  | "completed"
  | "stopped";
export type ToolResultStatus =
  "succeeded" | "failed" | "denied" | "cancelled" | "timed_out";
export type ToolEffectState =
  "not_applicable" | "not_applied" | "applied" | "unknown";
export type ToolResultPart =
  { type: "text"; text: string } | { type: "image"; media_ref: MediaRef };
export interface ToolResult {
  contract_version: number;
  run_id: string;
  turn_id: string;
  call_id: string;
  tool_name: string;
  status: ToolResultStatus;
  effect_state: ToolEffectState;
  code?: string | null;
  parts: ToolResultPart[];
}
export interface PendingToolResult {
  call_id: string;
  tool_name: string;
  effect: ToolEffect;
  result: ToolResult | null;
}
export interface PendingToolCancellation {
  call_id: string;
  tool_name: string;
}
export interface ModelToolLoopState {
  contract_version: number;
  run_id: string;
  turn_id: string;
  phase: ModelToolLoopPhase;
  cancellation_requested?: boolean;
  settings: Required<ModelToolLoopSettings>;
  model_turns: number;
  tool_calls: number;
  pending_completion: ChatCompletion | null;
  pending_results: PendingToolResult[];
}
export type ModelToolLoopAction =
  | {
      action: "execute_tools";
      assistant_completion: ChatCompletion;
      execution_mode: "concurrent_read_only" | "sequential";
      invocations: ToolDecision[];
      immediate_results: ToolResult[];
    }
  | { action: "awaiting_tool_results"; remaining: number }
  | {
      action: "continue_with_tool_results";
      assistant_completion: ChatCompletion;
      results: ToolResult[];
      next_model_turn: number;
    }
  | {
      action: "complete";
      assistant_completion: ChatCompletion;
      model_turns: number;
      tool_calls: number;
    }
  | {
      action: "stopped";
      reason: "model_turn_limit" | "tool_call_limit";
      model_turns: number;
      tool_calls: number;
    }
  | { action: "recovery_required"; call_id: string; tool_name: string }
  | { action: "cancel_pending_tools"; calls: PendingToolCancellation[] }
  | { action: "cancelled"; model_turns: number; tool_calls: number };
export interface ModelToolLoopTransition {
  state: ModelToolLoopState;
  action: ModelToolLoopAction;
}
export interface DurableModelToolLoopState {
  contract_version: number;
  scope: string;
  ledger_sequence: number;
  loop_state: ModelToolLoopState;
  verification?: DurableModelToolLoopVerificationRecord;
}
export interface DurableModelToolLoopVerificationRecord {
  operation_id: string;
  report: VerificationReport;
  policy: EvidenceDispositionPolicy;
  evaluation: GateEvaluation;
}
export interface DurableModelToolLoopTransition {
  state: DurableModelToolLoopState;
  action: ModelToolLoopAction;
}

export interface EmbeddingCandidateSettings {
  model_id: string;
  client: EmbeddingSettings;
}

export interface RerankCandidateSettings {
  model_id: string;
  client: RerankSettings;
}

export interface FallbackEmbeddingSettings {
  candidates: EmbeddingCandidateSettings[];
}

export interface FallbackRerankSettings {
  candidates: RerankCandidateSettings[];
}

interface NativeBinding {
  storageValidateSelection(selectionJson: string): string;
  storageCapabilities(selectionJson: string): string;
  servicesCatalog(configJson: string, operationJson: string): Promise<string>;
  graphStoreOperation(
    configJson: string,
    operationJson: string,
  ): Promise<string>;
  vectorStoreUpsert(
    configJson: string,
    collection: string,
    recordJson: string,
  ): Promise<void>;
  vectorStoreDelete(
    configJson: string,
    collection: string,
    scope: string,
    recordId: number,
  ): Promise<void>;
  vectorStoreSearch(
    configJson: string,
    collection: string,
    scope: string,
    vector: number[],
    limit: number,
  ): Promise<string>;
  vectorStoreSearchFiltered(
    configJson: string,
    collection: string,
    scope: string,
    vector: number[],
    limit: number,
    filterJson: string | null,
  ): Promise<string>;
  kvStorePut(
    configJson: string,
    key: string,
    valueJson: string,
    ttlSeconds?: number,
  ): Promise<void>;
  kvStoreGet(configJson: string, key: string): Promise<string>;
  kvStoreGetWithRevision(configJson: string, key: string): Promise<string>;
  kvStoreCompareAndSet(
    configJson: string,
    key: string,
    revision: string,
    valueJson: string,
    ttlSeconds?: number,
  ): Promise<boolean>;
  kvStoreIncrement(
    configJson: string,
    key: string,
    delta: number,
    ttlSeconds?: number,
  ): Promise<number>;
  kvWatchOpen(configJson: string, prefix: string): Promise<string>;
  kvWatchReceive(watchId: string, timeoutMs: number): Promise<string>;
  kvWatchClose(watchId: string): Promise<void>;
  kvStoreDelete(configJson: string, key: string): Promise<void>;
  kvStoreListKeys(
    configJson: string,
    prefix: string,
    limit: number,
  ): Promise<string[]>;
  queueEnqueue(configJson: string, payloadJson: string): Promise<string>;
  queueEnqueueIdempotent(
    configJson: string,
    payloadJson: string,
    idempotencyKey: string,
  ): Promise<string>;
  queueReplayAfter(
    configJson: string,
    cursorJson: string,
    limit: number,
  ): Promise<string>;
  queueReceive(
    configJson: string,
    consumer: string,
    group: string,
    timeoutMs: number,
  ): Promise<string>;
  queueReceiveDeadLetter(
    configJson: string,
    consumer: string,
    group: string,
    timeoutMs: number,
  ): Promise<string>;
  queueAck(deliveryId: string): Promise<void>;
  queueNack(deliveryId: string, delayMs: number): Promise<void>;
  queueRelease(deliveryId: string): void;
  pubsubPublish(
    configJson: string,
    topic: string,
    payloadJson: string,
  ): Promise<void>;
  pubsubSubscribe(configJson: string, topic: string): Promise<string>;
  pubsubSubscribePattern(configJson: string, pattern: string): Promise<string>;
  pubsubReceive(subscriptionId: string, timeoutMs: number): Promise<string>;
  pubsubUnsubscribe(subscriptionId: string): void;
  sqliteLedgerAppend(path: string, draftJson: string): Promise<string>;
  sqliteLedgerAppendCheckpointed(
    path: string,
    draftJson: string,
    checkpointId: string,
    stateJson: string,
  ): Promise<string>;
  sqliteModelToolLoopStart(
    path: string,
    scope: string,
    runId: string,
    turnId: string,
    settingsJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteModelToolLoopLoad(
    path: string,
    scope: string,
    runId: string,
    turnId: string,
  ): Promise<string | null>;
  sqliteModelToolLoopAcceptModelTurn(
    path: string,
    scope: string,
    stateJson: string,
    completionJson: string,
    dispatchJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteModelToolLoopSubmitToolResult(
    path: string,
    scope: string,
    stateJson: string,
    resultJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteModelToolLoopRecover(
    path: string,
    scope: string,
    stateJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteModelToolLoopCancel(
    path: string,
    scope: string,
    stateJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteModelToolLoopReconcileToolResult(
    path: string,
    scope: string,
    stateJson: string,
    resultJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteModelToolLoopVerify(
    path: string,
    scope: string,
    stateJson: string,
    reportJson: string,
    policyJson: string,
    operationId: string,
  ): Promise<string>;
  sqliteToolPolicySave(
    path: string,
    scope: string,
    runJson: string,
    snapshotJson: string,
    operationId: string,
    nowMs: number,
  ): Promise<string>;
  sqliteToolPolicyLoad(
    path: string,
    scope: string,
    runId: string,
    turnId: string,
  ): Promise<string | null>;
  sqliteToolPolicyAuthorize(
    path: string,
    scope: string,
    stateJson: string,
    runJson: string,
    completionJson: string,
    contractsJson: string,
    settingsJson: string,
    operationId: string,
    nowMs: number,
  ): Promise<string>;
  sqliteToolPolicyRecordApproval(
    path: string,
    scope: string,
    stateJson: string,
    requestJson: string,
    grantJson: string,
    operationId: string,
    nowMs: number,
  ): Promise<string>;
  resilientLedgerAppend(
    path: string,
    draftJson: string,
    postgresUrl?: string,
  ): Promise<string>;
  resilientLedgerFlushOutbox(
    path: string,
    limit: number,
    postgresUrl?: string | undefined | null,
  ): Promise<number>;
  resilientLedgerRebuildProjection(
    path: string,
    postgresUrl?: string | undefined | null,
  ): Promise<string>;
  resilientLedgerPendingCount(path: string): Promise<string>;
  sqliteLedgerBackupOnline(path: string, destination: string): Promise<string>;
  sqliteLedgerBackupOffline(path: string, destination: string): Promise<string>;
  sqliteLedgerVerifyBackup(path: string): Promise<string>;
  sqliteLedgerRestore(
    backup: string,
    destination: string,
    replace: boolean,
  ): Promise<string>;
  sqliteLedgerRead(
    path: string,
    scope: string,
    aggregate: string,
    after: number,
    limit: number,
  ): Promise<string>;
  sqliteReserveRun(path: string, inputJson: string): Promise<string>;
  sqliteAdmitRun(
    path: string,
    reservationJson: string,
    eventJson: string,
  ): Promise<string>;
  sqliteSaveCheckpoint(path: string, inputJson: string): Promise<string>;
  sqliteLatestCheckpoint(
    path: string,
    scope: string,
    aggregate: string,
  ): Promise<string>;
  importSkillMarkdownJson(document: string, kind: string): string;
  importVectoraOauthVariablesJson(
    tokenVariable: string,
    variablesJson: string,
  ): string;
  validateInstalledSkillsJson(candidatesJson: string): string;
  runContractVersion(): number;
  evidenceGateContractVersion(): number;
  evaluateVerificationJson(reportJson: string, policyJson: string): string;
  runCreate(identityJson: string): string;
  hostIdentityContractVersion(): number;
  validateHostIdentityContext(contextJson: string, nowMs: number): string;
  conversationEventContractVersion(): number;
  validateConversationEvent(eventJson: string): string;
  conversationStoreContractVersion(): number;
  sqliteConversationAppendEvent(
    path: string,
    scope: string,
    draftJson: string,
  ): Promise<string>;
  sqliteConversationHistory(
    path: string,
    scope: string,
    conversationId: string,
    cursorJson: string | null,
    limit: number,
    tolerant: boolean,
  ): Promise<string>;
  sqliteConversationCursorAfterEvent(
    path: string,
    scope: string,
    conversationId: string,
    eventId: string,
  ): Promise<string>;
  runTransition(lifecycleJson: string, nextStatus: string): string;
  sqliteRunAdmit(
    path: string,
    scope: string,
    identityJson: string,
    requestJson: string,
  ): Promise<string>;
  sqliteRunSyncConversationEvents(
    path: string,
    scope: string,
    conversationId: string,
    runId: string,
    timestampMs: number,
  ): Promise<string>;
  sqliteRunLoadLatest(
    path: string,
    scope: string,
    runId: string,
  ): Promise<string | null>;
  sqliteRunTransition(
    path: string,
    scope: string,
    stateJson: string,
    nextStatus: string,
    operationId: string,
  ): Promise<string>;
  sqliteRunVerify(
    path: string,
    scope: string,
    stateJson: string,
    reportJson: string,
    policyJson: string,
    operationId: string,
  ): Promise<string>;
  toolContractVersion(): number;
  toolDispatchContractVersion(): number;
  toolPolicyContractVersion(): number;
  authorizeToolDispatchJson(
    lifecycleJson: string,
    completionJson: string,
    contractsJson: string,
    settingsJson: string,
    snapshotJson: string,
    grantsJson: string,
    nowMs: number,
  ): string;
  authorizeToolDispatchWithIdentityJson(
    lifecycleJson: string,
    completionJson: string,
    contractsJson: string,
    settingsJson: string,
    snapshotJson: string,
    approvalsJson: string,
    identityJson: string,
    nowMs: number,
  ): string;
  authorizeToolDispatchWithIdentityJson(
    lifecycleJson: string,
    completionJson: string,
    contractsJson: string,
    settingsJson: string,
    snapshotJson: string,
    approvalsJson: string,
    identityJson: string,
    nowMs: number,
  ): string;
  prepareToolDispatchJson(
    lifecycleJson: string,
    completionJson: string,
    contractsJson: string,
    settingsJson: string,
  ): string;
  toolChatDefinitionsJson(contractsJson: string): string;
  validateToolResultOutputJson(contractJson: string, resultJson: string): void;
  modelToolLoopContractVersion(): number;
  toolResultContractVersion(): number;
  toolResultToChatMessage(resultJson: string): string;
  modelToolLoopStart(
    runId: string,
    turnId: string,
    settingsJson: string,
  ): string;
  modelToolLoopAcceptModelTurn(
    stateJson: string,
    completionJson: string,
    dispatchJson: string,
  ): string;
  modelToolLoopSubmitToolResult(stateJson: string, resultJson: string): string;
  modelToolLoopRecover(stateJson: string): string;
  modelToolLoopCancel(stateJson: string): string;
  modelToolLoopReconcileToolResult(
    stateJson: string,
    resultJson: string,
  ): string;
  embeddingContractVersion(): number;
  rerankContractVersion(): number;
  transcriptionContractVersion(): number;
  imageGenerationContractVersion(): number;
  embed(settingsJson: string, requestJson: string): Promise<string>;
  fallbackEmbed(settingsJson: string, requestJson: string): Promise<string>;
  rerank(settingsJson: string, requestJson: string): Promise<string>;
  fallbackRerank(settingsJson: string, requestJson: string): Promise<string>;
  transcribeEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  generateImage(settingsJson: string, requestJson: string): Promise<string>;
  chatContractVersion(): number;
  chatAssembleTurn(settingsJson: string, eventsJson: string): string;
  chatPrepareContent(
    provider: string,
    model: string,
    partsJson: string,
    mediaContextJson: string,
  ): Promise<string>;
  chatComplete(settingsJson: string, requestJson: string): Promise<string>;
  chatCompleteEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerHealth(settingsJson: string): Promise<string>;
  llamaServerEmbed(settingsJson: string, requestJson: string): Promise<string>;
  llamaServerEmbedEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerModels(settingsJson: string): Promise<string>;
  llamaServerModelMediaCapabilities(modelJson: string): string;
  llamaServerDecide(settingsJson: string, requestJson: string): Promise<string>;
  llamaServerDecideEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  layaHealth(settingsJson: string): Promise<string>;
  decisionEvaluate(
    configJson: string,
    purposeJson: string,
    requestJson: string,
  ): Promise<string>;
  layaDecide(settingsJson: string, requestJson: string): Promise<string>;
  llamaServerSynthesize(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerSynthesizeNative(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerSynthesizeNativeEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerSynthesizeStream(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerSynthesizeNativeStream(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerSynthesizeNativeStreamEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerRealtimeStart(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerRealtimeSend(id: string, commandJson: string): Promise<void>;
  llamaServerChatComplete(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerChatCompleteEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerChatStreamStart(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  llamaServerChatStreamStartEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  chatStreamStart(settingsJson: string, requestJson: string): Promise<string>;
  chatStreamStartEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  chatStreamNext(id: string): Promise<string | null>;
  chatStreamCancel(id: string): void;
  nativeChatComplete(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  nativeChatCompleteEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  nativeChatStreamStart(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  nativeChatStreamStartEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  fallbackChatComplete(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  fallbackChatCompleteEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  fallbackChatStreamStart(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
  fallbackChatStreamStartEphemeral(
    settingsJson: string,
    requestJson: string,
  ): Promise<string>;
}

const native = (await import("../native/index.js")) as unknown as NativeBinding;

export interface StorageSelection {
  contract_version: number;
  sql?: "sqlite" | "postgresql" | null;
  vector?: "lance_db" | "qdrant" | null;
  kv?: "redis" | "nats_jetstream" | null;
  queue?: "redis_streams" | "nats_jetstream" | null;
  pubsub?: "redis" | "nats_core" | null;
  graph?: "falkordb" | null;
}

export interface VectorStoreConfig {
  backend: "lance_db" | "qdrant";
  endpoint: string;
  api_key?: string | null;
}
export interface KvStoreConfig {
  backend: "redis" | "nats_jetstream";
  endpoint: string;
  namespace: string;
}
export interface QueueConfig {
  backend: "redis_streams" | "nats_jetstream";
  endpoint: string;
  namespace: string;
  visibility_timeout_seconds?: number;
  /** Maximum number of messages retained by the queue stream (default 100000). */
  max_messages?: number;
  /** Maximum deliveries before moving a job to the dead-letter stream (default 5). */
  max_attempts?: number;
  /** Idempotency-key retention shared by Redis and NATS (default 120 seconds). */
  deduplication_window_seconds?: number;
}
export interface PubSubConfig {
  backend: "redis" | "nats_core";
  endpoint: string;
  namespace: string;
}
export interface GraphStoreConfig {
  endpoint: string;
  graph_name: string;
  /** Connection establishment and topology probe deadline (default 10 seconds). */
  connect_timeout_ms?: number;
  /** FalkorDB server-side query execution timeout (default 10 seconds). */
  query_timeout_ms?: number;
  /** Client deadline while waiting for a server response (default 30 seconds). */
  response_timeout_ms?: number;
  /** Maximum rows materialized by one query (default 1000). */
  max_rows?: number;
  /** Maximum encoded result bytes per query (default 4 MiB). */
  max_result_bytes?: number;
}
export interface VectorRecord {
  id: number;
  scope: string;
  vector: number[];
  metadata: JsonValue;
}
export interface VectorHit {
  id: number;
  /** Cosine similarity in [-1, 1]; larger scores are closer for every backend. */
  score: number;
  metadata: JsonValue;
}

export type MetadataFilter =
  | { op: "eq"; path: string; value: JsonValue }
  | { op: "gt" | "gte" | "lt" | "lte"; path: string; value: number }
  | { op: "in"; path: string; values: JsonValue[] }
  | { op: "and" | "or"; filters: MetadataFilter[] }
  | { op: "not"; filter: MetadataFilter };

export async function vectorStoreUpsert(
  config: VectorStoreConfig,
  collection: string,
  record: VectorRecord,
): Promise<void> {
  await native.vectorStoreUpsert(
    JSON.stringify(config),
    collection,
    JSON.stringify(record),
  );
}
export async function vectorStoreSearch(
  config: VectorStoreConfig,
  collection: string,
  scope: string,
  vector: number[],
  limit = 10,
): Promise<VectorHit[]> {
  return JSON.parse(
    await native.vectorStoreSearch(
      JSON.stringify(config),
      collection,
      scope,
      vector,
      limit,
    ),
  ) as VectorHit[];
}
export async function vectorStoreSearchFiltered(
  config: VectorStoreConfig,
  collection: string,
  scope: string,
  vector: number[],
  filter: MetadataFilter | undefined,
  limit = 10,
): Promise<VectorHit[]> {
  return JSON.parse(
    await native.vectorStoreSearchFiltered(
      JSON.stringify(config),
      collection,
      scope,
      vector,
      limit,
      filter === undefined ? null : JSON.stringify(filter),
    ),
  ) as VectorHit[];
}
export async function vectorStoreDelete(
  config: VectorStoreConfig,
  collection: string,
  scope: string,
  recordId: number,
): Promise<void> {
  await native.vectorStoreDelete(
    JSON.stringify(config),
    collection,
    scope,
    recordId,
  );
}
export async function kvStorePut(
  config: KvStoreConfig,
  key: string,
  value: JsonValue,
  ttlSeconds?: number,
): Promise<void> {
  await native.kvStorePut(
    JSON.stringify(config),
    key,
    JSON.stringify(value),
    ttlSeconds,
  );
}
export async function kvStoreGet(
  config: KvStoreConfig,
  key: string,
): Promise<JsonValue | null> {
  return JSON.parse(
    await native.kvStoreGet(JSON.stringify(config), key),
  ) as JsonValue | null;
}

export interface KvEntry {
  value: JsonValue;
  revision: string;
}

export async function kvStoreGetWithRevision(
  config: KvStoreConfig,
  key: string,
): Promise<KvEntry | null> {
  return JSON.parse(
    await native.kvStoreGetWithRevision(JSON.stringify(config), key),
  ) as KvEntry | null;
}

export async function kvStoreCompareAndSet(
  config: KvStoreConfig,
  key: string,
  revision: string,
  value: JsonValue,
  ttlSeconds?: number,
): Promise<boolean> {
  return native.kvStoreCompareAndSet(
    JSON.stringify(config),
    key,
    revision,
    JSON.stringify(value),
    ttlSeconds,
  );
}

/** Atomically add to a JSON integer, starting at zero for an absent key. */
export async function kvStoreIncrement(
  config: KvStoreConfig,
  key: string,
  delta: number,
  ttlSeconds?: number,
): Promise<number> {
  return native.kvStoreIncrement(
    JSON.stringify(config),
    key,
    delta,
    ttlSeconds,
  );
}

export interface KvChange {
  key: string;
  kind: "put" | "remove";
}

export async function kvWatchOpen(
  config: KvStoreConfig,
  prefix = "",
): Promise<string> {
  return native.kvWatchOpen(JSON.stringify(config), prefix);
}

export async function kvWatchReceive(
  watchId: string,
  timeoutMs = 30_000,
): Promise<KvChange | null> {
  return JSON.parse(
    await native.kvWatchReceive(watchId, timeoutMs),
  ) as KvChange | null;
}

export async function kvWatchClose(watchId: string): Promise<void> {
  await native.kvWatchClose(watchId);
}

/** Remove a key from the selected KV namespace. */
export async function kvStoreDelete(
  config: KvStoreConfig,
  key: string,
): Promise<void> {
  await native.kvStoreDelete(JSON.stringify(config), key);
}

/** List distinct keys matching a literal prefix in ascending byte order. */
export async function kvStoreListKeys(
  config: KvStoreConfig,
  prefix = "",
  limit = 100,
): Promise<string[]> {
  return native.kvStoreListKeys(JSON.stringify(config), prefix, limit);
}

export interface QueueDelivery {
  delivery_id: string;
  payload: Uint8Array;
  attempts: number;
}
export interface QueueCursor {
  contract_version: number;
  backend: QueueConfig["backend"];
  namespace: string;
  position: string;
}
export interface QueueReplayRecord {
  cursor: QueueCursor;
  payload: Uint8Array;
}
export interface QueueReplayPage {
  records: QueueReplayRecord[];
  next_cursor: QueueCursor | null;
}
export async function queueEnqueue(
  config: QueueConfig,
  payload: Uint8Array,
): Promise<string> {
  return native.queueEnqueue(
    JSON.stringify(config),
    JSON.stringify(Array.from(payload)),
  );
}
/** Enqueue once per idempotency key within QueueConfig's deduplication window (default 120 seconds). */
export async function queueEnqueueIdempotent(
  config: QueueConfig,
  payload: Uint8Array,
  idempotencyKey: string,
): Promise<string> {
  return native.queueEnqueueIdempotent(
    JSON.stringify(config),
    JSON.stringify(Array.from(payload)),
    idempotencyKey,
  );
}
/** Read up to 1000 retained jobs after a cursor without changing consumer offsets. */
export async function queueReplayAfter(
  config: QueueConfig,
  cursor: QueueCursor | null = null,
  limit = 100,
): Promise<QueueReplayPage> {
  const page = JSON.parse(
    await native.queueReplayAfter(
      JSON.stringify(config),
      JSON.stringify(cursor),
      limit,
    ),
  ) as {
    records: { cursor: QueueCursor; payload: number[] }[];
    next_cursor: QueueCursor | null;
  };
  return {
    records: page.records.map((record) => ({
      cursor: record.cursor,
      payload: Uint8Array.from(record.payload),
    })),
    next_cursor: page.next_cursor,
  };
}
export async function queueReceive(
  config: QueueConfig,
  consumer: string,
  group: string,
  timeoutMs = 30_000,
): Promise<QueueDelivery | null> {
  const result = JSON.parse(
    await native.queueReceive(
      JSON.stringify(config),
      consumer,
      group,
      timeoutMs,
    ),
  ) as { delivery_id: string; payload: number[]; attempts: number } | null;
  return result
    ? {
        delivery_id: result.delivery_id,
        payload: Uint8Array.from(result.payload),
        attempts: result.attempts,
      }
    : null;
}
export async function queueReceiveDeadLetter(
  config: QueueConfig,
  consumer: string,
  group: string,
  timeoutMs = 30_000,
): Promise<QueueDelivery | null> {
  const result = JSON.parse(
    await native.queueReceiveDeadLetter(
      JSON.stringify(config),
      consumer,
      group,
      timeoutMs,
    ),
  ) as { delivery_id: string; payload: number[]; attempts: number } | null;
  return result
    ? {
        delivery_id: result.delivery_id,
        payload: Uint8Array.from(result.payload),
        attempts: result.attempts,
      }
    : null;
}
export async function queueAck(deliveryId: string): Promise<void> {
  await native.queueAck(deliveryId);
}
/** Reject a delivery and request redelivery after a delay up to the visibility timeout. */
export async function queueNack(
  deliveryId: string,
  delayMs = 0,
): Promise<void> {
  await native.queueNack(deliveryId, delayMs);
}
/** Drop a handle without ACK so the provider may redeliver after its visibility timeout. */
export function queueRelease(deliveryId: string): void {
  native.queueRelease(deliveryId);
}
export async function pubsubPublish(
  config: PubSubConfig,
  topic: string,
  payload: Uint8Array,
): Promise<void> {
  await native.pubsubPublish(
    JSON.stringify(config),
    topic,
    JSON.stringify(Array.from(payload)),
  );
}
export async function pubsubSubscribe(
  config: PubSubConfig,
  topic: string,
): Promise<string> {
  return native.pubsubSubscribe(JSON.stringify(config), topic);
}

/** Subscribe with NATS-style `*` (one segment) and final `>` (one or more). */
export async function pubsubSubscribePattern(
  config: PubSubConfig,
  pattern: string,
): Promise<string> {
  return native.pubsubSubscribePattern(JSON.stringify(config), pattern);
}
export async function pubsubReceive(
  subscriptionId: string,
  timeoutMs = 30_000,
): Promise<Uint8Array | null> {
  const result = JSON.parse(
    await native.pubsubReceive(subscriptionId, timeoutMs),
  ) as number[] | null;
  return result ? Uint8Array.from(result) : null;
}
export function pubsubUnsubscribe(subscriptionId: string): void {
  native.pubsubUnsubscribe(subscriptionId);
}

/** Validate selections without opening a connection or claiming availability. */
export function validateStorageSelection(
  selection: StorageSelection,
): StorageSelection {
  return JSON.parse(
    native.storageValidateSelection(JSON.stringify(selection)),
  ) as StorageSelection;
}

export type ScoreDirection = "lower_is_closer" | "higher_is_closer";

export interface BackendCapabilities {
  kind: "sql" | "vector" | "kv" | "queue" | "pubsub" | "graph";
  backend: string;
  implemented: string[];
  not_implemented: string[];
  ttl?: boolean;
  score_direction?: ScoreDirection;
  durable?: boolean;
  notes: string[];
}

export interface StorageCapabilities {
  contract_version: number;
  backends: BackendCapabilities[];
}

/** Describe the adapters behind a selection; no service is contacted. */
export function storageCapabilities(
  selection: StorageSelection,
): StorageCapabilities {
  return JSON.parse(
    native.storageCapabilities(JSON.stringify(selection)),
  ) as StorageCapabilities;
}

export type ServicesLibraryKind = "skills" | "mcp" | "memory-buckets";

export interface ServicesCatalogConfig {
  base_url: string;
  token: string;
  account_id: string;
  scope: string;
  directory: string;
}

export type ServicesCatalogOperation =
  | { operation: "account" | "organizations" | "installed" }
  | { operation: "list"; kind: ServicesLibraryKind; query?: string | null }
  | {
      operation: "install";
      kind: ServicesLibraryKind;
      slug: string;
      version: string;
    };

/** Access the Services catalog with an explicitly identified account and cache. */
export async function servicesCatalog(
  config: ServicesCatalogConfig,
  operation: ServicesCatalogOperation,
): Promise<JsonValue> {
  return JSON.parse(
    await native.servicesCatalog(
      JSON.stringify(config),
      JSON.stringify(operation),
    ),
  ) as JsonValue;
}

/** Execute one portable graph operation or a parameterized FalkorDB Cypher query. */
export async function graphStoreOperation(
  config: GraphStoreConfig,
  operation: Record<string, JsonValue>,
): Promise<JsonValue> {
  return JSON.parse(
    await native.graphStoreOperation(
      JSON.stringify(config),
      JSON.stringify(operation),
    ),
  ) as JsonValue;
}

export interface LedgerDraft {
  scope: string;
  aggregate: string;
  event_id: string;
  idempotency_key: string;
  event_type: string;
  payload: JsonValue;
  expected_version: number;
}
export interface LedgerEvent extends Omit<LedgerDraft, "expected_version"> {
  sequence: number;
}
export interface RunReservation {
  scope: string;
  thread_id: string;
  turn_id: string;
  run_id: string;
  idempotency_key: string;
  request: JsonValue;
}
export interface LedgerCheckpoint {
  contract_version: number;
  scope: string;
  aggregate: string;
  checkpoint_id: string;
  sequence: number;
  state: JsonValue;
}
export interface CheckpointedLedgerEvent {
  event: LedgerEvent;
  checkpoint: LedgerCheckpoint;
}

export async function sqliteAdmitRun(
  path: string,
  reservation: RunReservation,
  event: LedgerDraft,
): Promise<{ reservation: RunReservation; event: LedgerEvent }> {
  return JSON.parse(
    await native.sqliteAdmitRun(
      path,
      JSON.stringify(reservation),
      JSON.stringify(event),
    ),
  ) as { reservation: RunReservation; event: LedgerEvent };
}

/** Atomically reserve a run and persist its initial planned lifecycle state. */
export async function sqliteRunAdmit(
  path: string,
  scope: string,
  identity: RunIdentity,
  request: JsonValue,
): Promise<DurableRunAdmission> {
  return JSON.parse(
    await native.sqliteRunAdmit(
      path,
      scope,
      JSON.stringify(identity),
      JSON.stringify(request),
    ),
  ) as DurableRunAdmission;
}

/**
 * Mirror a run's durable history into a conversation without duplicates.
 * Returns only the events appended by this call.
 */
export async function sqliteRunSyncConversationEvents(
  path: string,
  scope: string,
  conversationId: string,
  runId: string,
  timestampMs: number,
): Promise<ConversationEvent[]> {
  if (!Number.isSafeInteger(timestampMs) || timestampMs < 0) {
    throw new RangeError("timestampMs must be a non-negative safe integer");
  }
  return JSON.parse(
    await native.sqliteRunSyncConversationEvents(
      path,
      scope,
      conversationId,
      runId,
      timestampMs,
    ),
  ) as ConversationEvent[];
}

/** Load the latest persisted lifecycle state for a run. */
export async function sqliteRunLoadLatest(
  path: string,
  scope: string,
  runId: string,
): Promise<DurableRunLifecycleState | null> {
  const encoded = await native.sqliteRunLoadLatest(path, scope, runId);
  return encoded === null
    ? null
    : (JSON.parse(encoded) as DurableRunLifecycleState);
}

/** Persist a lifecycle transition with optimistic concurrency. */
export async function sqliteRunTransition(
  path: string,
  scope: string,
  state: DurableRunLifecycleState,
  nextStatus: RunStatus,
  operationId: string,
): Promise<DurableRunTransition> {
  return JSON.parse(
    await native.sqliteRunTransition(
      path,
      scope,
      JSON.stringify(state),
      nextStatus,
      operationId,
    ),
  ) as DurableRunTransition;
}

/** Persist report, policy, verdict and the resulting lifecycle transition atomically. */
export async function sqliteRunVerify(
  path: string,
  scope: string,
  state: DurableRunLifecycleState,
  report: VerificationReport,
  policy: EvidenceDispositionPolicy,
  operationId: string,
): Promise<DurableRunVerification> {
  return JSON.parse(
    await native.sqliteRunVerify(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(report),
      JSON.stringify(policy),
      operationId,
    ),
  ) as DurableRunVerification;
}

export async function sqliteReserveRun(
  path: string,
  reservation: RunReservation,
): Promise<RunReservation> {
  return JSON.parse(
    await native.sqliteReserveRun(path, JSON.stringify(reservation)),
  ) as RunReservation;
}
export async function sqliteSaveCheckpoint(
  path: string,
  checkpoint: LedgerCheckpoint,
): Promise<LedgerCheckpoint> {
  return JSON.parse(
    await native.sqliteSaveCheckpoint(path, JSON.stringify(checkpoint)),
  ) as LedgerCheckpoint;
}
export async function sqliteLatestCheckpoint(
  path: string,
  scope: string,
  aggregate: string,
): Promise<LedgerCheckpoint | null> {
  return JSON.parse(
    await native.sqliteLatestCheckpoint(path, scope, aggregate),
  ) as LedgerCheckpoint | null;
}

/** The host must authorize the scope and redact payloads before persistence. */
export async function sqliteLedgerAppend(
  path: string,
  event: LedgerDraft,
): Promise<LedgerEvent> {
  return JSON.parse(
    await native.sqliteLedgerAppend(path, JSON.stringify(event)),
  ) as LedgerEvent;
}

/** Atomically append a ledger event and its immutable recovery snapshot. */
export async function sqliteLedgerAppendCheckpointed(
  path: string,
  event: LedgerDraft,
  checkpointId: string,
  state: JsonValue,
): Promise<CheckpointedLedgerEvent> {
  return JSON.parse(
    await native.sqliteLedgerAppendCheckpointed(
      path,
      JSON.stringify(event),
      checkpointId,
      JSON.stringify(state),
    ),
  ) as CheckpointedLedgerEvent;
}

/** Persist initial loop state before the first model request. */
export async function sqliteModelToolLoopStart(
  path: string,
  scope: string,
  runId: string,
  turnId: string,
  settings: ModelToolLoopSettings,
  operationId: string,
): Promise<DurableModelToolLoopState> {
  return JSON.parse(
    await native.sqliteModelToolLoopStart(
      path,
      scope,
      runId,
      turnId,
      JSON.stringify(settings),
      operationId,
    ),
  ) as DurableModelToolLoopState;
}

export async function sqliteModelToolLoopLoad(
  path: string,
  scope: string,
  runId: string,
  turnId: string,
): Promise<DurableModelToolLoopState | null> {
  const serialized = await native.sqliteModelToolLoopLoad(
    path,
    scope,
    runId,
    turnId,
  );
  return serialized === null
    ? null
    : (JSON.parse(serialized) as DurableModelToolLoopState);
}

/** Commit pending tool calls before returning an execute_tools action. */
export async function sqliteModelToolLoopAcceptModelTurn(
  path: string,
  scope: string,
  state: DurableModelToolLoopState,
  completion: ChatCompletion,
  dispatch: ToolDispatch,
  operationId: string,
): Promise<DurableModelToolLoopTransition> {
  return JSON.parse(
    await native.sqliteModelToolLoopAcceptModelTurn(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(completion),
      JSON.stringify(dispatch),
      operationId,
    ),
  ) as DurableModelToolLoopTransition;
}

/** Commit an adapter result before allowing the host to continue the loop. */
export async function sqliteModelToolLoopSubmitToolResult(
  path: string,
  scope: string,
  state: DurableModelToolLoopState,
  result: ToolResult,
  operationId: string,
): Promise<DurableModelToolLoopTransition> {
  return JSON.parse(
    await native.sqliteModelToolLoopSubmitToolResult(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(result),
      operationId,
    ),
  ) as DurableModelToolLoopTransition;
}

export async function sqliteModelToolLoopRecover(
  path: string,
  scope: string,
  state: DurableModelToolLoopState,
  operationId: string,
): Promise<DurableModelToolLoopTransition> {
  return JSON.parse(
    await native.sqliteModelToolLoopRecover(
      path,
      scope,
      JSON.stringify(state),
      operationId,
    ),
  ) as DurableModelToolLoopTransition;
}

/** Persist cancellation before the host interrupts active tool adapters. */
export async function sqliteModelToolLoopCancel(
  path: string,
  scope: string,
  state: DurableModelToolLoopState,
  operationId: string,
): Promise<DurableModelToolLoopTransition> {
  return JSON.parse(
    await native.sqliteModelToolLoopCancel(
      path,
      scope,
      JSON.stringify(state),
      operationId,
    ),
  ) as DurableModelToolLoopTransition;
}

export async function sqliteModelToolLoopReconcileToolResult(
  path: string,
  scope: string,
  state: DurableModelToolLoopState,
  result: ToolResult,
  operationId: string,
): Promise<DurableModelToolLoopTransition> {
  return JSON.parse(
    await native.sqliteModelToolLoopReconcileToolResult(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(result),
      operationId,
    ),
  ) as DurableModelToolLoopTransition;
}

/** Evaluate and durably attach gate evidence to a completed model/tool loop. */
export async function sqliteModelToolLoopVerify(
  path: string,
  scope: string,
  state: DurableModelToolLoopState,
  report: VerificationReport,
  policy: EvidenceDispositionPolicy,
  operationId: string,
): Promise<DurableModelToolLoopState> {
  return JSON.parse(
    await native.sqliteModelToolLoopVerify(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(report),
      JSON.stringify(policy),
      operationId,
    ),
  ) as DurableModelToolLoopState;
}

/** Persist a host-compiled policy snapshot before any tool dispatch. */
export async function sqliteToolPolicySave(
  path: string,
  scope: string,
  run: RunLifecycle,
  snapshot: PolicySnapshot,
  operationId: string,
  nowMs: number,
): Promise<DurableToolPolicyState> {
  return JSON.parse(
    await native.sqliteToolPolicySave(
      path,
      scope,
      JSON.stringify(run),
      JSON.stringify(snapshot),
      operationId,
      nowMs,
    ),
  ) as DurableToolPolicyState;
}

export async function sqliteToolPolicyLoad(
  path: string,
  scope: string,
  runId: string,
  turnId: string,
): Promise<DurableToolPolicyState | null> {
  const result = await native.sqliteToolPolicyLoad(path, scope, runId, turnId);
  return result === null
    ? null
    : (JSON.parse(result) as DurableToolPolicyState);
}

/** Persist approval requests before returning them to the host for authentication. */
export async function sqliteToolPolicyAuthorize(
  path: string,
  scope: string,
  state: DurableToolPolicyState,
  run: RunLifecycle,
  completion: ChatCompletion,
  contracts: ToolContract[],
  settings: ToolDispatchSettings,
  operationId: string,
  nowMs: number,
): Promise<DurablePolicyEvaluation> {
  return JSON.parse(
    await native.sqliteToolPolicyAuthorize(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(run),
      JSON.stringify(completion),
      JSON.stringify(contracts),
      JSON.stringify(settings),
      operationId,
      nowMs,
    ),
  ) as DurablePolicyEvaluation;
}

/** Store a grant already authenticated by the consuming host. */
export async function sqliteToolPolicyRecordApproval(
  path: string,
  scope: string,
  state: DurableToolPolicyState,
  request: ApprovalRequest,
  grant: ApprovalGrant,
  operationId: string,
  nowMs: number,
): Promise<DurableToolPolicyState> {
  return JSON.parse(
    await native.sqliteToolPolicyRecordApproval(
      path,
      scope,
      JSON.stringify(state),
      JSON.stringify(request),
      JSON.stringify(grant),
      operationId,
      nowMs,
    ),
  ) as DurableToolPolicyState;
}

export interface DurableLedgerAppend {
  event: LedgerEvent;
  mirror: "synchronized" | "pending" | "conflict";
}
/** SQLite is committed first; PostgreSQL is a retryable projection. */
export async function resilientLedgerAppend(
  path: string,
  event: LedgerDraft,
  postgresUrl?: string,
): Promise<DurableLedgerAppend> {
  return JSON.parse(
    await native.resilientLedgerAppend(
      path,
      JSON.stringify(event),
      postgresUrl,
    ),
  ) as DurableLedgerAppend;
}

/** Retry a bounded batch of committed local events in their PostgreSQL projection. */
export async function resilientLedgerFlushOutbox(
  path: string,
  limit = 100,
  postgresUrl?: string,
): Promise<number> {
  return native.resilientLedgerFlushOutbox(path, limit, postgresUrl);
}

/** Exact count of locally committed events not yet projected to PostgreSQL. */
export async function resilientLedgerPendingCount(
  path: string,
): Promise<bigint> {
  return BigInt(await native.resilientLedgerPendingCount(path));
}

/** Rebuild and verify PostgreSQL rows from SQLite; pause writers first. */
export async function resilientLedgerRebuildProjection(
  path: string,
  postgresUrl?: string,
): Promise<{
  projected: number;
  expected: {
    aggregates: number;
    events: number;
    checkpoints: number;
    reservations: number;
    admissions: number;
  };
  observed: {
    aggregates: number;
    events: number;
    checkpoints: number;
    reservations: number;
    admissions: number;
  };
}> {
  return JSON.parse(
    await native.resilientLedgerRebuildProjection(path, postgresUrl),
  );
}

export async function sqliteLedgerRead(
  path: string,
  scope: string,
  aggregate: string,
  after = 0,
  limit = 100,
): Promise<LedgerEvent[]> {
  return JSON.parse(
    await native.sqliteLedgerRead(path, scope, aggregate, after, limit),
  ) as LedgerEvent[];
}

export interface LedgerBackupReport {
  schema_version: number;
  events: number;
  bytes: number;
}

/** Snapshot a live ledger while writers keep committing; never overwrites. */
export async function sqliteLedgerBackupOnline(
  path: string,
  destination: string,
): Promise<LedgerBackupReport> {
  return JSON.parse(
    await native.sqliteLedgerBackupOnline(path, destination),
  ) as LedgerBackupReport;
}

/** Copy a ledger the host has quiesced; rejects with a busy error if a writer is active. */
export async function sqliteLedgerBackupOffline(
  path: string,
  destination: string,
): Promise<LedgerBackupReport> {
  return JSON.parse(
    await native.sqliteLedgerBackupOffline(path, destination),
  ) as LedgerBackupReport;
}

/** Check integrity and schema version of a ledger backup file. */
export async function sqliteLedgerVerifyBackup(
  path: string,
): Promise<LedgerBackupReport> {
  return JSON.parse(
    await native.sqliteLedgerVerifyBackup(path),
  ) as LedgerBackupReport;
}

/**
 * Restore a verified backup. The host must have stopped every writer; with
 * `replace` the previous file is kept as `<destination>.replaced`.
 */
export async function sqliteLedgerRestore(
  backup: string,
  destination: string,
  replace = false,
): Promise<LedgerBackupReport> {
  return JSON.parse(
    await native.sqliteLedgerRestore(backup, destination, replace),
  ) as LedgerBackupReport;
}

export type SkillPackage = {
  contract_version: number;
  name: string;
  version: string;
  kind: "skill" | "recipe";
  instructions: string;
  dependencies: Record<string, string>;
  integrity: string;
};

/** Convert a SKILL.md document into a validated Engine package. */
export function importSkillMarkdown(
  document: string,
  kind: "skill" | "recipe" = "skill",
): SkillPackage {
  return JSON.parse(
    native.importSkillMarkdownJson(document, kind),
  ) as SkillPackage;
}

export type ImportedOAuthToken = {
  access_token: string;
  refresh_token: string | null;
  expires_at_ms: number | null;
  refresh_pending?: boolean;
};

/** Convert one authenticated account's legacy OAuth variables without persisting them. */
export function importVectoraOAuthVariables(
  tokenVariable: string,
  variables: Record<string, string>,
): ImportedOAuthToken | null {
  const prefix = tokenVariable.endsWith("_TOKEN")
    ? tokenVariable.slice(0, -6)
    : tokenVariable;
  const keys =
    tokenVariable === "GOOGLE_ACCESS_TOKEN"
      ? [tokenVariable, "GOOGLE_REFRESH_TOKEN", "GOOGLE_TOKEN_EXPIRES_AT"]
      : [tokenVariable, `${prefix}_REFRESH_TOKEN`, `${prefix}_EXPIRES_AT`];
  const scoped = Object.fromEntries(
    keys
      .filter((key) => Object.hasOwn(variables, key))
      .map((key) => [key, variables[key]]),
  );
  return JSON.parse(
    native.importVectoraOauthVariablesJson(
      tokenVariable,
      JSON.stringify(scoped),
    ),
  ) as ImportedOAuthToken | null;
}

/** Validate installed skill dependencies and return dependency order. */
export function validateInstalledSkills(
  candidates: Record<string, [string, Record<string, string>]>,
): string[] {
  return JSON.parse(
    native.validateInstalledSkillsJson(JSON.stringify(candidates)),
  ) as string[];
}

/** Version of the experimental run lifecycle contract. */
export const runContractVersion = (): number => native.runContractVersion();

/** Version of verification result and gate decision contracts. */
export const evidenceGateContractVersion = (): number =>
  native.evidenceGateContractVersion();

/** Evaluate consumer-provided required checks and redacted evidence. */
export function evaluateVerification(
  report: VerificationReport,
  policy: EvidenceDispositionPolicy,
): GateEvaluation {
  return JSON.parse(
    native.evaluateVerificationJson(
      JSON.stringify(report),
      JSON.stringify(policy),
    ),
  ) as GateEvaluation;
}

/** Create a validated planned run snapshot; durability is caller-owned. */
export function createRun(identity: RunIdentity): RunLifecycle {
  return JSON.parse(native.runCreate(JSON.stringify(identity))) as RunLifecycle;
}

export function hostIdentityContractVersion(): number {
  return native.hostIdentityContractVersion();
}

export function validateHostIdentityContext(
  context: HostIdentityContext,
  nowMs = Date.now(),
): HostIdentityContext {
  return JSON.parse(
    native.validateHostIdentityContext(JSON.stringify(context), nowMs),
  ) as HostIdentityContext;
}

export function conversationEventContractVersion(): number {
  return native.conversationEventContractVersion();
}

/** Validate a conversation event through the canonical Rust contract. */
export function validateConversationEvent(
  event: ConversationEvent,
): ConversationEvent {
  for (const [field, value] of [
    ["sequence", event.sequence],
    ["timestamp_ms", event.timestamp_ms],
  ] as const) {
    if (!Number.isSafeInteger(value) || value < 0) {
      throw new RangeError(`${field} must be a non-negative safe integer`);
    }
  }
  if (event.kind.type === "usage_updated") {
    for (const [field, value] of [
      ["input_tokens", event.kind.data.input_tokens],
      ["output_tokens", event.kind.data.output_tokens],
      ["cost_micros", event.kind.data.cost_micros ?? 0],
    ] as const) {
      if (!Number.isSafeInteger(value) || value < 0) {
        throw new RangeError(`${field} must be a non-negative safe integer`);
      }
    }
  }
  return JSON.parse(
    native.validateConversationEvent(JSON.stringify(event)),
  ) as ConversationEvent;
}

/** A conversation event before the store assigns its sequence. */
export type ConversationEventDraft = Omit<ConversationEvent, "sequence">;

/** Position after which the next history page starts. */
export interface ConversationCursor {
  contract_version: number;
  scope: string;
  conversation_id: string;
  after_sequence: number;
}

/** Inclusive range of sequences that are not stored; never treat as delivered. */
export interface ConversationGap {
  from_sequence: number;
  to_sequence: number;
}

export interface ConversationHistoryPage {
  events: ConversationEvent[];
  /** Missing sequences found while reading; always empty unless `tolerant`. */
  gaps: ConversationGap[];
  /** Cursor for the following page; equals the request cursor when empty. */
  next_cursor: ConversationCursor;
  /** Highest sequence stored for the conversation when the page was read. */
  latest_sequence: number;
}

export function conversationStoreContractVersion(): number {
  return native.conversationStoreContractVersion();
}

/**
 * Append a conversation event. The store assigns the sequence; retrying a
 * draft with the same `event_id` and content returns the stored event.
 */
export async function sqliteConversationAppendEvent(
  path: string,
  scope: string,
  draft: ConversationEventDraft,
): Promise<ConversationEvent> {
  return JSON.parse(
    await native.sqliteConversationAppendEvent(
      path,
      scope,
      JSON.stringify(draft),
    ),
  ) as ConversationEvent;
}

/** Read one page of conversation history after an optional cursor. */
export async function sqliteConversationHistory(
  path: string,
  scope: string,
  conversationId: string,
  options: {
    cursor?: ConversationCursor;
    limit?: number;
    /** Report missing sequences in `gaps` instead of failing. */
    tolerant?: boolean;
  } = {},
): Promise<ConversationHistoryPage> {
  return JSON.parse(
    await native.sqliteConversationHistory(
      path,
      scope,
      conversationId,
      options.cursor === undefined ? null : JSON.stringify(options.cursor),
      options.limit ?? 100,
      options.tolerant ?? false,
    ),
  ) as ConversationHistoryPage;
}

/** Cursor that resumes right after a stored `event_id` (reconnection dedup). */
export async function sqliteConversationCursorAfterEvent(
  path: string,
  scope: string,
  conversationId: string,
  eventId: string,
): Promise<ConversationCursor> {
  return JSON.parse(
    await native.sqliteConversationCursorAfterEvent(
      path,
      scope,
      conversationId,
      eventId,
    ),
  ) as ConversationCursor;
}

/** Apply a deterministic lifecycle transition to the supplied snapshot. */
export function transitionRun(
  lifecycle: RunLifecycle,
  nextStatus: RunStatus,
): RunLifecycle {
  return JSON.parse(
    native.runTransition(JSON.stringify(lifecycle), nextStatus),
  ) as RunLifecycle;
}

export const toolContractVersion = (): number => native.toolContractVersion();
export const toolDispatchContractVersion = (): number =>
  native.toolDispatchContractVersion();
export const toolPolicyContractVersion = (): number =>
  native.toolPolicyContractVersion();

/** Validate a model turn and prepare default-deny tool decisions in Rust. */
export function prepareToolDispatch(
  lifecycle: RunLifecycle,
  completion: ChatCompletion,
  contracts: ToolContract[],
  settings: ToolDispatchSettings = {},
): ToolDispatch {
  return JSON.parse(
    native.prepareToolDispatchJson(
      JSON.stringify(lifecycle),
      JSON.stringify(completion),
      JSON.stringify(contracts),
      JSON.stringify({ max_calls_per_turn: settings.max_calls_per_turn ?? 32 }),
    ),
  ) as ToolDispatch;
}

/** Enforce a run-bound policy before adapters can execute model tool calls. */
export function authorizeToolDispatch(
  lifecycle: RunLifecycle,
  completion: ChatCompletion,
  contracts: ToolContract[],
  snapshot: PolicySnapshot,
  grants: ApprovalGrant[] = [],
  nowMs = Date.now(),
  settings: ToolDispatchSettings = {},
): PolicyEvaluation {
  return JSON.parse(
    native.authorizeToolDispatchJson(
      JSON.stringify(lifecycle),
      JSON.stringify(completion),
      JSON.stringify(contracts),
      JSON.stringify({ max_calls_per_turn: settings.max_calls_per_turn ?? 32 }),
      JSON.stringify(snapshot),
      JSON.stringify(grants),
      nowMs,
    ),
  ) as PolicyEvaluation;
}

/** Enforce explicit host grants and run/policy binding before tool dispatch. */
export function authorizeToolDispatchWithIdentity(
  lifecycle: RunLifecycle,
  completion: ChatCompletion,
  contracts: ToolContract[],
  snapshot: PolicySnapshot,
  identity: HostIdentityContext,
  approvals: ApprovalGrant[] = [],
  nowMs = Date.now(),
  settings: ToolDispatchSettings = {},
): PolicyEvaluation {
  return JSON.parse(
    native.authorizeToolDispatchWithIdentityJson(
      JSON.stringify(lifecycle),
      JSON.stringify(completion),
      JSON.stringify(contracts),
      JSON.stringify({ max_calls_per_turn: settings.max_calls_per_turn ?? 32 }),
      JSON.stringify(snapshot),
      JSON.stringify(approvals),
      JSON.stringify(identity),
      nowMs,
    ),
  ) as PolicyEvaluation;
}

/** Build provider-visible tool schemas from the validated Rust contracts. */
export function toolChatDefinitions(
  contracts: ToolContract[],
): ToolDefinition[] {
  return JSON.parse(
    native.toolChatDefinitionsJson(JSON.stringify(contracts)),
  ) as ToolDefinition[];
}

/** Validate a tool result against its declared output schema before persistence or model exposure. */
export function validateToolResultOutput(
  contract: ToolContract,
  result: ToolResult,
): void {
  native.validateToolResultOutputJson(
    JSON.stringify(contract),
    JSON.stringify(result),
  );
}

export const modelToolLoopContractVersion = (): number =>
  native.modelToolLoopContractVersion();

export const toolResultContractVersion = (): number =>
  native.toolResultContractVersion();

/** Convert a typed tool result to the canonical chat message through Rust. */
export function toolResultToChatMessage(result: ToolResult): JsonValue {
  return JSON.parse(
    native.toolResultToChatMessage(JSON.stringify(result)),
  ) as JsonValue;
}

export function startModelToolLoop(
  runId: string,
  turnId: string,
  settings: ModelToolLoopSettings = {},
): ModelToolLoopState {
  return JSON.parse(
    native.modelToolLoopStart(runId, turnId, JSON.stringify(settings)),
  ) as ModelToolLoopState;
}

export function acceptModelTurn(
  state: ModelToolLoopState,
  completion: ChatCompletion,
  dispatch: ToolDispatch,
): ModelToolLoopTransition {
  return JSON.parse(
    native.modelToolLoopAcceptModelTurn(
      JSON.stringify(state),
      JSON.stringify(completion),
      JSON.stringify(dispatch),
    ),
  ) as ModelToolLoopTransition;
}

export function submitToolResult(
  state: ModelToolLoopState,
  result: ToolResult,
): ModelToolLoopTransition {
  return JSON.parse(
    native.modelToolLoopSubmitToolResult(
      JSON.stringify(state),
      JSON.stringify(result),
    ),
  ) as ModelToolLoopTransition;
}

/** Require host reconciliation for pending calls after restart; never replays tools. */
export function recoverModelToolLoop(
  state: ModelToolLoopState,
): ModelToolLoopTransition {
  return JSON.parse(
    native.modelToolLoopRecover(JSON.stringify(state)),
  ) as ModelToolLoopTransition;
}

/** Request cancellation; adapters listed by the action should be interrupted by the host. */
export function cancelModelToolLoop(
  state: ModelToolLoopState,
): ModelToolLoopTransition {
  return JSON.parse(
    native.modelToolLoopCancel(JSON.stringify(state)),
  ) as ModelToolLoopTransition;
}

/** Record a host-confirmed outcome for one interrupted invocation. */
export function reconcileToolResult(
  state: ModelToolLoopState,
  result: ToolResult,
): ModelToolLoopTransition {
  return JSON.parse(
    native.modelToolLoopReconcileToolResult(
      JSON.stringify(state),
      JSON.stringify(result),
    ),
  ) as ModelToolLoopTransition;
}

export const embeddingContractVersion = (): number =>
  native.embeddingContractVersion();
export const rerankContractVersion = (): number =>
  native.rerankContractVersion();

/**
 * Read the Rust runtime contract versions exposed by this native binding.
 * Hosts use this snapshot to gate capabilities without guessing compatibility.
 */
export interface EngineContractSnapshot {
  contract_version: 2;
  chat: number;
  embeddings: number;
  reranking: number;
  runs: number;
  verification: number;
  tools: number;
  tool_dispatch: number;
  tool_policy: number;
  model_tool_loop: number;
  tool_result: number;
}

export function engineContractSnapshot(): EngineContractSnapshot {
  return {
    contract_version: 2,
    chat: chatContractVersion(),
    embeddings: embeddingContractVersion(),
    reranking: rerankContractVersion(),
    runs: runContractVersion(),
    verification: evidenceGateContractVersion(),
    tools: toolContractVersion(),
    tool_dispatch: toolDispatchContractVersion(),
    tool_policy: toolPolicyContractVersion(),
    model_tool_loop: modelToolLoopContractVersion(),
    tool_result: toolResultContractVersion(),
  };
}

export async function embed(
  settings: EmbeddingSettings,
  request: EmbeddingRequest,
): Promise<EmbeddingResponse> {
  return JSON.parse(
    await native.embed(JSON.stringify(settings), JSON.stringify(request)),
  ) as EmbeddingResponse;
}

export async function fallbackEmbed(
  settings: FallbackEmbeddingSettings,
  request: EmbeddingRequest,
): Promise<EmbeddingResponse> {
  return JSON.parse(
    await native.fallbackEmbed(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  ) as EmbeddingResponse;
}

export async function rerank(
  settings: RerankSettings,
  request: RerankRequest,
): Promise<RerankResponse> {
  return JSON.parse(
    await native.rerank(JSON.stringify(settings), JSON.stringify(request)),
  ) as RerankResponse;
}

export async function fallbackRerank(
  settings: FallbackRerankSettings,
  request: RerankRequest,
): Promise<RerankResponse> {
  return JSON.parse(
    await native.fallbackRerank(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  ) as RerankResponse;
}

/** Version of the shared Rust batch transcription contract. */
export const transcriptionContractVersion = (): number =>
  native.transcriptionContractVersion();

export const imageGenerationContractVersion = (): number =>
  native.imageGenerationContractVersion();

/** Generate images; transient bytes are returned by default. */
export async function generateImage(
  settings: ImageGenerationSettings,
  request: ImageGenerationRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ImageGenerationResponse> {
  const context = mediaContext ?? settings.media_context;
  if (request.output_mode === "store_in_media_context") {
    if (!context)
      throw new Error("store_in_media_context requires a media context");
    if (!Object.isExtensible(context.assets)) {
      throw new Error("store_in_media_context requires a mutable assets map");
    }
  }
  const { media_context: _ignored, ...providerSettings } = settings;
  const raw = JSON.parse(
    await native.generateImage(
      encodeMediaSettings(providerSettings, context),
      JSON.stringify({
        ...request,
        contract_version:
          request.contract_version ?? imageGenerationContractVersion(),
      }),
    ),
  ) as {
    response: Omit<ImageGenerationResponse, "images"> & {
      images: Array<Omit<GeneratedImage, "bytes"> & { bytes?: number[] }>;
    };
    stored_assets: Array<{ asset_id: string; bytes_base64: string }>;
  };
  for (const asset of raw.stored_assets) {
    if (!context)
      throw new Error("generated assets returned without a media context");
    context.assets[asset.asset_id] = Uint8Array.from(
      Buffer.from(asset.bytes_base64, "base64"),
    );
  }
  return {
    ...raw.response,
    images: raw.response.images.map(({ bytes, ...image }) => ({
      ...image,
      ...(bytes === undefined ? {} : { bytes: Uint8Array.from(bytes) }),
    })),
  };
}

/** Transcribe a temporary asset using the consumer-owned asset map. */
export async function transcribeEphemeral(
  settings: TranscriptionSettings,
  request: TranscriptionRequest,
  mediaContext?: MediaExecutionContext,
): Promise<TranscriptionResponse> {
  return JSON.parse(
    await native.transcribeEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  ) as TranscriptionResponse;
}

/** Version of the canonical Rust chat contract. */
export const chatContractVersion = (): number => native.chatContractVersion();

function encodeMediaSettings(
  settings: object & { media_context?: MediaExecutionContext },
  explicit?: MediaExecutionContext,
): string {
  const { media_context: configured, ...rest } = settings;
  const context = explicit ?? configured;
  if (!context) return JSON.stringify(rest);
  return JSON.stringify({
    ...rest,
    media_context: {
      assets: Object.fromEntries(
        Object.entries(context.assets).map(([id, bytes]) => [
          id,
          Buffer.from(bytes).toString("base64"),
        ]),
      ),
      ...(context.max_media_bytes === undefined
        ? {}
        : { max_media_bytes: context.max_media_bytes }),
      ...(context.max_total_media_bytes === undefined
        ? {}
        : { max_total_media_bytes: context.max_total_media_bytes }),
      ...(context.max_media_parts === undefined
        ? {}
        : { max_media_parts: context.max_media_parts }),
      ...(context.provider_limits === undefined
        ? {}
        : { provider_limits: context.provider_limits }),
      ...(context.gateway_metadata === undefined
        ? {}
        : { gateway_metadata: context.gateway_metadata }),
    },
  });
}

/** Prepare content manually with the same Rust resolver used by chat clients. */
export async function prepareChatContent(
  provider: string,
  model: string,
  parts: JsonValue[],
  context: MediaExecutionContext,
): Promise<PreparedContent> {
  const encoded = JSON.parse(encodeMediaSettings({}, context)) as {
    media_context: JsonValue;
  };
  const result = await native.chatPrepareContent(
    provider,
    model,
    JSON.stringify(parts),
    JSON.stringify(encoded.media_context),
  );
  return JSON.parse(result) as PreparedContent;
}

/** Assemble a complete provider event sequence using the canonical Rust core. */
export function assembleTurn(
  settings: TurnAccumulatorSettings,
  events: ChatEvent[],
): ChatCompletion {
  return JSON.parse(
    native.chatAssembleTurn(JSON.stringify(settings), JSON.stringify(events)),
  ) as ChatCompletion;
}

/** Complete a request using a native provider protocol via the Rust core. */
export async function nativeChatComplete(
  settings: NativeChatSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.nativeChatComplete(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

export async function nativeChatCompleteEphemeral(
  settings: NativeChatSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.nativeChatCompleteEphemeral(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

/** Complete with an explicit ordered fallback list implemented by Rust. */
export async function fallbackChatComplete(
  settings: FallbackChatSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.fallbackChatComplete(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

export async function fallbackChatCompleteEphemeral(
  settings: FallbackChatSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.fallbackChatCompleteEphemeral(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

/** Execute one chat completion in the canonical Rust implementation. */
export async function chatComplete(
  settings: OpenAiCompatibleSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.chatComplete(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

export async function chatCompleteEphemeral(
  settings: OpenAiCompatibleSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.chatCompleteEphemeral(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

/** Probe the llama-server `/health` endpoint using the canonical Rust profile. */
export async function llamaServerHealth(
  settings: LlamaServerSettings,
): Promise<LlamaServerHealth> {
  return JSON.parse(
    await native.llamaServerHealth(JSON.stringify(settings)),
  ) as LlamaServerHealth;
}

/** Create text embeddings through llama-server `/v1/embeddings`. */
export async function llamaServerEmbed(
  settings: LlamaServerSettings,
  request: EmbeddingRequest,
): Promise<EmbeddingResponse> {
  return JSON.parse(
    await native.llamaServerEmbed(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  ) as EmbeddingResponse;
}

/** Create transient multimodal embeddings from consumer-owned media assets. */
export async function llamaServerEmbedEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralLlamaServerEmbeddingRequest,
  mediaContext: MediaExecutionContext,
): Promise<EmbeddingResponse> {
  return JSON.parse(
    await native.llamaServerEmbedEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  ) as EmbeddingResponse;
}

/** Rerank transient text and image assets with llama-server's Jina endpoint. */
export async function llamaServerRerankEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralLlamaServerRerankRequest,
  mediaContext: MediaExecutionContext,
): Promise<RerankResponse> {
  const nativeWithRerank = native as typeof native & {
    llamaServerRerankEphemeral(
      settingsJson: string,
      requestJson: string,
    ): Promise<string>;
  };
  return JSON.parse(
    await nativeWithRerank.llamaServerRerankEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  ) as RerankResponse;
}

/** Read model metadata from `/v1/models`; returned modalities are raw server metadata. */
export async function llamaServerModels(
  settings: LlamaServerSettings,
): Promise<LlamaServerModelList> {
  return JSON.parse(
    await native.llamaServerModels(JSON.stringify(settings)),
  ) as LlamaServerModelList;
}

/** Convert `/v1/models` metadata into the resolver's model-specific layer. */
export function llamaServerModelMediaCapabilities(
  model: LlamaServerModel,
): LlamaServerModelMediaCapabilities {
  return JSON.parse(
    native.llamaServerModelMediaCapabilities(JSON.stringify(model)),
  ) as LlamaServerModelMediaCapabilities;
}

/** Answer typed questions through llama-server's non-streaming `/v1/systemone`. */
export async function llamaServerDecide(
  settings: LlamaServerSettings,
  request: DecisionRequest,
): Promise<DecisionResponse> {
  return JSON.parse(
    await native.llamaServerDecide(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  ) as DecisionResponse;
}

/** Probe the standalone Laya `/health` endpoint. */
export async function layaHealth(settings: LayaSettings): Promise<LayaHealth> {
  return JSON.parse(
    await native.layaHealth(JSON.stringify(settings)),
  ) as LayaHealth;
}

export type DecisionPurpose =
  | "tool_risk"
  | "task_routing"
  | "subagent_routing"
  | "goal_progress"
  | "context_retention"
  | "evidence_support"
  | "retry_disposition";
export type DecisionMode = "shadow" | "advisory" | "enforced";
export interface DecisionRule {
  provider: string;
  model?: string | null;
  mode: DecisionMode;
  min_confidence: number;
  timeout_ms: number;
  allow_remote?: boolean;
  on_failure: "abstain" | "require_human";
}
export interface DecisionConfig {
  providers: Record<
    string,
    {
      remote?: boolean;
      client: {
        protocol: "laya" | "llama_server";
        settings: LayaSettings | LlamaServerSettings;
      };
    }
  >;
  rules: Partial<Record<DecisionPurpose, DecisionRule>>;
}
export type DecisionValue =
  | {
      kind: "choice";
      choice: string;
      confidence: number;
      probabilities: Record<string, number>;
    }
  | {
      kind: "score";
      score: number;
      confidence: number;
      probabilities: number[];
    }
  | { kind: "noul"; probability: number };
export interface DecisionEvaluation {
  audit: {
    purpose: DecisionPurpose;
    provider: string | null;
    model: string | null;
    mode: DecisionMode | null;
    status: string;
    confidence: number | null;
    elapsed_ms: number;
    require_human: boolean;
  };
  answers: Record<string, DecisionValue> | null;
  observed_answers: Record<string, DecisionValue> | null;
}
export async function decisionEvaluate(
  config: DecisionConfig,
  purpose: DecisionPurpose,
  request: DecisionRequest,
): Promise<DecisionEvaluation> {
  return JSON.parse(
    await native.decisionEvaluate(
      JSON.stringify(config),
      JSON.stringify(purpose),
      JSON.stringify(request),
    ),
  ) as DecisionEvaluation;
}

/** Send a typed decision to Laya's native, text-only `/v1/systemone` API. */
export async function layaDecide(
  settings: LayaSettings,
  request: DecisionRequest,
): Promise<DecisionResponse> {
  return JSON.parse(
    await native.layaDecide(JSON.stringify(settings), JSON.stringify(request)),
  ) as DecisionResponse;
}

/** Send a decision request with transient media assets. */
export async function llamaServerDecideEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralDecisionRequest,
  mediaContext?: MediaExecutionContext,
): Promise<DecisionResponse> {
  return JSON.parse(
    await native.llamaServerDecideEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  ) as DecisionResponse;
}

function decodeSpeechResponse(value: string): SpeechResponse {
  const response = JSON.parse(value) as Omit<SpeechResponse, "audio"> & {
    audio_base64: string;
  };
  return {
    audio: Uint8Array.from(Buffer.from(response.audio_base64, "base64")),
    content_type: response.content_type,
    format: response.format,
    ...(response.sample_rate_hz === undefined
      ? {}
      : { sample_rate_hz: response.sample_rate_hz }),
  };
}

/** Buffered synthesis through llama-server v1.0.0 `/v1/audio/speech`. */
export async function llamaServerSynthesize(
  settings: LlamaServerSettings,
  request: SpeechRequest,
): Promise<SpeechResponse> {
  return decodeSpeechResponse(
    await native.llamaServerSynthesize(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  );
}

/** Buffered synthesis through the llama.cpp-specific `/tts` controls. */
export async function llamaServerSynthesizeNative(
  settings: LlamaServerSettings,
  request: NativeSpeechRequest,
): Promise<SpeechResponse> {
  return decodeSpeechResponse(
    await native.llamaServerSynthesizeNative(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  );
}

/** Native `/tts` with transient speaker-reference audio. */
export async function llamaServerSynthesizeNativeEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralNativeSpeechRequest,
): Promise<SpeechResponse> {
  return decodeSpeechResponse(
    await native.llamaServerSynthesizeNativeEphemeral(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  );
}

function createSpeechStream(value: string): LlamaServerSpeechStream {
  const result = JSON.parse(value) as {
    id: string;
    info: SpeechStreamInfo;
  };
  return new LlamaServerSpeechStream(result.id, result.info);
}

/** Stream OpenAI-compatible TTS as bounded binary chunks. */
export async function llamaServerSynthesizeStream(
  settings: LlamaServerSettings,
  request: SpeechRequest,
): Promise<LlamaServerSpeechStream> {
  return createSpeechStream(
    await native.llamaServerSynthesizeStream(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  );
}

/** Stream native `/tts` output without buffering the complete audio. */
export async function llamaServerSynthesizeNativeStream(
  settings: LlamaServerSettings,
  request: NativeSpeechRequest,
): Promise<LlamaServerSpeechStream> {
  return createSpeechStream(
    await native.llamaServerSynthesizeNativeStream(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  );
}

/** Native `/tts` stream with request-only speaker-reference audio. */
export async function llamaServerSynthesizeNativeStreamEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralNativeSpeechRequest,
): Promise<LlamaServerSpeechStream> {
  return createSpeechStream(
    await native.llamaServerSynthesizeNativeStreamEphemeral(
      JSON.stringify(settings),
      JSON.stringify(request),
    ),
  );
}

export class LlamaServerSpeechStream implements AsyncIterable<Uint8Array> {
  constructor(
    private readonly id: string,
    readonly info: SpeechStreamInfo,
  ) {}

  private finished = false;

  async nextChunk(): Promise<Uint8Array | undefined> {
    if (this.finished) return undefined;
    const item = await native.chatStreamNext(this.id);
    if (item === null) {
      this.finished = true;
      return undefined;
    }
    const chunk = JSON.parse(item) as { audio_base64: string };
    return Uint8Array.from(Buffer.from(chunk.audio_base64, "base64"));
  }

  async cancel(): Promise<void> {
    if (!this.finished) {
      native.chatStreamCancel(this.id);
      this.finished = true;
    }
  }

  close(): Promise<void> {
    return this.cancel();
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<Uint8Array> {
    try {
      while (true) {
        const chunk = await this.nextChunk();
        if (chunk === undefined) return;
        yield chunk;
      }
    } finally {
      await this.cancel();
    }
  }
}

/** Opens a live PCM16 session for ASR or realtime conversation. */
export async function llamaServerRealtimeStart(
  settings: LlamaServerSettings,
  request: RealtimeSessionRequest,
): Promise<LlamaServerRealtimeSession> {
  const id = await native.llamaServerRealtimeStart(
    JSON.stringify(settings),
    JSON.stringify(request),
  );
  return new LlamaServerRealtimeSession(id);
}

export class LlamaServerRealtimeSession {
  constructor(private readonly id: string) {}

  async sendAudio(pcm16Mono: Uint8Array): Promise<void> {
    await native.llamaServerRealtimeSend(
      this.id,
      JSON.stringify({
        op: "audio",
        audio_base64: Buffer.from(pcm16Mono).toString("base64"),
      }),
    );
  }

  async commitAudio(final = false): Promise<void> {
    await native.llamaServerRealtimeSend(
      this.id,
      JSON.stringify({ op: "commit", final }),
    );
  }

  async sendEvent(event: RealtimeEvent): Promise<void> {
    await native.llamaServerRealtimeSend(
      this.id,
      JSON.stringify({ op: "event", event }),
    );
  }

  async receive(): Promise<RealtimeEvent | undefined> {
    const event = await native.chatStreamNext(this.id);
    return event === null ? undefined : (JSON.parse(event) as RealtimeEvent);
  }

  async *events(): AsyncGenerator<RealtimeEvent> {
    while (true) {
      const event = await this.receive();
      if (event === undefined) return;
      yield event;
    }
  }

  async close(): Promise<void> {
    await native.llamaServerRealtimeSend(
      this.id,
      JSON.stringify({ op: "close" }),
    );
    while ((await native.chatStreamNext(this.id)) !== null) {
      /* drain queued events */
    }
  }
}

/** Complete through llama-server, sharing media handling with the Rust core. */
export async function llamaServerChatComplete(
  settings: LlamaServerSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.llamaServerChatComplete(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

export async function llamaServerChatCompleteEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): Promise<ChatCompletion> {
  const result = await native.llamaServerChatCompleteEphemeral(
    encodeMediaSettings(settings, mediaContext),
    JSON.stringify(request),
  );
  return parseChatValue<ChatCompletion>(result);
}

/**
 * Pull a backpressured stream from Rust. Returning early or aborting iteration
 * cancels the native task and drops its HTTP response body.
 */
export async function* chatStream(
  settings: OpenAiCompatibleSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.chatStreamStart(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

export async function* chatStreamEphemeral(
  settings: OpenAiCompatibleSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.chatStreamStartEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

/** Stream llama-server events; returning early cancels the underlying HTTP request. */
export async function* llamaServerChatStream(
  settings: LlamaServerSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.llamaServerChatStreamStart(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

export async function* llamaServerChatStreamEphemeral(
  settings: LlamaServerSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.llamaServerChatStreamStartEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

/** Stream a native provider; stopping iteration cancels the Rust HTTP request. */
export async function* nativeChatStream(
  settings: NativeChatSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.nativeChatStreamStart(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

export async function* nativeChatStreamEphemeral(
  settings: NativeChatSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.nativeChatStreamStartEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

/** Stream from an explicit fallback list; partial provider output is not replayed. */
export async function* fallbackChatStream(
  settings: FallbackChatSettings,
  request: ChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.fallbackChatStreamStart(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}

export async function* fallbackChatStreamEphemeral(
  settings: FallbackChatSettings,
  request: EphemeralChatRequest,
  mediaContext?: MediaExecutionContext,
): AsyncGenerator<ChatEvent> {
  const id = chatStreamId(
    await native.fallbackChatStreamStartEphemeral(
      encodeMediaSettings(settings, mediaContext),
      JSON.stringify(request),
    ),
  );
  try {
    for (;;) {
      const event = await native.chatStreamNext(id);
      if (event === null) return;
      yield parseChatValue<ChatEvent>(event);
    }
  } finally {
    native.chatStreamCancel(id);
  }
}
