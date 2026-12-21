"""Python API for the canonical Vectora Engine Rust implementation."""

from __future__ import annotations

import base64
import json
from collections.abc import AsyncIterator, Mapping, MutableMapping, Sequence
from dataclasses import dataclass
from typing import Any, Literal, NotRequired, Self, TypedDict

from . import _native

JsonObject = Mapping[str, Any]
OAuthStates = _native.OAuthStates


@dataclass(frozen=True, slots=True)
class MediaExecutionContext:
    """Temporary assets keyed by the consumer's opaque asset IDs."""

    assets: Mapping[str, bytes]
    max_media_bytes: int | None = None
    max_total_media_bytes: int | None = None
    max_media_parts: int | None = None
    provider_limits: Sequence[Mapping[str, Any]] = ()
    gateway_metadata: Sequence[Mapping[str, Any]] = ()


@dataclass(frozen=True, slots=True)
class EphemeralChatRequest:
    """Explicit in-memory-only envelope for requests containing inline bytes."""

    request: JsonObject
    contract_version: int = 1


def _ephemeral_request_json(request: EphemeralChatRequest | JsonObject) -> str:
    value = (
        request
        if isinstance(request, EphemeralChatRequest)
        else EphemeralChatRequest(request)
    )
    return json.dumps(
        {"contract_version": value.contract_version, "request": value.request},
        separators=(",", ":"),
    )


def _media_settings(
    settings: JsonObject, explicit: MediaExecutionContext | None
) -> str:
    payload = dict(settings)
    default = payload.pop("media_context", None)
    context: Any = explicit if explicit is not None else default
    if context is not None:
        assets = (
            context.assets
            if isinstance(context, MediaExecutionContext)
            else context["assets"]
        )
        limit = (
            context.max_media_bytes
            if isinstance(context, MediaExecutionContext)
            else context.get("max_media_bytes")
        )
        total_limit = (
            context.max_total_media_bytes
            if isinstance(context, MediaExecutionContext)
            else context.get("max_total_media_bytes")
        )
        parts_limit = (
            context.max_media_parts
            if isinstance(context, MediaExecutionContext)
            else context.get("max_media_parts")
        )
        encoded: dict[str, str] = {}
        for asset_id, data in assets.items():
            if not isinstance(data, (bytes, bytearray, memoryview)):
                raise TypeError(f"media asset {asset_id!r} must be bytes-like")
            encoded[asset_id] = base64.b64encode(data).decode("ascii")
        media_payload: dict[str, Any] = {"assets": encoded}
        provider_limits = (
            context.provider_limits
            if isinstance(context, MediaExecutionContext)
            else context.get("provider_limits", ())
        )
        if provider_limits:
            media_payload["provider_limits"] = list(provider_limits)
        gateway_metadata = (
            context.gateway_metadata
            if isinstance(context, MediaExecutionContext)
            else context.get("gateway_metadata", ())
        )
        if gateway_metadata:
            media_payload["gateway_metadata"] = list(gateway_metadata)
        if limit is not None:
            media_payload["max_media_bytes"] = limit
        if total_limit is not None:
            media_payload["max_total_media_bytes"] = total_limit
        if parts_limit is not None:
            media_payload["max_media_parts"] = parts_limit
        payload["media_context"] = media_payload
    return json.dumps(payload, separators=(",", ":"))


def validate_storage_selection(selection: JsonObject) -> dict[str, Any]:
    """Validate independent storage choices; this does not open any adapter."""
    return json.loads(_native.storage_validate_selection(json.dumps(selection)))


def storage_capabilities(selection: JsonObject) -> dict[str, Any]:
    """Describe the adapters behind a selection; no service is contacted."""
    return json.loads(_native.storage_capabilities(json.dumps(selection)))


ServicesLibraryKind = Literal["skills", "mcp", "memory-buckets"]


class ServicesCatalogConfig(TypedDict):
    base_url: str
    token: str
    account_id: str
    scope: str
    directory: str


class ServicesCatalogRead(TypedDict):
    operation: Literal["account", "organizations", "installed"]


class ServicesCatalogList(TypedDict):
    operation: Literal["list"]
    kind: ServicesLibraryKind
    query: NotRequired[str | None]


class ServicesCatalogInstall(TypedDict):
    operation: Literal["install"]
    kind: ServicesLibraryKind
    slug: str
    version: str


ServicesCatalogOperation = (
    ServicesCatalogRead | ServicesCatalogList | ServicesCatalogInstall
)


async def services_catalog(
    config: ServicesCatalogConfig, operation: ServicesCatalogOperation
) -> Any:
    """Access the Services catalog using an explicitly identified account and cache."""
    return json.loads(
        await _native.services_catalog(json.dumps(config), json.dumps(operation))
    )


async def graph_store_operation(config: JsonObject, operation: JsonObject) -> Any:
    """Run a portable graph operation or parameterized FalkorDB Cypher query."""
    return json.loads(
        await _native.graph_store_operation(json.dumps(config), json.dumps(operation))
    )


async def vector_store_upsert(
    config: JsonObject, collection: str, record: JsonObject
) -> None:
    """Upsert a scoped vector record in the selected LanceDB or Qdrant adapter."""
    await _native.vector_store_upsert(
        json.dumps(config), collection, json.dumps(record)
    )


async def vector_store_search(
    config: JsonObject,
    collection: str,
    scope: str,
    vector: Sequence[float],
    limit: int = 10,
) -> list[dict[str, Any]]:
    """Search a scope; scores are cosine similarities and higher is closer."""
    return json.loads(
        await _native.vector_store_search(
            json.dumps(config), collection, scope, list(vector), limit
        )
    )


async def vector_store_search_filtered(
    config: JsonObject,
    collection: str,
    scope: str,
    vector: Sequence[float],
    metadata_filter: JsonObject | None,
    limit: int = 10,
) -> list[dict[str, Any]]:
    """Search within scope using the portable metadata-filter expression."""
    return json.loads(
        await _native.vector_store_search_filtered(
            json.dumps(config),
            collection,
            scope,
            list(vector),
            limit,
            None if metadata_filter is None else json.dumps(metadata_filter),
        )
    )


async def vector_store_delete(
    config: JsonObject, collection: str, scope: str, record_id: int
) -> None:
    """Delete one vector record without crossing its scope."""
    await _native.vector_store_delete(json.dumps(config), collection, scope, record_id)


async def kv_store_put(
    config: JsonObject, key: str, value: Any, ttl_seconds: int | None = None
) -> None:
    """Persist JSON in Redis or NATS KV with an optional per-key TTL."""
    await _native.kv_store_put(json.dumps(config), key, json.dumps(value), ttl_seconds)


async def kv_store_get(config: JsonObject, key: str) -> Any:
    """Read JSON from the selected KV adapter, returning None when absent."""
    return json.loads(await _native.kv_store_get(json.dumps(config), key))


async def kv_store_get_with_revision(
    config: JsonObject, key: str
) -> dict[str, Any] | None:
    """Read the value and its opaque revision, or None when absent."""
    return json.loads(await _native.kv_store_get_with_revision(json.dumps(config), key))


async def kv_store_compare_and_set(
    config: JsonObject,
    key: str,
    revision: str,
    value: Any,
    ttl_seconds: int | None = None,
) -> bool:
    """Replace a live value if its revision still matches."""
    return await _native.kv_store_compare_and_set(
        json.dumps(config), key, revision, json.dumps(value), ttl_seconds
    )


async def kv_store_increment(
    config: JsonObject, key: str, delta: int, ttl_seconds: int | None = None
) -> int:
    """Atomically add to a JSON integer, starting at zero for an absent key."""
    return await _native.kv_store_increment(json.dumps(config), key, delta, ttl_seconds)


async def kv_watch_open(config: JsonObject, prefix: str = "") -> str:
    """Subscribe to live changes for a literal prefix."""
    return await _native.kv_watch_open(json.dumps(config), prefix)


async def kv_watch_receive(
    watch_id: str, timeout_ms: int = 30_000
) -> dict[str, Any] | None:
    """Wait for a key change, returning None on timeout or concurrent close."""
    return json.loads(await _native.kv_watch_receive(watch_id, timeout_ms))


async def kv_watch_close(watch_id: str) -> None:
    """Close a KV watch and release its subscription."""
    await _native.kv_watch_close(watch_id)


async def kv_store_delete(config: JsonObject, key: str) -> None:
    """Remove a key from the selected KV namespace."""
    await _native.kv_store_delete(json.dumps(config), key)


async def kv_store_list_keys(
    config: JsonObject, prefix: str = "", limit: int = 100
) -> list[str]:
    """List distinct keys matching a literal prefix in ascending order."""
    return await _native.kv_store_list_keys(json.dumps(config), prefix, limit)


async def queue_enqueue(config: JsonObject, payload: bytes) -> str:
    """Enqueue bytes using the configured durable queue adapter."""
    return await _native.queue_enqueue(json.dumps(config), json.dumps(list(payload)))


async def queue_enqueue_idempotent(
    config: JsonObject, payload: bytes, idempotency_key: str
) -> str:
    """Enqueue once per idempotency key within QueueConfig's configured window (default 120 seconds)."""
    return await _native.queue_enqueue_idempotent(
        json.dumps(config), json.dumps(list(payload)), idempotency_key
    )


async def queue_replay_after(
    config: JsonObject, cursor: dict[str, Any] | None = None, limit: int = 100
) -> dict[str, Any]:
    """Read retained queue history without changing consumer offsets."""
    result = json.loads(
        await _native.queue_replay_after(json.dumps(config), json.dumps(cursor), limit)
    )
    for record in result["records"]:
        record["payload"] = bytes(record["payload"])
    return result


async def queue_receive(
    config: JsonObject, consumer: str, group: str, timeout_ms: int = 30_000
) -> dict[str, Any] | None:
    """Receive one durable delivery; call queue_ack after processing it."""
    result = json.loads(
        await _native.queue_receive(json.dumps(config), consumer, group, timeout_ms)
    )
    if result is not None:
        result["payload"] = bytes(result["payload"])
    return result


async def queue_receive_dead_letter(
    config: JsonObject, consumer: str, group: str, timeout_ms: int = 30_000
) -> dict[str, Any] | None:
    """Receive a failed job from the recoverable dead-letter queue."""
    result = json.loads(
        await _native.queue_receive_dead_letter(
            json.dumps(config), consumer, group, timeout_ms
        )
    )
    if result is not None:
        result["payload"] = bytes(result["payload"])
    return result


async def queue_ack(delivery_id: str) -> None:
    """Acknowledge a delivery previously returned by queue_receive."""
    await _native.queue_ack(delivery_id)


async def queue_nack(delivery_id: str, delay_ms: int = 0) -> None:
    """Reject a delivery and schedule redelivery within the visibility timeout."""
    await _native.queue_nack(delivery_id, delay_ms)


def queue_release(delivery_id: str) -> None:
    """Drop the local delivery handle without ACK; provider redelivery follows its visibility timeout."""
    _native.queue_release(delivery_id)


async def pubsub_publish(config: JsonObject, topic: str, payload: bytes) -> None:
    """Publish an ephemeral byte message."""
    await _native.pubsub_publish(json.dumps(config), topic, json.dumps(list(payload)))


async def pubsub_subscribe(config: JsonObject, topic: str) -> str:
    """Create a process-local subscription and return its handle."""
    return await _native.pubsub_subscribe(json.dumps(config), topic)


async def pubsub_subscribe_pattern(config: JsonObject, pattern: str) -> str:
    """Subscribe using `*` for one dot-delimited segment and final `>` for many."""
    return await _native.pubsub_subscribe_pattern(json.dumps(config), pattern)


async def pubsub_receive(
    subscription_id: str, timeout_ms: int = 30_000
) -> bytes | None:
    """Receive one ephemeral message, or return None when the timeout expires."""
    result = json.loads(await _native.pubsub_receive(subscription_id, timeout_ms))
    return bytes(result) if result is not None else None


def pubsub_unsubscribe(subscription_id: str) -> None:
    """Drop and close a process-local pub/sub subscription."""
    _native.pubsub_unsubscribe(subscription_id)


async def sqlite_ledger_append(path: str, event: JsonObject) -> dict[str, Any]:
    """Append an event; the caller must authorize scope and redact payloads."""
    return json.loads(await _native.sqlite_ledger_append(path, json.dumps(event)))


async def sqlite_ledger_append_checkpointed(
    path: str, event: JsonObject, checkpoint_id: str, state: JsonObject
) -> dict[str, Any]:
    """Atomically append an event and an immutable recovery snapshot."""
    return json.loads(
        await _native.sqlite_ledger_append_checkpointed(
            path, json.dumps(event), checkpoint_id, json.dumps(state)
        )
    )


async def sqlite_model_tool_loop_start(
    path: str,
    scope: str,
    run_id: str,
    turn_id: str,
    settings: JsonObject | None,
    operation_id: str,
) -> dict[str, Any]:
    """Persist a new loop before the host sends its first model request."""
    return json.loads(
        await _native.sqlite_model_tool_loop_start(
            path,
            scope,
            run_id,
            turn_id,
            json.dumps(settings or {}),
            operation_id,
        )
    )


async def sqlite_model_tool_loop_load(
    path: str, scope: str, run_id: str, turn_id: str
) -> dict[str, Any] | None:
    """Load and validate the latest durable loop snapshot."""
    result = await _native.sqlite_model_tool_loop_load(path, scope, run_id, turn_id)
    return json.loads(result) if result is not None else None


async def sqlite_model_tool_loop_accept_model_turn(
    path: str,
    scope: str,
    state: JsonObject,
    completion: JsonObject,
    dispatch: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Persist the model decision before exposing any tool action to the host."""
    result = await _native.sqlite_model_tool_loop_accept_model_turn(
        path,
        scope,
        json.dumps(state),
        json.dumps(completion),
        json.dumps(dispatch),
        operation_id,
    )
    return json.loads(result)


async def sqlite_model_tool_loop_submit_tool_result(
    path: str,
    scope: str,
    state: JsonObject,
    result: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Persist an adapter result before the host continues the model loop."""
    encoded = await _native.sqlite_model_tool_loop_submit_tool_result(
        path, scope, json.dumps(state), json.dumps(result), operation_id
    )
    return json.loads(encoded)


async def sqlite_model_tool_loop_recover(
    path: str,
    scope: str,
    state: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Persist recovery-required state without replaying unresolved tools."""
    encoded = await _native.sqlite_model_tool_loop_recover(
        path, scope, json.dumps(state), operation_id
    )
    return json.loads(encoded)


async def sqlite_model_tool_loop_cancel(
    path: str,
    scope: str,
    state: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Persist loop cancellation before the host interrupts active adapters."""
    encoded = await _native.sqlite_model_tool_loop_cancel(
        path, scope, json.dumps(state), operation_id
    )
    return json.loads(encoded)


async def sqlite_model_tool_loop_reconcile_tool_result(
    path: str,
    scope: str,
    state: JsonObject,
    result: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Persist a host-reconciled effect before continuing the loop."""
    encoded = await _native.sqlite_model_tool_loop_reconcile_tool_result(
        path, scope, json.dumps(state), json.dumps(result), operation_id
    )
    return json.loads(encoded)


async def sqlite_model_tool_loop_verify(
    path: str,
    scope: str,
    state: JsonObject,
    report: JsonObject,
    policy: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Evaluate and durably attach gate evidence to a completed model/tool loop."""
    encoded = await _native.sqlite_model_tool_loop_verify(
        path,
        scope,
        json.dumps(state, separators=(",", ":")),
        json.dumps(report, separators=(",", ":")),
        json.dumps(policy, separators=(",", ":")),
        operation_id,
    )
    return json.loads(encoded)


async def resilient_ledger_append(
    path: str, event: JsonObject, postgres_url: str | None = None
) -> dict[str, Any]:
    """Commit to SQLite first and mirror to PostgreSQL when configured/available."""
    return json.loads(
        await _native.resilient_ledger_append(path, postgres_url, json.dumps(event))
    )


async def resilient_ledger_flush_outbox(
    path: str, limit: int = 100, postgres_url: str | None = None
) -> int:
    """Retry up to ``limit`` SQLite outbox events in PostgreSQL, if configured."""
    encoded = await _native.resilient_ledger_flush_outbox(path, postgres_url, limit)
    return json.loads(encoded)


async def resilient_ledger_rebuild_projection(
    path: str, postgres_url: str | None = None
) -> dict[str, Any]:
    """Rebuild and verify the PostgreSQL projection from SQLite; pause writers first."""
    return json.loads(
        await _native.resilient_ledger_rebuild_projection(path, postgres_url)
    )


async def resilient_ledger_pending_count(path: str) -> int:
    """Count locally committed ledger events that PostgreSQL has not projected."""
    return json.loads(await _native.resilient_ledger_pending_count(path))


async def sqlite_reserve_run(path: str, reservation: JsonObject) -> dict[str, Any]:
    """Reserve an idempotent run; the host authorizes and redacts input."""
    return json.loads(await _native.sqlite_reserve_run(path, json.dumps(reservation)))


async def sqlite_admit_run(
    path: str, reservation: JsonObject, event: JsonObject
) -> dict[str, Any]:
    """Atomically reserve a run and append an event to its thread ledger."""
    return json.loads(
        await _native.sqlite_admit_run(path, json.dumps(reservation), json.dumps(event))
    )


async def sqlite_run_admit(
    path: str, scope: str, identity: JsonObject, request: JsonObject
) -> dict[str, Any]:
    """Atomically reserve a run and persist its planned lifecycle state."""
    return json.loads(
        await _native.sqlite_run_admit(
            path, scope, json.dumps(identity), json.dumps(request)
        )
    )


def host_identity_contract_version() -> int:
    """Return the version of the host supplied identity and grant contract."""
    return _native.host_identity_contract_version()


def validate_host_identity_context(
    context: JsonObject, *, now_ms: int
) -> dict[str, Any]:
    """Validate host-authenticated context structure and freshness only."""
    return json.loads(
        _native.validate_host_identity_context(
            json.dumps(context, separators=(",", ":")), now_ms
        )
    )


def conversation_event_contract_version() -> int:
    """Return the version of the canonical conversation event contract."""
    return _native.conversation_event_contract_version()


def validate_conversation_event(event: JsonObject) -> dict[str, Any]:
    """Validate a transport-independent event using the canonical Rust core."""
    return json.loads(
        _native.validate_conversation_event(json.dumps(event, separators=(",", ":")))
    )


def conversation_store_contract_version() -> int:
    """Return the version of the durable conversation log contract."""
    return _native.conversation_store_contract_version()


async def sqlite_conversation_append_event(
    path: str, scope: str, draft: JsonObject
) -> dict[str, Any]:
    """Append a conversation event; the store assigns the sequence.

    Retrying a draft with the same ``event_id`` and content is idempotent.
    """
    return json.loads(
        await _native.sqlite_conversation_append_event(
            path, scope, json.dumps(draft, separators=(",", ":"))
        )
    )


async def sqlite_conversation_history(
    path: str,
    scope: str,
    conversation_id: str,
    *,
    cursor: JsonObject | None = None,
    limit: int = 100,
    tolerant: bool = False,
) -> dict[str, Any]:
    """Read one page of conversation history after an optional cursor.

    With ``tolerant=True`` missing sequences are reported in ``gaps`` instead
    of raising; the default fails on a gap.
    """
    return json.loads(
        await _native.sqlite_conversation_history(
            path,
            scope,
            conversation_id,
            None if cursor is None else json.dumps(cursor, separators=(",", ":")),
            limit,
            tolerant,
        )
    )


async def sqlite_conversation_cursor_after_event(
    path: str, scope: str, conversation_id: str, event_id: str
) -> dict[str, Any]:
    """Return the cursor that resumes right after a stored ``event_id``."""
    return json.loads(
        await _native.sqlite_conversation_cursor_after_event(
            path, scope, conversation_id, event_id
        )
    )


async def sqlite_run_sync_conversation_events(
    path: str,
    scope: str,
    conversation_id: str,
    run_id: str,
    *,
    timestamp_ms: int,
) -> list[dict[str, Any]]:
    """Mirror a run's durable history into a conversation, without duplicates.

    Returns only the events appended by this call; calling it again appends
    nothing until the run has new durable history.
    """
    return json.loads(
        await _native.sqlite_run_sync_conversation_events(
            path, scope, conversation_id, run_id, timestamp_ms
        )
    )


async def sqlite_run_load_latest(
    path: str, scope: str, run_id: str
) -> dict[str, Any] | None:
    """Load the latest persisted lifecycle state for a run."""
    encoded = await _native.sqlite_run_load_latest(path, scope, run_id)
    return json.loads(encoded) if encoded is not None else None


async def sqlite_run_transition(
    path: str,
    scope: str,
    state: JsonObject,
    next_status: str,
    operation_id: str,
) -> dict[str, Any]:
    """Persist one lifecycle transition using optimistic concurrency."""
    encoded = await _native.sqlite_run_transition(
        path, scope, json.dumps(state), next_status, operation_id
    )
    return json.loads(encoded)


async def sqlite_run_verify(
    path: str,
    scope: str,
    state: JsonObject,
    report: JsonObject,
    policy: JsonObject,
    operation_id: str,
) -> dict[str, Any]:
    """Persist verification evidence and its gate-driven lifecycle transition atomically."""
    encoded = await _native.sqlite_run_verify(
        path,
        scope,
        json.dumps(state, separators=(",", ":")),
        json.dumps(report, separators=(",", ":")),
        json.dumps(policy, separators=(",", ":")),
        operation_id,
    )
    return json.loads(encoded)


async def sqlite_save_checkpoint(path: str, checkpoint: JsonObject) -> dict[str, Any]:
    """Persist an immutable versioned checkpoint for an existing event."""
    return json.loads(
        await _native.sqlite_save_checkpoint(path, json.dumps(checkpoint))
    )


async def sqlite_latest_checkpoint(
    path: str, scope: str, aggregate: str
) -> dict[str, Any] | None:
    """Read the latest compatible checkpoint in an authorized scope."""
    return json.loads(await _native.sqlite_latest_checkpoint(path, scope, aggregate))


async def sqlite_ledger_read(
    path: str, scope: str, aggregate: str, *, after: int = 0, limit: int = 100
) -> list[dict[str, Any]]:
    """Read ordered events after a sequence in a trusted scope."""
    return json.loads(
        await _native.sqlite_ledger_read(path, scope, aggregate, after, limit)
    )


async def sqlite_ledger_backup_online(path: str, destination: str) -> dict[str, Any]:
    """Snapshot a live ledger while writers keep committing; never overwrites."""
    return json.loads(await _native.sqlite_ledger_backup_online(path, destination))


async def sqlite_ledger_backup_offline(path: str, destination: str) -> dict[str, Any]:
    """Copy a ledger the host has quiesced; fails with a busy error if a writer is active."""
    return json.loads(await _native.sqlite_ledger_backup_offline(path, destination))


async def sqlite_ledger_verify_backup(path: str) -> dict[str, Any]:
    """Check integrity and schema version of a ledger backup file."""
    return json.loads(await _native.sqlite_ledger_verify_backup(path))


async def sqlite_ledger_restore(
    backup: str, destination: str, *, replace: bool = False
) -> dict[str, Any]:
    """Restore a verified backup; the host must have stopped every writer.

    With ``replace`` the previous file is kept as ``<destination>.replaced``.
    """
    return json.loads(await _native.sqlite_ledger_restore(backup, destination, replace))


def assemble_turn(
    turn_id: str,
    events: Sequence[JsonObject],
    *,
    max_text_bytes: int = 4 * 1024 * 1024,
    max_tool_calls: int = 128,
    max_tool_argument_bytes: int = 1024 * 1024,
) -> dict[str, Any]:
    """Assemble a provider event sequence through the canonical Rust core."""
    settings = {
        "turn_id": turn_id,
        "max_text_bytes": max_text_bytes,
        "max_tool_calls": max_tool_calls,
        "max_tool_argument_bytes": max_tool_argument_bytes,
    }
    result = _native.chat_assemble_turn(
        json.dumps(settings, separators=(",", ":")),
        json.dumps(events, separators=(",", ":")),
    )
    return json.loads(result)


def import_skill_markdown(
    document: str, kind: Literal["skill", "recipe"] = "skill"
) -> dict[str, Any]:
    """Convert a SKILL.md document into a validated Engine package."""
    return dict(json.loads(_native.import_skill_markdown_json(document, kind)))


def import_vectora_oauth_variables(
    token_variable: str, variables: Mapping[str, str]
) -> dict[str, Any] | None:
    """Convert one authenticated account's legacy OAuth variables without storing them."""
    prefix = token_variable.removesuffix("_TOKEN")
    keys = (
        (token_variable, "GOOGLE_REFRESH_TOKEN", "GOOGLE_TOKEN_EXPIRES_AT")
        if token_variable == "GOOGLE_ACCESS_TOKEN"
        else (token_variable, prefix + "_REFRESH_TOKEN", prefix + "_EXPIRES_AT")
    )
    scoped = {key: variables[key] for key in keys if key in variables}
    result = json.loads(
        _native.import_vectora_oauth_variables_json(token_variable, json.dumps(scoped))
    )
    return None if result is None else dict(result)


def validate_installed_skills(
    candidates: Mapping[str, tuple[str, Mapping[str, str]]],
) -> list[str]:
    """Validate installed skill dependencies and return dependency order."""
    result = json.loads(_native.validate_installed_skills_json(json.dumps(candidates)))
    return list(result)


def run_contract_version() -> int:
    """Return the version of the experimental run lifecycle contract."""
    return _native.run_contract_version()


def create_run(identity: JsonObject) -> dict[str, Any]:
    """Create a validated planned run snapshot; persistence remains caller-owned."""
    result = _native.run_create(json.dumps(identity, separators=(",", ":")))
    return json.loads(result)


def transition_run(lifecycle: JsonObject, next_status: str) -> dict[str, Any]:
    """Apply a deterministic lifecycle transition to a run snapshot."""
    result = _native.run_transition(
        json.dumps(lifecycle, separators=(",", ":")), next_status
    )
    return json.loads(result)


def tool_contract_version() -> int:
    """Return the version of the consumer-provided tool contract."""
    return _native.tool_contract_version()


def tool_dispatch_contract_version() -> int:
    """Return the version of the prepared tool-dispatch batch contract."""
    return _native.tool_dispatch_contract_version()


def tool_policy_contract_version() -> int:
    """Return the version of the policy and approval contract."""
    return _native.tool_policy_contract_version()


async def sqlite_tool_policy_save(
    path: str,
    scope: str,
    run: JsonObject,
    snapshot: JsonObject,
    operation_id: str,
    now_ms: int,
) -> dict[str, Any]:
    """Persist the host-compiled policy snapshot before tool authorization."""
    encoded = await _native.sqlite_tool_policy_save(
        path, scope, json.dumps(run), json.dumps(snapshot), operation_id, now_ms
    )
    return json.loads(encoded)


async def sqlite_tool_policy_load(
    path: str,
    scope: str,
    run_id: str,
    turn_id: str,
) -> dict[str, Any] | None:
    """Load the latest durable policy snapshot and its approval receipts."""
    encoded = await _native.sqlite_tool_policy_load(path, scope, run_id, turn_id)
    return json.loads(encoded) if encoded is not None else None


async def sqlite_tool_policy_authorize(
    path: str,
    scope: str,
    state: JsonObject,
    run: JsonObject,
    completion: JsonObject,
    contracts: Sequence[JsonObject],
    settings: JsonObject,
    operation_id: str,
    now_ms: int,
) -> dict[str, Any]:
    """Persist approval requests before returning a policy evaluation."""
    encoded = await _native.sqlite_tool_policy_authorize(
        path,
        scope,
        json.dumps(state),
        json.dumps(run),
        json.dumps(completion),
        json.dumps(contracts),
        json.dumps(settings),
        operation_id,
        now_ms,
    )
    return json.loads(encoded)


async def sqlite_tool_policy_record_approval(
    path: str,
    scope: str,
    state: JsonObject,
    request: JsonObject,
    grant: JsonObject,
    operation_id: str,
    now_ms: int,
) -> dict[str, Any]:
    """Persist a host-authenticated receipt bound to a pending request."""
    encoded = await _native.sqlite_tool_policy_record_approval(
        path,
        scope,
        json.dumps(state),
        json.dumps(request),
        json.dumps(grant),
        operation_id,
        now_ms,
    )
    return json.loads(encoded)


def prepare_tool_dispatch(
    lifecycle: JsonObject,
    completion: JsonObject,
    contracts: Sequence[JsonObject],
    *,
    max_calls_per_turn: int = 32,
) -> dict[str, Any]:
    """Validate tool calls against Rust contracts and trusted run capabilities."""
    settings = {"max_calls_per_turn": max_calls_per_turn}
    result = _native.prepare_tool_dispatch_json(
        json.dumps(lifecycle, separators=(",", ":")),
        json.dumps(completion, separators=(",", ":")),
        json.dumps(contracts, separators=(",", ":")),
        json.dumps(settings, separators=(",", ":")),
    )
    return json.loads(result)


def authorize_tool_dispatch(
    lifecycle: JsonObject,
    completion: JsonObject,
    contracts: Sequence[JsonObject],
    snapshot: JsonObject,
    grants: Sequence[JsonObject] = (),
    *,
    now_ms: int,
    max_calls_per_turn: int = 32,
) -> dict[str, Any]:
    """Evaluate a tool batch against a run-bound policy before execution.

    The host must authenticate approval receipts before passing them here.
    """
    result = _native.authorize_tool_dispatch_json(
        json.dumps(lifecycle, separators=(",", ":")),
        json.dumps(completion, separators=(",", ":")),
        json.dumps(contracts, separators=(",", ":")),
        json.dumps({"max_calls_per_turn": max_calls_per_turn}, separators=(",", ":")),
        json.dumps(snapshot, separators=(",", ":")),
        json.dumps(grants, separators=(",", ":")),
        now_ms,
    )
    return json.loads(result)


def authorize_tool_dispatch_with_identity(
    lifecycle: JsonObject,
    completion: JsonObject,
    contracts: Sequence[JsonObject],
    snapshot: JsonObject,
    identity: JsonObject,
    approvals: Sequence[JsonObject] = (),
    *,
    now_ms: int,
    max_calls_per_turn: int = 32,
) -> dict[str, Any]:
    """Fail closed unless authenticated host grants cover the tool batch."""
    result = _native.authorize_tool_dispatch_with_identity_json(
        json.dumps(lifecycle, separators=(",", ":")),
        json.dumps(completion, separators=(",", ":")),
        json.dumps(contracts, separators=(",", ":")),
        json.dumps({"max_calls_per_turn": max_calls_per_turn}, separators=(",", ":")),
        json.dumps(snapshot, separators=(",", ":")),
        json.dumps(approvals, separators=(",", ":")),
        json.dumps(identity, separators=(",", ":")),
        now_ms,
    )
    return json.loads(result)


def tool_chat_definitions(contracts: Sequence[JsonObject]) -> list[dict[str, Any]]:
    """Build provider-visible tool schemas from validated Rust contracts."""
    result = _native.tool_chat_definitions_json(
        json.dumps(contracts, separators=(",", ":"))
    )
    return json.loads(result)


def validate_tool_result_output(contract: JsonObject, result: JsonObject) -> None:
    """Validate output against its tool schema before persistence or model exposure."""
    _native.validate_tool_result_output_json(
        json.dumps(contract, separators=(",", ":")),
        json.dumps(result, separators=(",", ":")),
    )


def model_tool_loop_contract_version() -> int:
    """Return the version of the in-memory model/tool loop contract."""
    return _native.model_tool_loop_contract_version()


def tool_result_contract_version() -> int:
    """Return the version of the typed tool result contract."""
    return _native.tool_result_contract_version()


def tool_result_to_chat_message(result: JsonObject) -> dict[str, Any]:
    """Convert a typed tool result into a chat message via the Rust core."""
    encoded = _native.tool_result_to_chat_message(
        json.dumps(result, separators=(",", ":"))
    )
    return json.loads(encoded)


def start_model_tool_loop(
    run_id: str,
    turn_id: str,
    settings: JsonObject | None = None,
) -> dict[str, Any]:
    """Create a validated model/tool loop snapshot; durability remains caller-owned."""
    result = _native.model_tool_loop_start(
        run_id,
        turn_id,
        json.dumps(settings or {}, separators=(",", ":")),
    )
    return json.loads(result)


def accept_model_turn(
    state: JsonObject,
    completion: JsonObject,
    dispatch: JsonObject,
) -> dict[str, Any]:
    """Validate a model turn and produce the next adapter-facing loop action."""
    result = _native.model_tool_loop_accept_model_turn(
        json.dumps(state, separators=(",", ":")),
        json.dumps(completion, separators=(",", ":")),
        json.dumps(dispatch, separators=(",", ":")),
    )
    return json.loads(result)


def submit_tool_result(state: JsonObject, result: JsonObject) -> dict[str, Any]:
    """Submit one correlated adapter result and advance the loop state."""
    encoded = _native.model_tool_loop_submit_tool_result(
        json.dumps(state, separators=(",", ":")),
        json.dumps(result, separators=(",", ":")),
    )
    return json.loads(encoded)


def evidence_gate_contract_version() -> int:
    """Return the version of verification evidence and gate contracts."""
    return _native.evidence_gate_contract_version()


def evaluate_verification(report: JsonObject, policy: JsonObject) -> dict[str, Any]:
    """Evaluate required checks without treating missing work as success."""
    encoded = _native.evaluate_verification_json(
        json.dumps(report, separators=(",", ":")),
        json.dumps(policy, separators=(",", ":")),
    )
    return json.loads(encoded)


def recover_model_tool_loop(state: JsonObject) -> dict[str, Any]:
    """Mark pending calls for explicit reconciliation; no tool is replayed."""
    encoded = _native.model_tool_loop_recover(json.dumps(state, separators=(",", ":")))
    return json.loads(encoded)


def cancel_model_tool_loop(state: JsonObject) -> dict[str, Any]:
    """Request cancellation and return pending adapter calls for host interruption."""
    encoded = _native.model_tool_loop_cancel(json.dumps(state, separators=(",", ":")))
    return json.loads(encoded)


def reconcile_tool_result(state: JsonObject, result: JsonObject) -> dict[str, Any]:
    """Record a host-confirmed outcome for an interrupted tool call."""
    encoded = _native.model_tool_loop_reconcile_tool_result(
        json.dumps(state, separators=(",", ":")),
        json.dumps(result, separators=(",", ":")),
    )
    return json.loads(encoded)


def chat_contract_version() -> int:
    """Return the version of the shared chat contract."""
    return _native.chat_contract_version()


def embedding_contract_version() -> int:
    """Return the version of the shared embedding contract."""
    return _native.embedding_contract_version()


def rerank_contract_version() -> int:
    """Return the version of the shared rerank contract."""
    return _native.rerank_contract_version()


def transcription_contract_version() -> int:
    """Return the version of the shared batch transcription contract."""
    return _native.transcription_contract_version()


def image_generation_contract_version() -> int:
    """Return the version of the shared image generation contract."""
    return _native.image_generation_contract_version()


async def generate_image(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Generate images; return ephemeral bytes by default.

    ``store_in_media_context`` writes assets into the caller-owned mutable map.
    """
    payload = dict(settings)
    configured_context = payload.pop("media_context", None)
    context: Any = media_context if media_context is not None else configured_context
    if request.get("output_mode", "return_bytes") == "store_in_media_context":
        if context is None:
            raise ValueError("store_in_media_context requires a media context")
        assets = (
            context.assets
            if isinstance(context, MediaExecutionContext)
            else context.get("assets")
        )
        if not isinstance(assets, MutableMapping):
            raise TypeError("store_in_media_context requires a mutable assets mapping")
    if context is not None:
        payload["media_context"] = context
    result = await _native.generate_image(
        _media_settings(payload, None),
        json.dumps(
            {"contract_version": image_generation_contract_version(), **request},
            separators=(",", ":"),
        ),
    )
    envelope = json.loads(result)
    for asset in envelope["stored_assets"]:
        if context is None:
            raise RuntimeError("generated assets returned without a media context")
        assets = (
            context.assets
            if isinstance(context, MediaExecutionContext)
            else context["assets"]
        )
        if not isinstance(assets, MutableMapping):
            raise TypeError("store_in_media_context requires a mutable assets mapping")
        assets[asset["asset_id"]] = base64.b64decode(
            asset["bytes_base64"], validate=True
        )
    response = envelope["response"]
    for image in response["images"]:
        if "bytes" in image:
            image["bytes"] = bytes(image["bytes"])
    return response


async def embed(settings: JsonObject, request: JsonObject) -> dict[str, Any]:
    """Create embeddings with the canonical Rust provider implementation."""
    result = await _native.embed(
        json.dumps(settings, separators=(",", ":")),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def fallback_embed(settings: JsonObject, request: JsonObject) -> dict[str, Any]:
    """Create embeddings using caller-ordered quota fallback candidates."""
    result = await _native.fallback_embed(
        json.dumps(settings, separators=(",", ":")),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def rerank(settings: JsonObject, request: JsonObject) -> dict[str, Any]:
    """Rerank documents and return provider-ranked indices and scores."""
    result = await _native.rerank(
        json.dumps(settings, separators=(",", ":")),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def fallback_rerank(settings: JsonObject, request: JsonObject) -> dict[str, Any]:
    """Rerank using caller-ordered quota fallback candidates."""
    result = await _native.fallback_rerank(
        json.dumps(settings, separators=(",", ":")),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def transcribe_ephemeral(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Transcribe one consumer-owned temporary audio/video asset."""
    result = await _native.transcribe_ephemeral(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def chat_complete(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Complete a chat request using the Rust transport."""
    result = await _native.chat_complete(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def chat_complete_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Send an explicitly transient request that may contain Inline bytes/data URLs."""
    return json.loads(
        await _native.chat_complete_ephemeral(
            _media_settings(settings, media_context), _ephemeral_request_json(request)
        )
    )


async def llama_server_health(settings: JsonObject) -> dict[str, Any]:
    """Probe the llama.cpp server `/health` endpoint."""
    return json.loads(
        await _native.llama_server_health(_media_settings(settings, None))
    )


async def llama_server_embed(
    settings: JsonObject, request: JsonObject
) -> dict[str, Any]:
    """Create text embeddings through llama-server `/v1/embeddings`."""
    return json.loads(
        await _native.llama_server_embed(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


async def llama_server_embed_ephemeral(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext,
) -> dict[str, Any]:
    """Create multimodal embeddings from consumer-owned transient assets."""
    return json.loads(
        await _native.llama_server_embed_ephemeral(
            _media_settings(settings, media_context),
            json.dumps(request, separators=(",", ":")),
        )
    )


async def llama_server_rerank_ephemeral(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext,
) -> dict[str, Any]:
    """Rerank text and consumer-owned image assets in a transient request."""
    return json.loads(
        await _native.llama_server_rerank_ephemeral(
            _media_settings(settings, media_context),
            json.dumps(request, separators=(",", ":")),
        )
    )


async def llama_server_models(settings: JsonObject) -> dict[str, Any]:
    """Return raw model metadata from the llama-server `/v1/models` endpoint."""
    return json.loads(
        await _native.llama_server_models(_media_settings(settings, None))
    )


def llama_server_model_media_capabilities(model: JsonObject) -> dict[str, Any]:
    """Map one `/v1/models` entry into media context gateway metadata."""
    return json.loads(
        _native.llama_server_model_media_capabilities(
            json.dumps(model, separators=(",", ":"))
        )
    )


async def llama_server_decide(
    settings: JsonObject, request: JsonObject
) -> dict[str, Any]:
    """Answer a media-free, persistable request via `/v1/systemone`."""
    return json.loads(
        await _native.llama_server_decide(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


async def llama_server_decide_ephemeral(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Send a transient decision request with image/audio data URLs."""
    return json.loads(
        await _native.llama_server_decide_ephemeral(
            _media_settings(settings, media_context),
            json.dumps(request, separators=(",", ":")),
        )
    )


async def laya_health(settings: JsonObject) -> dict[str, Any]:
    """Probe the standalone Laya server `/health` endpoint."""
    return json.loads(
        await _native.laya_health(json.dumps(settings, separators=(",", ":")))
    )


async def decision_evaluate(
    config: JsonObject, purpose: str, request: JsonObject
) -> dict[str, Any]:
    """Evaluate a decision using the shared Engine policy."""
    return json.loads(
        await _native.decision_evaluate(
            json.dumps(config, separators=(",", ":")),
            json.dumps(purpose),
            json.dumps(request, separators=(",", ":")),
        )
    )


async def laya_decide(settings: JsonObject, request: JsonObject) -> dict[str, Any]:
    """Run a typed text decision through Laya's native `/v1/systemone` API."""
    return json.loads(
        await _native.laya_decide(
            json.dumps(settings, separators=(",", ":")),
            json.dumps(request, separators=(",", ":")),
        )
    )


def _speech_response(value: str) -> dict[str, Any]:
    result = json.loads(value)
    result["audio"] = base64.b64decode(result.pop("audio_base64"), validate=True)
    return result


async def llama_server_synthesize(
    settings: JsonObject, request: JsonObject
) -> dict[str, Any]:
    """Synthesize buffered audio with the llama-server OpenAI-compatible route."""
    return _speech_response(
        await _native.llama_server_synthesize(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


async def llama_server_synthesize_native(
    settings: JsonObject, request: JsonObject
) -> dict[str, Any]:
    """Use native `/tts` controls; binary output is returned as Python bytes."""
    return _speech_response(
        await _native.llama_server_synthesize_native(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


async def llama_server_synthesize_native_ephemeral(
    settings: JsonObject, request: JsonObject
) -> dict[str, Any]:
    """Use `/tts` with transient base64 speaker-reference audio."""
    return _speech_response(
        await _native.llama_server_synthesize_native_ephemeral(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


class LlamaServerSpeechStream:
    """Incremental TTS response; iteration yields bounded audio byte chunks."""

    def __init__(self, session_id: str, info: dict[str, Any]) -> None:
        self._id = session_id
        self.content_type = info["content_type"]
        self.format = info["format"]
        self.sample_rate_hz = info.get("sample_rate_hz")
        self._closed = False

    async def receive(self) -> bytes | None:
        if self._closed:
            return None
        item = await _native.chat_stream_next(self._id)
        if item is None:
            self._closed = True
            return None
        return base64.b64decode(json.loads(item)["audio_base64"], validate=True)

    async def __anext__(self) -> bytes:
        chunk = await self.receive()
        if chunk is None:
            raise StopAsyncIteration
        return chunk

    def __aiter__(self) -> LlamaServerSpeechStream:
        return self

    async def close(self) -> None:
        if not self._closed:
            _native.chat_stream_cancel(self._id)
            self._closed = True

    async def __aenter__(self) -> Self:
        return self

    async def __aexit__(self, *_: object) -> None:
        await self.close()


def _speech_stream(value: str) -> LlamaServerSpeechStream:
    result = json.loads(value)
    return LlamaServerSpeechStream(result["id"], result["info"])


async def llama_server_synthesize_stream(
    settings: JsonObject, request: JsonObject
) -> LlamaServerSpeechStream:
    """Stream `/v1/audio/speech` as bounded `bytes` chunks."""
    return _speech_stream(
        await _native.llama_server_synthesize_stream(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


async def llama_server_synthesize_native_stream(
    settings: JsonObject, request: JsonObject
) -> LlamaServerSpeechStream:
    """Stream native `/tts` output without accumulating the response."""
    return _speech_stream(
        await _native.llama_server_synthesize_native_stream(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


async def llama_server_synthesize_native_stream_ephemeral(
    settings: JsonObject, request: JsonObject
) -> LlamaServerSpeechStream:
    """Stream `/tts` with transient speaker-reference audio."""
    return _speech_stream(
        await _native.llama_server_synthesize_native_stream_ephemeral(
            _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
        )
    )


class LlamaServerRealtimeSession:
    """Live llama-server audio session; send mono PCM16 and consume JSON events."""

    def __init__(self, session_id: str) -> None:
        self._id = session_id
        self._closed = False

    async def send_audio(self, pcm16_mono: bytes) -> None:
        await _native.llama_server_realtime_send(
            self._id,
            json.dumps(
                {
                    "op": "audio",
                    "audio_base64": base64.b64encode(pcm16_mono).decode("ascii"),
                }
            ),
        )

    async def commit_audio(self, *, final: bool = False) -> None:
        await _native.llama_server_realtime_send(
            self._id, json.dumps({"op": "commit", "final": final})
        )

    async def send_event(self, event: JsonObject) -> None:
        await _native.llama_server_realtime_send(
            self._id, json.dumps({"op": "event", "event": event}, separators=(",", ":"))
        )

    async def receive(self) -> dict[str, Any] | None:
        event = await _native.chat_stream_next(self._id)
        return None if event is None else json.loads(event)

    async def events(self) -> AsyncIterator[dict[str, Any]]:
        while (event := await self.receive()) is not None:
            yield event

    async def close(self) -> None:
        if self._closed:
            return
        await _native.llama_server_realtime_send(self._id, '{"op":"close"}')
        while await _native.chat_stream_next(self._id) is not None:
            pass
        self._closed = True


async def llama_server_realtime_start(
    settings: JsonObject, request: JsonObject
) -> LlamaServerRealtimeSession:
    """Connect a persistent `/v1/realtime` session over a PCM16 mono stream."""
    session_id = await _native.llama_server_realtime_start(
        _media_settings(settings, None), json.dumps(request, separators=(",", ":"))
    )
    return LlamaServerRealtimeSession(session_id)


async def llama_server_chat_complete(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Complete a persistable chat request with the llama-server profile."""
    return json.loads(
        await _native.llama_server_chat_complete(
            _media_settings(settings, media_context),
            json.dumps(request, separators=(",", ":")),
        )
    )


async def llama_server_chat_complete_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Complete a transient request that may contain inline media bytes."""
    return json.loads(
        await _native.llama_server_chat_complete_ephemeral(
            _media_settings(settings, media_context), _ephemeral_request_json(request)
        )
    )


async def llama_server_chat_stream(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Yield llama-server chat events; closing the iterator cancels the request."""
    stream_id = await _native.llama_server_chat_stream_start(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def llama_server_chat_stream_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Stream transient llama-server requests, including in-memory assets."""
    stream_id = await _native.llama_server_chat_stream_start_ephemeral(
        _media_settings(settings, media_context), _ephemeral_request_json(request)
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def prepare_chat_content(
    provider: str,
    model: str,
    parts: Sequence[JsonObject],
    media_context: MediaExecutionContext,
) -> dict[str, Any]:
    """Prepare content manually with the Rust media capability resolver."""
    encoded_settings = json.loads(_media_settings({}, media_context))
    result = await _native.chat_prepare_content(
        provider,
        model,
        json.dumps(parts, separators=(",", ":")),
        json.dumps(encoded_settings["media_context"], separators=(",", ":")),
    )
    return json.loads(result)


async def native_chat_complete(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Call Anthropic, Gemini, Cohere, Ollama, or OpenAI Responses through Rust."""
    result = await _native.native_chat_complete(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def native_chat_complete_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Send transient inline media through a native provider adapter."""
    return json.loads(
        await _native.native_chat_complete_ephemeral(
            _media_settings(settings, media_context), _ephemeral_request_json(request)
        )
    )


async def chat_stream(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Yield Rust chat events; closing this iterator cancels the HTTP stream."""
    stream_id = await _native.chat_stream_start(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def chat_stream_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Stream a transient request that may contain inline media bytes."""
    stream_id = await _native.chat_stream_start_ephemeral(
        _media_settings(settings, media_context), _ephemeral_request_json(request)
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def native_chat_stream(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Yield native-provider events; closing this iterator cancels the request."""
    stream_id = await _native.native_chat_stream_start(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def native_chat_stream_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Stream transient inline media through a native provider adapter."""
    stream_id = await _native.native_chat_stream_start_ephemeral(
        _media_settings(settings, media_context), _ephemeral_request_json(request)
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def fallback_chat_complete(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Try caller-ordered eligible candidates using the Rust fallback policy."""
    result = await _native.fallback_chat_complete(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    return json.loads(result)


async def fallback_chat_complete_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> dict[str, Any]:
    """Use caller-ordered fallback with an explicitly transient media request."""
    return json.loads(
        await _native.fallback_chat_complete_ephemeral(
            _media_settings(settings, media_context), _ephemeral_request_json(request)
        )
    )


async def fallback_chat_stream(
    settings: JsonObject,
    request: JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Yield fallback stream events; partial output is never replayed."""
    stream_id = await _native.fallback_chat_stream_start(
        _media_settings(settings, media_context),
        json.dumps(request, separators=(",", ":")),
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


async def fallback_chat_stream_ephemeral(
    settings: JsonObject,
    request: EphemeralChatRequest | JsonObject,
    *,
    media_context: MediaExecutionContext | None = None,
) -> AsyncIterator[dict[str, Any]]:
    """Stream caller-ordered fallback for transient inline media."""
    stream_id = await _native.fallback_chat_stream_start_ephemeral(
        _media_settings(settings, media_context), _ephemeral_request_json(request)
    )
    try:
        while event := await _native.chat_stream_next(stream_id):
            yield json.loads(event)
    finally:
        _native.chat_stream_cancel(stream_id)


__all__ = [
    "EphemeralChatRequest",
    "LlamaServerRealtimeSession",
    "LlamaServerSpeechStream",
    "MediaExecutionContext",
    "ServicesCatalogConfig",
    "ServicesCatalogOperation",
    "ServicesLibraryKind",
    "accept_model_turn",
    "assemble_turn",
    "authorize_tool_dispatch",
    "cancel_model_tool_loop",
    "chat_complete",
    "chat_complete_ephemeral",
    "chat_contract_version",
    "chat_stream",
    "chat_stream_ephemeral",
    "conversation_store_contract_version",
    "create_run",
    "decision_evaluate",
    "embed",
    "embedding_contract_version",
    "evaluate_verification",
    "evidence_gate_contract_version",
    "fallback_chat_complete",
    "fallback_chat_complete_ephemeral",
    "fallback_chat_stream",
    "fallback_chat_stream_ephemeral",
    "fallback_embed",
    "fallback_rerank",
    "import_skill_markdown",
    "import_vectora_oauth_variables",
    "kv_store_compare_and_set",
    "kv_store_delete",
    "kv_store_get",
    "kv_store_get_with_revision",
    "kv_store_increment",
    "kv_store_list_keys",
    "kv_store_put",
    "kv_watch_close",
    "kv_watch_open",
    "kv_watch_receive",
    "laya_decide",
    "laya_health",
    "llama_server_chat_complete",
    "llama_server_chat_complete_ephemeral",
    "llama_server_chat_stream",
    "llama_server_chat_stream_ephemeral",
    "llama_server_decide",
    "llama_server_decide_ephemeral",
    "llama_server_embed",
    "llama_server_embed_ephemeral",
    "llama_server_health",
    "llama_server_model_media_capabilities",
    "llama_server_models",
    "llama_server_realtime_start",
    "llama_server_rerank_ephemeral",
    "llama_server_synthesize",
    "llama_server_synthesize_native",
    "llama_server_synthesize_native_ephemeral",
    "llama_server_synthesize_native_stream",
    "llama_server_synthesize_native_stream_ephemeral",
    "llama_server_synthesize_stream",
    "model_tool_loop_contract_version",
    "native_chat_complete",
    "native_chat_complete_ephemeral",
    "native_chat_stream",
    "native_chat_stream_ephemeral",
    "prepare_chat_content",
    "prepare_tool_dispatch",
    "pubsub_publish",
    "pubsub_receive",
    "pubsub_subscribe",
    "pubsub_subscribe_pattern",
    "pubsub_unsubscribe",
    "queue_ack",
    "queue_enqueue",
    "queue_enqueue_idempotent",
    "queue_nack",
    "queue_receive",
    "queue_receive_dead_letter",
    "queue_release",
    "queue_replay_after",
    "reconcile_tool_result",
    "recover_model_tool_loop",
    "rerank",
    "rerank_contract_version",
    "resilient_ledger_append",
    "resilient_ledger_flush_outbox",
    "resilient_ledger_pending_count",
    "resilient_ledger_rebuild_projection",
    "run_contract_version",
    "services_catalog",
    "sqlite_admit_run",
    "sqlite_conversation_append_event",
    "sqlite_conversation_cursor_after_event",
    "sqlite_conversation_history",
    "sqlite_latest_checkpoint",
    "sqlite_ledger_append",
    "sqlite_ledger_append_checkpointed",
    "sqlite_ledger_backup_offline",
    "sqlite_ledger_backup_online",
    "sqlite_ledger_read",
    "sqlite_ledger_restore",
    "sqlite_ledger_verify_backup",
    "sqlite_model_tool_loop_accept_model_turn",
    "sqlite_model_tool_loop_cancel",
    "sqlite_model_tool_loop_load",
    "sqlite_model_tool_loop_reconcile_tool_result",
    "sqlite_model_tool_loop_recover",
    "sqlite_model_tool_loop_start",
    "sqlite_model_tool_loop_submit_tool_result",
    "sqlite_model_tool_loop_verify",
    "sqlite_reserve_run",
    "sqlite_run_admit",
    "sqlite_run_load_latest",
    "sqlite_run_sync_conversation_events",
    "sqlite_run_transition",
    "sqlite_run_verify",
    "sqlite_save_checkpoint",
    "sqlite_tool_policy_authorize",
    "sqlite_tool_policy_load",
    "sqlite_tool_policy_record_approval",
    "sqlite_tool_policy_save",
    "start_model_tool_loop",
    "storage_capabilities",
    "submit_tool_result",
    "tool_chat_definitions",
    "tool_contract_version",
    "tool_dispatch_contract_version",
    "tool_policy_contract_version",
    "tool_result_contract_version",
    "tool_result_to_chat_message",
    "transition_run",
    "validate_installed_skills",
    "validate_storage_selection",
    "validate_tool_result_output",
    "vector_store_delete",
    "vector_store_search",
    "vector_store_search_filtered",
    "vector_store_upsert",
]
