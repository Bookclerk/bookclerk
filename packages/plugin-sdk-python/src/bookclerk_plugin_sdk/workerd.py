"""Workerd author runtime — ``BookclerkEntrypoint`` and the named entrypoints.

Python mirror of ``@bookclerk/plugin-sdk/workerd`` (``embed/bookclerk_plugin.js``)
for ``api_version = 3`` guests running as Python Workers:

- ``from bookclerk_plugin_sdk.workerd import BookclerkEntrypoint, js``

The default export is a module-level ``Default`` class extending
:class:`BookclerkEntrypoint` with optional ``event(batch)`` / ``job(job)``
triggers. Named entrypoints from ``plugin.toml`` ``entrypoints`` are module-level
classes named after the wire name (``Storefront``, ``Storage``, ``RemoteLibrary``,
``DatabaseAdapter``, ``Cli``, ``Oidc``, ``Metadata``, ``MediaDownload``, ``MetadataFiles``, ``Notifier``, ``Ai``) extending the matching ``*Entrypoint``
base. The launcher's adapter isolate reaches them only through the
``bookclerk*`` dispatch methods; authors neither call nor override those.

Inside a Python Workers isolate, ``bookclerk-workerd`` injects this module under
``bookclerk_plugin_sdk.workerd`` — authors do not vendor a relative filepath.
Outside the isolate (authoring / unit tests), lightweight stubs stand in for
``js`` / ``workers`` imports and :func:`js` returns plain Python values.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import hashlib
import inspect
import json
import re
import struct
import sys
import time
from collections.abc import AsyncIterable, AsyncIterator, Mapping, Sequence
from dataclasses import dataclass, field
from datetime import UTC, datetime
from typing import TYPE_CHECKING, Any, NotRequired, Protocol, TypedDict

from .limits import (
    LimitExceeded,
    limit_exceeded_details,
    limit_exceeded_message,
    limit_from_details,
    parse_limit_exceeded,
)

if TYPE_CHECKING:
    from bookclerk_plugin_sdk import abi
    from bookclerk_plugin_sdk.abi import DbCapabilities
    from bookclerk_plugin_sdk.db_value import DatabaseBinding, ExecuteReply, ExecuteRequest

try:
    from js import JSON, Object, Response
    from workers import WorkerEntrypoint

    try:
        from pyodide.ffi import to_js as _to_js
    except ImportError:  # pragma: no cover - older Pyodide
        _to_js = None
except ImportError:  # authoring / unit tests outside the isolate
    _to_js = None

    class _JSON:
        @staticmethod
        def parse(s: str):
            return json.loads(s)

    class _Response:
        @staticmethod
        def new(*_a, **_k):
            return None

    class WorkerEntrypoint:  # type: ignore[no-redef]
        """Authoring stub for Cloudflare's ``WorkerEntrypoint`` base class."""

        def __init__(self, *_a, **_k):
            self.env = None

    JSON = _JSON()  # type: ignore[assignment]
    Response = _Response()  # type: ignore[assignment]
    Object = None  # type: ignore[assignment]


# Product constants come from the generated ``_abi`` projection of
# ``schema/plugin.capnp`` — re-exported here for guest convenience.
from ._abi import (  # noqa: E402  (re-export)
    FEATURE_SCALAR_LIMITS,
    FEATURE_STORAGE_CHANGES,
    FEATURE_STORAGE_CHECKED_WRITE,
    FEATURE_STORAGE_CONDITIONAL_WRITE,
    FEATURE_STORAGE_CONDITIONED_MOVE,
    FEATURE_STORAGE_COPY,
    FEATURE_STORAGE_DELETE_IF_MATCH,
    FEATURE_STORAGE_DELETE_MANY,
    FEATURE_STORAGE_HEAD_MANY,
    FEATURE_STORAGE_MOVE,
    FEATURE_STORAGE_MOVE_MANY,
    FEATURE_STREAMS,
    MAX_BATCH_KEYS,
    MAX_CHANGES_CURSOR_BYTES,
    MAX_CHANGES_PAGE,
    MAX_CHECKPOINT_BYTES,
    MAX_DATA_POINT_BLOB_BYTES,
    MAX_DATA_POINT_BLOBS,
    MAX_DATA_POINT_DOUBLES,
    MAX_DATA_POINT_INDEX_BYTES,
    MAX_DATA_POINT_INDEXES,
    MAX_DATA_POINTS_PER_INVOCATION,
    MAX_LIST_PAGE,
    MAX_OBSERVABILITY_BATCH_BYTES,
    MAX_OBSERVABILITY_MESSAGE_BYTES,
    MAX_OBSERVABILITY_RETRY_AFTER_MS,
    MAX_PLUGIN_MIGRATION_OPS,
    MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES,
    MAX_PLUGIN_MIGRATION_TOTAL_OPS,
    MAX_SCALAR_BYTES,
    MAX_SOCKET_ATTACHMENT_BYTES,
    MAX_SOCKET_FRAME_BYTES,
    MAX_STREAM_WINDOW_BYTES,
    MAX_WEBHOOK_LEASE_ID_BYTES,
    MAX_WEBHOOK_NAME_BYTES,
    MAX_WEBHOOK_PULL_BATCH,
    MAX_WEBHOOK_RESPONSE_BYTES,
    MAX_WEBHOOK_VISIBILITY_MS,
    OBSERVABILITY_DATA_POINT_EVENT,
    PLUGIN_ERROR_CODES,
    PRODUCT_API_VERSION,
)

__all__ = [
    "FEATURE_SCALAR_LIMITS",
    "FEATURE_STORAGE_CHANGES",
    "FEATURE_STORAGE_CHECKED_WRITE",
    "FEATURE_STORAGE_CONDITIONAL_WRITE",
    "FEATURE_STORAGE_CONDITIONED_MOVE",
    "FEATURE_STORAGE_COPY",
    "FEATURE_STORAGE_DELETE_IF_MATCH",
    "FEATURE_STORAGE_DELETE_MANY",
    "FEATURE_STORAGE_HEAD_MANY",
    "FEATURE_STORAGE_MOVE",
    "FEATURE_STORAGE_MOVE_MANY",
    "FEATURE_STREAMS",
    "MAX_BATCH_KEYS",
    "MAX_CHANGES_CURSOR_BYTES",
    "MAX_CHANGES_PAGE",
    "MAX_CHECKPOINT_BYTES",
    "MAX_LIST_PAGE",
    "MAX_PLUGIN_MIGRATION_OPS",
    "MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES",
    "MAX_PLUGIN_MIGRATION_TOTAL_OPS",
    "MAX_SCALAR_BYTES",
    "MAX_SOCKET_ATTACHMENT_BYTES",
    "MAX_TAIL_ITEM_LOGS",
    "MAX_SOCKET_FRAME_BYTES",
    "MAX_STREAM_WINDOW_BYTES",
    "MAX_WEBHOOK_LEASE_ID_BYTES",
    "MAX_WEBHOOK_NAME_BYTES",
    "MAX_WEBHOOK_PULL_BATCH",
    "MAX_WEBHOOK_VISIBILITY_MS",
    "OBSERVABILITY_DATA_POINT_EVENT",
    "PRODUCT_API_VERSION",
    "AdapterDatabaseSession",
    "BookclerkEntrypoint",
    "CliEntrypoint",
    "DatabaseAdapterEntrypoint",
    "EventBatch",
    "EventsBinding",
    "EventMessage",
    "GuestDatabase",
    "HostWebSocket",
    "IncomingWebhookRequest",
    "JobController",
    "Bucket",
    "DataPointValue",
    "MetricsDataset",
    "KvNamespace",
    "MediaDownloadEntrypoint",
    "MetadataFilesEntrypoint",
    "IngressEntrypoint",
    "ProvisioningEntrypoint",
    "provisioned",
    "MetadataEntrypoint",
    "NamedEntrypoint",
    "ActivityBinding",
    "DiscoverBinding",
    "DiscoverShelves",
    "FollowsActivity",
    "LibraryBinding",
    "LibraryBooks",
    "LibraryDownloads",
    "LibraryFingerprints",
    "LibraryListings",
    "LibraryHoldings",
    "PatronsBinding",
    "ProgressActivity",
    "RatingsActivity",
    "ReviewsActivity",
    "WishlistActivity",
    "AiBinding",
    "AiEntrypoint",
    "NotifierEntrypoint",
    "ObservabilityDestinationEntrypoint",
    "gzip_body",
    "observability_failed",
    "observability_ok",
    "observability_partial",
    "observability_retry",
    "otlp_outcome",
    "outcome_from_network_error",
    "outcome_from_otlp_response",
    "parse_partial_success",
    "parse_retry_after",
    "SYSLOG_DEFAULT_MAX_BYTES",
    "SYSLOG_DEFAULT_SD_ID",
    "SYSLOG_MIN_MAX_BYTES",
    "TAIL_HOST_SCRIPT_NAME",
    "body_text",
    "epoch_seconds",
    "gelf_field_name",
    "gelf_message",
    "hec_body",
    "hec_events",
    "level_name",
    "loki_label_name",
    "loki_push",
    "parse_records",
    "parse_tail_items",
    "record_time",
    "syslog_frame",
    "syslog_line",
    "syslog_sd_name",
    "syslog_severity",
    "syslog_timestamp",
    "value_text",
    "NotifyBinding",
    "NotifyReport",
    "NotifySendResult",
    "pack_embedding_vectors",
    "unpack_embedding_vectors",
    "pack_speech_samples",
    "unpack_speech_samples",
    "OidcEntrypoint",
    "PluginError",
    "QueueBatch",
    "QueueBinding",
    "QueueMessage",
    "RemoteLibraryEntrypoint",
    "ScheduledController",
    "SocketHeartbeat",
    "SocketsBinding",
    "StorageEntrypoint",
    "StorefrontEntrypoint",
    "WebhookAnswer",
    "WebhookMessage",
    "WebhookPullResult",
    "WebhooksBinding",
    "cli_args",
    "decode_extensible_config",
    "decode_socket_attachment",
    "encode_socket_attachment",
    "event_batch_results",
    "granted_databases",
    "job_outcome_for",
    "js",
    "json_payload",
    "py",
    "queue_batch_results",
    "socket_message_data",
    "transport_database",
    "transport_events",
    "transport_bucket",
    "transport_metrics_dataset",
    "wire_data_point",
    "transport_kv",
    "transport_queue",
    "transport_sockets",
    "transport_webhooks",
    "STREAM_COPY_COMMAND",
    "stream_copy",
    "stream_copy_commit_token",
]


# ---------------------------------------------------------------------------
# JS <-> Python value helpers
# ---------------------------------------------------------------------------


def js(value: Any) -> Any:
    """Convert a Python value to a JS value for Workers RPC results.

    Inside the isolate this uses ``pyodide.ffi.to_js`` with plain-object
    dictionaries (``bytes`` become ``Uint8Array``); when ``to_js`` is not
    available it falls back to ``JSON.parse(json.dumps(value))``. Under the
    authoring stubs the value is returned unchanged.

    Args:
        value: JSON-serializable Python value (``bytes`` allowed for ``Data``).

    Returns:
        The JS value (or the original Python value under the authoring stubs).
    """
    if _to_js is not None and Object is not None:
        return _to_js(value, dict_converter=Object.fromEntries)
    if Object is None:
        return value
    return JSON.parse(json.dumps(value))


def _plain_bytes(value: Any) -> Any:
    """Replace ``memoryview`` values with ``bytes`` at every nesting depth.

    Pyodide's ``to_py()`` turns a ``Uint8Array`` into a ``memoryview``, also
    inside converted objects and arrays, so a ``Data`` field such as
    ``MetadataFileParseParams["bytes"]`` would otherwise reach a handler as a
    ``memoryview`` rather than the declared ``bytes``.

    Args:
        value: A value ``to_py()`` returned.

    Returns:
        The same value with every ``memoryview`` copied into ``bytes``; the
        very same object when it holds none.
    """
    if isinstance(value, memoryview):
        return bytes(value)
    if isinstance(value, dict):
        plain = {key: _plain_bytes(item) for key, item in value.items()}
        return plain if any(plain[key] is not item for key, item in value.items()) else value
    if isinstance(value, list):
        items = [_plain_bytes(item) for item in value]
        return (
            items if any(new is not old for new, old in zip(items, value, strict=True)) else value
        )
    return value


def py(value: Any) -> Any:
    """Convert a JS value delivered over Workers RPC into plain Python.

    ``JsProxy`` objects are converted with ``to_py()`` (``Uint8Array`` →
    ``bytes`` at any depth). The Workers runtime converts the arguments of a
    call before the handler sees them, so a ``dict`` or ``list`` may hold
    ``memoryview`` values too, and those become ``bytes`` the same way. Other
    Python values pass through unchanged.

    Args:
        value: A JsProxy or Python value.

    Returns:
        A plain Python value (``dict`` / ``list`` / ``bytes`` / scalars).
    """
    if value is None or isinstance(value, (str, int, float, bool, bytes)):
        return value
    if isinstance(value, (dict, list)):
        return _plain_bytes(value)
    to_py = getattr(value, "to_py", None)
    if callable(to_py):
        return _plain_bytes(to_py())
    if isinstance(value, (bytearray, memoryview)):
        return bytes(value)
    return value


def _get(obj: Any, key: str, default: Any = None) -> Any:
    """Read ``key`` from a mapping or attribute-bearing object."""
    if obj is None:
        return default
    if isinstance(obj, dict):
        val = obj.get(key)
        return default if val is None else val
    val = getattr(obj, key, None)
    return default if val is None else val


def _bytes(value: Any) -> bytes:
    """Coerce a JS ``Uint8Array`` / Python buffer into ``bytes``."""
    value = py(value)
    if isinstance(value, bytes):
        return value
    if isinstance(value, (bytearray, memoryview)):
        return bytes(value)
    if isinstance(value, list) and all(isinstance(b, int) for b in value):
        return bytes(value)
    return b""


def _utf8_len(text: str) -> int:
    return len(text.encode("utf-8"))


def _error_message(err: BaseException) -> str:
    return str(err) or err.__class__.__name__


def _await_maybe(value: Any) -> Any:
    """Return an awaitable for ``value`` whether or not the author used ``async``."""

    async def _wrap() -> Any:
        if inspect.isawaitable(value):
            return await value
        return value

    return _wrap()


# ---------------------------------------------------------------------------
# Errors
# ---------------------------------------------------------------------------


def _parse_details(text: str) -> dict[str, Any] | None:
    """Parse the wire ``details`` JSON object text; anything else is dropped.

    Text past ``MAX_SCALAR_BYTES`` (the ABI scalar ceiling, in UTF-8 bytes)
    is dropped too.
    """
    if not text:
        return None
    try:
        if len(text.encode("utf-8")) > MAX_SCALAR_BYTES:
            return None
    except UnicodeEncodeError:
        return None
    try:
        parsed = json.loads(text)
    except ValueError:
        return None
    return parsed if isinstance(parsed, dict) else None


class PluginError(RuntimeError):
    """SDK-thrown failure. Unknown wire codes stay on ``wire_code``.

    Attributes:
        code: Known ``PluginErrorCode`` wire string, or ``unknown``.
        wire_code: Raw wire code, including codes this SDK does not know.
        details: Structured detail object from the wire (``details`` JSON),
            or ``None`` when the error carries none.
    """

    def __init__(
        self,
        code: str,
        message: str,
        details: dict[str, Any] | str | None = None,
    ):
        super().__init__(message)
        self.wire_code = code
        self.code = code if code in PLUGIN_ERROR_CODES else "unknown"
        self.details: dict[str, Any] | None = (
            _parse_details(details) if isinstance(details, str) else details
        )

    @classmethod
    def from_wire(cls, code: str, message: str, details: str = "") -> PluginError:
        """Build a ``PluginError`` from a wire ``code`` string.

        Args:
            code: Snake_case wire code (unknown codes are kept on ``wire_code``).
            message: Operator-facing error text.
            details: ``details`` JSON object text from the wire (empty when none).

        Returns:
            A ``PluginError`` whose ``code`` is a known variant or ``unknown``.
        """
        return cls(code, message, details)

    @classmethod
    def limit_exceeded(cls, limit: LimitExceeded) -> PluginError:
        """Build a ``limit_exceeded`` error carrying ``limit`` in message and details.

        Args:
            limit: Exceeded cap.

        Returns:
            A ``PluginError`` with code ``limit_exceeded``.
        """
        return cls("limit_exceeded", limit_exceeded_message(limit), limit_exceeded_details(limit))

    @classmethod
    def account_permission_needed(cls, message: str, permission: str, service: str) -> PluginError:
        """Build the ``forbidden`` error for a service the owner has not allowed.

        A storefront raises it when a download needs an outside service that
        is not among ``FetchTitleParams.accountPermissions``. Send the service
        nothing before; the host asks the account's owner.

        Args:
            message: Operator-facing error text; never a key of the service.
            permission: Key of the ``[[account_permissions]]`` entry.
            service: The service as the owner is shown it: a host name or a
                product name, never a URL.

        Returns:
            A ``PluginError`` with code ``forbidden``.
        """
        return cls(
            "forbidden",
            message,
            {
                "reason": "account_permission_needed",
                "permission": permission,
                "service": service,
            },
        )

    @property
    def limit(self) -> LimitExceeded | None:
        """The exceeded cap when this is a ``limit_exceeded`` error.

        Returns:
            The cap from ``details`` first, then from the canonical message;
            ``None`` for every other code.
        """
        if self.wire_code != "limit_exceeded":
            return None
        return limit_from_details(self.details) or parse_limit_exceeded(str(self))

    @property
    def details_text(self) -> str:
        """``details`` as the JSON text the wire carries.

        Returns:
            JSON object text, or an empty string when the error has none or
            its details are not JSON (such as a set): the code and message
            still reach the host.
        """
        if self.details is None:
            return ""
        try:
            return json.dumps(self.details, separators=(",", ":"))
        except (TypeError, ValueError):
            return ""


class WriteChunksError(PluginError):
    """A :meth:`DatabaseBinding.write_chunks` run that failed part way.

    ``code``, ``message`` and ``details`` are the failed batch's.

    Attributes:
        next: Statements committed before the failure; resume with
            ``start=next``. The failed batch may have committed with its reply
            lost: resuming resends it under the same operation id, so the host
            replays its receipt instead of writing it twice.
    """

    def __init__(self, next_offset: int, cause: PluginError) -> None:
        super().__init__(cause.wire_code, str(cause), cause.details)
        self.next = next_offset


def _unsupported(method: str) -> PluginError:
    """Build the ``unsupported`` error the entrypoint base classes raise.

    Args:
        method: Wire method name.

    Returns:
        A ``PluginError`` with ``code="unsupported"``.
    """
    return PluginError.from_wire("unsupported", f"{method} not implemented")


# ---------------------------------------------------------------------------
# Bindings on ``env``
# ---------------------------------------------------------------------------


def decode_extensible_config(cfg: Any) -> Any:
    """Decode an ``ExtensibleConfig`` into the plain value on ``env.CONFIG``.

    Args:
        cfg: ``{"schemaVersion", "mediaType", "payload"}`` (JS or Python).

    Returns:
        The parsed JSON object for JSON media types (``{}`` when empty or
        malformed); ``{"mediaType", "text"}`` for other media types.
    """
    cfg = py(cfg)
    if cfg is None:
        return {}
    if not isinstance(cfg, dict):
        return cfg
    payload = cfg.get("payload")
    if isinstance(payload, dict) and "schemaVersion" not in cfg:
        return payload
    text = payload if isinstance(payload, str) else _bytes(payload).decode("utf-8", "replace")
    media_type = str(cfg.get("mediaType") or "")
    if not text.strip():
        return {}
    if media_type == "" or "json" in media_type.lower():
        try:
            parsed = json.loads(text)
        except ValueError:
            return {}
        return parsed if isinstance(parsed, dict) else {}
    return {"mediaType": media_type, "text": text}


def json_payload(value: Any) -> dict[str, Any]:
    """Wrap a JSON-serializable value as an ``application/json`` ``ExtensibleConfig``.

    This is the shape of ``CliInvokeResult.payload`` and every other extensible
    payload on the wire (schema version 1).

    Args:
        value: JSON-serializable Python value.

    Returns:
        ``{"schemaVersion": 1, "mediaType": "application/json", "payload": bytes}``.
    """
    return {
        "schemaVersion": 1,
        "mediaType": "application/json",
        "payload": json.dumps(value).encode("utf-8"),
    }


def cli_args(params: Any) -> dict[str, str]:
    """Turn ``CliInvokeParams.args`` (``[{name, value}]``) into a ``{name: value}`` dict.

    Args:
        params: ``CliInvokeParams`` (JS or Python).

    Returns:
        Argument values keyed by name.
    """
    params = py(params)
    out: dict[str, str] = {}
    for arg in _get(params, "args", []) or []:
        arg = py(arg)
        name = _get(arg, "name")
        if isinstance(name, str):
            out[name] = str(_get(arg, "value", ""))
    return out


class _EnvView:
    """Per-invocation ``env``: granted bindings layered over the isolate's static env."""

    def __init__(self, raw: Any, granted: dict[str, Any]) -> None:
        self._raw = raw
        self._granted = granted

    def __getattr__(self, name: str) -> Any:
        granted = self.__dict__.get("_granted") or {}
        if name in granted:
            return granted[name]
        raw = self.__dict__.get("_raw")
        if raw is None:
            raise AttributeError(name)
        return getattr(raw, name)

    def __getitem__(self, name: str) -> Any:
        try:
            return self.__getattr__(name)
        except AttributeError as err:
            raise KeyError(name) from err

    def get(self, name: str, default: Any = None) -> Any:
        """Read a binding, returning ``default`` when it is not granted."""
        try:
            return self.__getattr__(name)
        except AttributeError:
            return default


def _network_grant(network: Any) -> dict[str, Any]:
    """The ``env.NETWORK`` dict: the grant in effect, with every list present.

    Args:
        network: The bridge context's ``network`` value.

    Returns:
        ``outbound``, ``domains``, ``tcp`` and ``settings`` (each setting a
        dict with ``key``, ``network``, ``state`` and, when set,
        ``destination`` and ``error``).
    """

    def as_list(value: Any) -> list[Any]:
        return [py(item) for item in py(value)] if value is not None else []

    return {
        "outbound": _get(network, "outbound") is True,
        "domains": as_list(_get(network, "domains")),
        "tcp": as_list(_get(network, "tcp")),
        "settings": as_list(_get(network, "settings")),
    }


def _host_values(values: Any) -> dict[str, str] | None:
    """The ``env.HOST_ENV`` / ``env.HOST_FILES`` dict from a bridge context value.

    Args:
        values: The context's ``hostEnv`` / ``hostFiles`` object, if any.

    Returns:
        A copy holding only string keys with string values, or ``None`` when
        the context carries no such object.
    """
    values = py(values)
    if not isinstance(values, dict):
        return None
    return {k: v for k, v in values.items() if isinstance(k, str) and isinstance(v, str)}


def _invocation_env(raw_env: Any, context: Any) -> _EnvView:
    granted: dict[str, Any] = {}
    if isinstance(raw_env, _EnvView):
        granted.update(raw_env._granted)
        raw_env = raw_env._raw
    ctx = context if context is not None else {}
    config = _get(ctx, "config")
    if config is not None:
        granted["CONFIG"] = decode_extensible_config(config)
    secrets = _get(ctx, "secrets")
    if secrets is not None:
        granted["SECRETS"] = decode_extensible_config(secrets)
    network = _get(ctx, "network")
    if network is not None:
        granted["NETWORK"] = _network_grant(network)
    # Host values always come from this context alone, so a value the
    # operator has since revoked never lingers from an earlier invocation.
    for key, name in (("hostEnv", "HOST_ENV"), ("hostFiles", "HOST_FILES")):
        granted.pop(name, None)
        values = _host_values(_get(ctx, key))
        if values is not None:
            granted[name] = values
    storage = _get(ctx, "storage")
    if storage is not None:
        granted["WORK_FS"] = storage
    events = _get(ctx, "events")
    if events is not None:
        scopes = py(_get(ctx, "scopes"))
        granted["EVENTS"] = transport_events(events, scopes if isinstance(scopes, list) else [])
    notify = _get(ctx, "notify")
    if notify is not None:
        granted["NOTIFY"] = transport_notify(notify)
    ai = _get(ctx, "ai")
    if ai is not None:
        granted["AI"] = transport_ai(ai)
    bindings = _get(ctx, "bindings")
    if bindings is not None:
        scopes = py(_get(ctx, "scopes"))
        scopes = scopes if isinstance(scopes, list) else []
        doings = ActivityBinding(bindings, scopes)
        if doings:
            granted["ACTIVITY"] = doings
        if "patrons:read" in scopes or "patrons:write" in scopes:
            granted["PATRONS"] = PatronsBinding(bindings)
        library = LibraryBinding(bindings, scopes)
        if library:
            granted["LIBRARY"] = library
        discover = DiscoverBinding(bindings, scopes)
        if discover:
            granted["DISCOVER"] = discover
    databases = _get(ctx, "databases")
    if databases is not None:
        for entry in databases:
            name = _get(entry, "name")
            if not isinstance(name, str) or not name:
                continue
            database = _get(entry, "database")
            if database is not None:
                granted[name] = database
                continue
            transport = _get(entry, "transport")
            if transport is not None:
                granted[name] = transport_database(transport)
    queues = _get(ctx, "queues")
    if queues is not None:
        for entry in queues:
            name = _get(entry, "name")
            queue = _get(entry, "queue")
            if not isinstance(name, str) or not name or queue is None:
                continue
            granted[name] = transport_queue(queue)
    kv = _get(ctx, "kv")
    if kv is not None:
        for entry in kv:
            name = _get(entry, "name")
            namespace = _get(entry, "kv")
            if not isinstance(name, str) or not name or namespace is None:
                continue
            granted[name] = transport_kv(namespace)
    buckets = _get(ctx, "buckets")
    if buckets is not None:
        for entry in buckets:
            name = _get(entry, "name")
            bucket = _get(entry, "bucket")
            if not isinstance(name, str) or not name or bucket is None:
                continue
            granted[name] = transport_bucket(bucket)
    datasets = _get(ctx, "metricsDatasets")
    if datasets is not None:
        # One count per invocation, shared by every dataset binding.
        budget = _DataPointBudget()
        for entry in datasets:
            name = _get(entry, "name")
            dataset = _get(entry, "dataset")
            if not isinstance(name, str) or not name or dataset is None:
                continue
            granted[name] = transport_metrics_dataset(dataset, budget)
    sockets = _sockets_stub(ctx)
    if sockets is not None:
        granted[sockets[0]] = transport_sockets(sockets[1])
    webhooks = _get(ctx, "webhooks")
    if webhooks is not None:
        granted["WEBHOOKS"] = transport_webhooks(webhooks)
    return _EnvView(raw_env, granted)


def _apply_invocation_env(instance: Any, context: Any) -> None:
    instance.env = _invocation_env(getattr(instance, "env", None), context)


def _invocation_of(context: Any) -> dict[str, Any]:
    """Invocation envelope (``Invocation`` struct) with zero values normalized."""
    inv = _get(context, "invocation", {}) or {}
    return {
        "id": str(_get(inv, "id", "")),
        "accountId": str(_get(inv, "accountId", "")),
        "deadlineUnixMs": int(_get(inv, "deadlineUnixMs", 0) or 0),
        "correlationId": str(_get(inv, "correlationId", "")),
        "causationId": str(_get(inv, "causationId", "")),
    }


# ---------------------------------------------------------------------------
# Event trigger: ``event(batch)`` shaped like Workers ``queue(batch)``
# ---------------------------------------------------------------------------


def _unix_ms(value: Any) -> int:
    if value is None:
        return 0
    if isinstance(value, datetime):
        return int(value.timestamp() * 1000)
    try:
        n = float(value)
    except (TypeError, ValueError):
        return 0
    return int(n) if n > 0 else 0


def _checkpoint_text(checkpoint: Any) -> str:
    if checkpoint is None:
        return ""
    text = checkpoint if isinstance(checkpoint, str) else json.dumps(checkpoint)
    size = _utf8_len(text)
    if size > MAX_CHECKPOINT_BYTES:
        raise PluginError.from_wire(
            "payload_too_large",
            f"checkpoint is {size} bytes; exceeds maxCheckpointBytes ({MAX_CHECKPOINT_BYTES})",
        )
    return text


class EventMessage:
    """One delivered domain event.

    Exactly one outcome is recorded per message; the first of ``ack`` /
    ``retry`` / ``reject`` / ``dead_letter`` / ``suspend`` wins and later calls
    are ignored (as with Workers queue messages). Messages left untouched are
    acked when ``event()`` returns and retried when it raises.
    """

    def __init__(self, event: Any) -> None:
        e = py(event) or {}
        self.id: str = str(_get(e, "eventId", ""))
        self.type: str = str(_get(e, "eventType", ""))
        self.schema_version: int = int(_get(e, "schemaVersion", 0) or 0)
        self.timestamp_unix_ms: int = int(_get(e, "occurredAtUnixMs", 0) or 0)
        self.attempts: int = int(_get(e, "deliveryAttempt", 1) or 1)
        self.account_id: str = str(_get(e, "accountId", ""))
        self.source: str = str(_get(e, "source", ""))
        self.correlation_id: str = str(_get(e, "correlationId", ""))
        self.causation_id: str = str(_get(e, "causationId", ""))
        self.deduplication_key: str = str(_get(e, "deduplicationKey", ""))
        self.body: bytes = _bytes(_get(e, "payload"))
        self.invocation_sequence: int = int(_get(e, "invocationSequence", 0) or 0)
        self.resume_pending: bool = bool(_get(e, "resumePending", False))
        checkpoint_json = str(_get(e, "checkpointJson", ""))
        self.checkpoint: dict[str, Any] | None = (
            {
                "json": checkpoint_json,
                "schemaVersion": int(_get(e, "checkpointSchemaVersion", 0) or 0),
            }
            if checkpoint_json
            else None
        )
        self.raw: Any = e
        self._result: dict[str, Any] | None = None

    def json(self) -> Any:
        """Decode ``body`` as JSON (``{}`` for an empty body).

        Returns:
            The parsed payload.
        """
        if not self.body:
            return {}
        return json.loads(self.body.decode("utf-8"))

    @property
    def result(self) -> dict[str, Any] | None:
        """Recorded wire ``EventResult`` (flat ``{"kind": ...}``), or ``None`` while undecided."""
        return self._result

    def _record(self, result: dict[str, Any]) -> None:
        if self._result is None:
            self._result = result

    def ack(self) -> None:
        """Mark handled; the host marks the event delivered."""
        self._record({"kind": "ack"})

    def retry(
        self,
        *,
        retry_at: datetime | int | float | None = None,
        delay_seconds: float = 0,
        reason: str = "",
    ) -> None:
        """Redeliver later.

        Args:
            retry_at: Explicit earliest redelivery instant (``datetime`` or Unix ms).
            delay_seconds: Delay from now; ignored when ``retry_at`` is set.
            reason: Short operator-facing reason.
        """
        explicit = _unix_ms(retry_at)
        delay = float(delay_seconds or 0)
        self._record(
            {
                "kind": "retry",
                "retryAtUnixMs": explicit
                or (int(time.time() * 1000 + delay * 1000) if delay > 0 else 0),
                "reason": str(reason or ""),
            }
        )

    def reject(self, reason: str = "") -> None:
        """Stop delivering; the host records ``reason``.

        Args:
            reason: Short operator-facing reason.
        """
        self._record({"kind": "reject", "reason": str(reason or "")})

    def dead_letter(self, reason: str = "") -> None:
        """Park for operator review.

        Args:
            reason: Short operator-facing reason.
        """
        self._record({"kind": "deadLetter", "reason": str(reason or "")})

    def suspend(
        self,
        *,
        checkpoint: Any = None,
        checkpoint_schema_version: int = 1,
        wake_at: datetime | int | float | None = None,
        wake_on_event_type: str = "",
        wake_on_filter: Any = None,
    ) -> None:
        """Release with a bounded checkpoint; the host redelivers later.

        Args:
            checkpoint: JSON-serializable checkpoint (at most ``MAX_CHECKPOINT_BYTES``).
            checkpoint_schema_version: Schema version of ``checkpoint``.
            wake_at: Earliest resume instant (``datetime`` or Unix ms).
            wake_on_event_type: Also wake when an event of this type arrives.
            wake_on_filter: Host-owned payload filter for wake events.

        Raises:
            PluginError: ``payload_too_large`` when the checkpoint exceeds the cap.
        """
        if wake_on_filter is None:
            filter_json = ""
        elif isinstance(wake_on_filter, str):
            filter_json = wake_on_filter
        else:
            filter_json = json.dumps(wake_on_filter)
        self._record(
            {
                "kind": "suspended",
                "checkpointJson": _checkpoint_text(checkpoint),
                "checkpointSchemaVersion": int(checkpoint_schema_version or 1),
                "wakeAtUnixMs": _unix_ms(wake_at),
                "wakeOnEventType": str(wake_on_event_type or ""),
                "wakeOnFilterJson": filter_json,
            }
        )


class EventBatch:
    """One ``event(batch)`` delivery (``EventBatch`` struct), Workers ``MessageBatch``-shaped."""

    def __init__(self, events: Any, invocation: dict[str, Any] | None = None) -> None:
        raw = py(events) or []
        self.messages: tuple[EventMessage, ...] = tuple(EventMessage(e) for e in raw)
        self.invocation: dict[str, Any] = invocation or {}

    @property
    def type(self) -> str:
        """Event type shared by the batch (``""`` when mixed or empty)."""
        if not self.messages:
            return ""
        first = self.messages[0].type
        return first if all(m.type == first for m in self.messages) else ""

    def ack_all(self) -> None:
        """Acknowledge every message."""
        for m in self.messages:
            m.ack()

    def retry_all(self, **options: Any) -> None:
        """Retry every message with the same :meth:`EventMessage.retry` options.

        Args:
            **options: Keyword arguments forwarded to :meth:`EventMessage.retry`.
        """
        for m in self.messages:
            m.retry(**options)


def event_batch_results(batch: EventBatch, failed: BaseException | None) -> list[dict[str, Any]]:
    """Translate recorded outcomes into the wire ``EventResult`` list.

    Args:
        batch: The delivered batch.
        failed: Exception raised by the author's ``event()``, if any; undecided
            messages then retry instead of ack.

    Returns:
        One flat ``{"kind": ...}`` result per message, in delivery order.
    """
    out: list[dict[str, Any]] = []
    for m in batch.messages:
        if m.result is not None:
            out.append(m.result)
        elif failed is not None:
            out.append({"kind": "retry", "retryAtUnixMs": 0, "reason": _error_message(failed)})
        else:
            out.append({"kind": "ack"})
    return out


# ---------------------------------------------------------------------------
# Queue trigger: ``queue(batch)`` shaped like Workers ``queue(batch)``
# ---------------------------------------------------------------------------


class QueueMessage:
    """One delivered queue message (``QueueMessage`` struct), Workers ``Message``-shaped.

    Exactly one outcome is recorded per message; the first of ``ack`` /
    ``retry`` wins and later calls are ignored. Messages left untouched are
    acked when ``queue()`` returns and retried when it raises.
    """

    def __init__(self, message: Any) -> None:
        m = py(message) or {}
        self.id: str = str(_get(m, "id", ""))
        self.timestamp_unix_ms: int = int(_get(m, "timestampUnixMs", 0) or 0)
        self.body: bytes = _bytes(_get(m, "body"))
        self.content_type: str = str(_get(m, "contentType", "") or "") or "json"
        self.attempts: int = int(_get(m, "attempts", 1) or 1)
        self.source: str = str(_get(m, "source", ""))
        self.raw: Any = m
        self._result: dict[str, Any] | None = None

    def json(self) -> Any:
        """Decode ``body`` as JSON (``None`` for an empty body).

        Returns:
            The parsed body.
        """
        if not self.body:
            return None
        return json.loads(self.body.decode("utf-8"))

    def text(self) -> str:
        """Decode ``body`` as UTF-8 text.

        Returns:
            The body text.
        """
        return self.body.decode("utf-8")

    @property
    def result(self) -> dict[str, Any] | None:
        """Recorded outcome (flat ``{"kind": ...}``), or ``None`` while undecided."""
        return self._result

    def _record(self, result: dict[str, Any]) -> None:
        if self._result is None:
            self._result = result

    def ack(self) -> None:
        """Mark handled; the host marks the message delivered."""
        self._record({"kind": "ack"})

    def retry(self, *, delay_seconds: float = 0, reason: str = "") -> None:
        """Redeliver later.

        Args:
            delay_seconds: Seconds before redelivery; ``0`` applies the
                consumer's ``retry_delay``.
            reason: Short operator-facing reason.
        """
        self._record(
            {
                "kind": "retry",
                "delaySeconds": max(0, int(delay_seconds or 0)),
                "reason": str(reason or ""),
            }
        )


class QueueBatch:
    """One ``queue(batch)`` delivery (``QueueBatch`` struct), Workers ``MessageBatch``-shaped."""

    def __init__(self, queue: Any, messages: Any, invocation: dict[str, Any] | None = None) -> None:
        self.queue: str = str(queue or "")
        raw = py(messages) or []
        self.messages: tuple[QueueMessage, ...] = tuple(QueueMessage(m) for m in raw)
        self.invocation: dict[str, Any] = invocation or {}

    def ack_all(self) -> None:
        """Acknowledge every message."""
        for m in self.messages:
            m.ack()

    def retry_all(self, **options: Any) -> None:
        """Retry every message with the same :meth:`QueueMessage.retry` options.

        Args:
            **options: Keyword arguments forwarded to :meth:`QueueMessage.retry`.
        """
        for m in self.messages:
            m.retry(**options)


def queue_batch_results(batch: QueueBatch, failed: BaseException | None) -> list[dict[str, Any]]:
    """Translate recorded outcomes into the wire ``QueueResult`` list.

    Args:
        batch: The delivered batch.
        failed: Exception raised by the author's ``queue()``, if any; undecided
            messages then retry instead of ack.

    Returns:
        One flat ``{"kind": ...}`` result per message, in delivery order.
    """
    out: list[dict[str, Any]] = []
    for m in batch.messages:
        if m.result is not None:
            out.append(m.result)
        elif failed is not None:
            out.append({"kind": "retry", "delaySeconds": 0, "reason": _error_message(failed)})
        else:
            out.append({"kind": "ack"})
    return out


async def _settle(stub: Any, method: str, *args: Any) -> Any:
    """Run one method of a granted binding through the adapter's settled transport.

    The adapter answers ``settle(method, args)`` with ``{"ok": value}`` or
    ``{"err": {"code", "message", "details"}}`` instead of throwing, because a
    thrown error loses its code on the Workers RPC hop.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.
        method: Binding method name (``publish``, ``sendBatch``, ...).
        *args: That method's arguments as plain Python values.

    Returns:
        The method's value as plain Python.

    Raises:
        PluginError: The adapter's failure with its code and details;
            ``internal`` for a reply that is neither arm.
    """
    reply = py(await stub.settle(method, js(list(args)))) or {}
    err = _get(reply, "err")
    if err is not None:
        raise PluginError.from_wire(
            str(_get(err, "code", "") or "internal"),
            str(_get(err, "message", "") or ""),
            str(_get(err, "details", "") or ""),
        )
    if not isinstance(reply, dict):
        raise PluginError.from_wire("internal", f"{method}: reply is not an object")
    # A method with no value (`put`, `delete`) settles as `{ok: undefined}`,
    # which may arrive without the key.
    return reply.get("ok")


def _err_arm(err: PluginError) -> dict[str, Any]:
    """The ``err`` arm of an ABI reply union for ``err``.

    Args:
        err: Failure to report.

    Returns:
        ``{"err": {"code", "message", "details"}}``.
    """
    return {"err": {"code": err.wire_code, "message": str(err), "details": err.details_text}}


_AUTHOR_DISPATCH_METHODS = (
    "bookclerkDescribe",
    "bookclerkEvent",
    "bookclerkQueue",
    "bookclerkScheduled",
    "bookclerkSocketMessage",
    "bookclerkSocketClosed",
    "bookclerkWebhookDelivered",
    "bookclerkWebhookRequest",
    "bookclerkJob",
    "bookclerkDatabaseMigrations",
    "bookclerkShutdown",
)
"""Dispatch methods of the default entrypoint the adapter runs through ``bookclerkSettle``."""

_NAMED_DISPATCH_METHODS = ("bookclerkInvoke",)
"""Dispatch methods of a named entrypoint the adapter runs through ``bookclerkSettle``."""


async def _settle_author_call(target: Any, allowed: tuple[str, ...], method: Any, args: Any) -> Any:
    """Run one adapter dispatch method and settle its outcome for the RPC hop.

    A thrown error reaches the adapter without its code or details (Pyodide
    hands JavaScript only the message, and older compatibility dates drop an
    error's own properties), so the failure travels as a value and the
    adapter rebuilds the typed error.

    Args:
        target: Author entrypoint instance.
        allowed: Dispatch methods the adapter may run on it.
        method: Dispatch method name.
        args: Its arguments, as one list.

    Returns:
        ``{"ok": value}`` with the method's (already converted) value, or the
        ``err`` arm; never raises.
    """
    name = str(method)
    handler = getattr(target, name, None) if name in allowed else None
    if not callable(handler):
        return js(_err_arm(_unsupported(name)))
    try:
        value = await handler(*list(args or []))
    except PluginError as err:
        return js(_err_arm(err))
    except Exception as err:  # noqa: BLE001 - every failure settles as a value
        return js(_err_arm(PluginError.from_wire("internal", str(err))))
    finally:
        # Data points the handler wrote reach the host before it answers.
        await _drain_data_point_sends()
    # `value` is already a JS value; `to_js` keeps it as it is inside the arm.
    return js({"ok": value})


class EventsBinding:
    """``EVENTS`` binding, present when ``plugin.toml`` declares ``[[events.producers]]``.

    Implements the generated :class:`~bookclerk_plugin_sdk.abi.EventPublisher`
    protocol: each method takes the ABI request dict and returns the ABI
    reply union, ``{"ok": ...}`` or ``{"err": {"code", "message",
    "details"}}``, rather than raising. The adapter isolate owns the events
    grant; this wrapper converts Python values into the JS values it expects.
    """

    def __init__(self, stub: Any, scopes: Sequence[str] = ()) -> None:
        self._stub = stub
        self._scopes = frozenset(str(scope) for scope in scopes)

    def granted(self, scope: str) -> bool:
        """Say whether an Administrator approved a consent scope.

        Lets the plugin turn off what it cannot do without the scope. Asks
        nothing of the host, which enforces the scopes either way.
        ``EVENTS`` itself is absent when no event scope was approved.

        Args:
            scope: Scope name, such as ``activity.progress.identity:read``.

        Returns:
            ``True`` when the scope is approved, by name or, for one limited
            to a publisher (``plugins.price_dropped@<plugin key>:read``),
            through the one for every publisher.
        """
        area, _, limited = scope.partition("@")
        any_publisher = f"{area}:{limited.rpartition(':')[2]}" if limited else scope
        return scope in self._scopes or any_publisher in self._scopes

    async def publish(self, event: abi.PluginEvent) -> abi.PublishReply:
        """Append one event to the outbox (``env.EVENTS.publish``).

        Args:
            event: ``eventType`` (a ``[[events.producers]]`` type),
                ``schemaVersion``, ``deduplicationKey``, ``payload`` (``bytes``,
                or a JSON value the adapter encodes), ``occurredAtUnixMs``,
                ``correlationId`` and ``causationId``.

        Returns:
            ``{"ok": {"eventId", "duplicate"}}``, or ``{"err": ...}`` with
            ``forbidden`` for an ungranted type, ``payload_too_large`` past
            ``MAX_EVENT_PAYLOAD_BYTES``, or ``invalid_params``.
        """
        try:
            ok = await _settle(self._stub, "publish", dict(event or {}))
        except PluginError as err:
            return _err_arm(err)  # type: ignore[return-value]
        return {
            "ok": {
                "eventId": str(_get(ok, "eventId", "")),
                "duplicate": bool(_get(ok, "duplicate", False)),
            }
        }

    async def read(self, request: abi.EventReadRequest | None = None) -> abi.EventReadReply:
        """Read one page of past events this instance subscribes to (``env.EVENTS.read``).

        Args:
            request: ``after`` (cursor), ``sinceUnixMs``, ``types`` and ``limit``;
                omitted fields take their zero values.

        Returns:
            ``{"ok": {"events", "cursor", "more", "expiredEventIds",
            "truncated"}}``, or ``{"err": ...}`` with ``forbidden`` for an
            unconsented type, ``invalid_cursor`` for a stale cursor, or
            ``invalid_params``.
        """
        req = request or {}
        options: dict[str, Any] = {
            "after": str(_get(req, "after", "") or ""),
            "types": [str(t) for t in (_get(req, "types") or [])],
            "limit": int(_get(req, "limit", 0) or 0),
        }
        since = int(_get(req, "sinceUnixMs", 0) or 0)
        if since:
            options["sinceUnixMs"] = since
        try:
            page = await _settle(self._stub, "read", options)
        except PluginError as err:
            return _err_arm(err)  # type: ignore[return-value]
        return {
            "ok": {
                "events": list(_get(page, "events") or []),
                "cursor": str(_get(page, "cursor", "")),
                "more": bool(_get(page, "more", False)),
                "expiredEventIds": [str(i) for i in (_get(page, "expiredEventIds") or [])],
                "truncated": bool(_get(page, "truncated", False)),
            }
        }


def transport_events(stub: Any, scopes: Sequence[str] = ()) -> EventsBinding:
    """Wrap the adapter's granted events stub as an :class:`EventsBinding`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.
        scopes: Approved consent scopes, for :meth:`EventsBinding.granted`.

    Returns:
        The author-facing binding.
    """
    return EventsBinding(stub, scopes)


class QueueBinding:
    """``[[queues.producers]]`` binding (``env.<BINDING>``): Workers ``Queue``-shaped producer.

    The adapter isolate owns the queue grant and serves ``send`` over the
    granted channel; this wrapper converts Python bodies into the JS values
    the adapter stub expects.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def send(
        self,
        body: Any,
        *,
        content_type: str = "json",
        delay_seconds: int = 0,
    ) -> dict[str, Any]:
        """Send one message.

        Args:
            body: JSON value (default), ``str`` for ``text``, or ``bytes`` for ``bytes``.
            content_type: ``json``, ``text``, or ``bytes``.
            delay_seconds: Seconds before the message may be delivered.

        Returns:
            ``{"messageIds": [...]}`` with the outbox id the host assigned.
        """
        return await self.send_batch(
            [{"body": body, "content_type": content_type}], delay_seconds=delay_seconds
        )

    async def send_batch(
        self, messages: list[dict[str, Any]], *, delay_seconds: int = 0
    ) -> dict[str, Any]:
        """Send up to ``MAX_LIST_PAGE`` messages in order.

        Args:
            messages: ``{"body": ..., "content_type": ..., "delay_seconds": ...}`` entries.
            delay_seconds: Default delay for entries that carry none.

        Returns:
            ``{"messageIds": [...]}`` with the outbox ids in send order.
        """
        entries = []
        for message in messages or []:
            entries.append(
                {
                    "body": _get(message, "body"),
                    "contentType": str(
                        _get(message, "content_type") or _get(message, "contentType") or "json"
                    ),
                    "delaySeconds": int(
                        _get(message, "delay_seconds") or _get(message, "delaySeconds") or 0
                    ),
                }
            )
        out = (
            await _settle(
                self._stub, "sendBatch", entries, {"delaySeconds": int(delay_seconds or 0)}
            )
            or {}
        )
        return {"messageIds": [str(i) for i in (_get(out, "messageIds") or [])]}


def transport_queue(stub: Any) -> QueueBinding:
    """Wrap the adapter's granted queue stub as a :class:`QueueBinding`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return QueueBinding(stub)


def pack_embedding_vectors(vectors: Sequence[Sequence[float]]) -> bytes:
    """Pack embedding vectors into the wire form of ``AiTextEmbeddingsOutput["vectors"]``.

    Args:
        vectors: One vector per input text, all of one length.

    Returns:
        Little-endian 32-bit floats, concatenated.

    Raises:
        PluginError: ``internal`` when the vectors differ in length.
    """
    width = len(vectors[0]) if vectors else 0
    out = bytearray()
    for vector in vectors:
        if len(vector) != width:
            raise PluginError("internal", "embedding vectors differ in length")
        out += struct.pack(f"<{width}f", *vector)
    return bytes(out)


def unpack_embedding_vectors(data: bytes, dimensions: int) -> list[list[float]]:
    """Split the wire form of ``AiTextEmbeddingsOutput["vectors"]`` into vectors.

    Args:
        data: Little-endian 32-bit floats, concatenated.
        dimensions: Numbers per vector.

    Returns:
        One vector per ``dimensions`` numbers.

    Raises:
        PluginError: ``internal`` when the bytes are not whole vectors.
    """
    width = dimensions * 4
    if dimensions < 1 or len(data) % width != 0:
        raise PluginError("internal", "embedding bytes are not whole vectors")
    return [
        list(struct.unpack_from(f"<{dimensions}f", data, at)) for at in range(0, len(data), width)
    ]


def pack_speech_samples(samples: Sequence[int]) -> bytes:
    """Pack audio samples into the wire form of ``AiSpeechToTextInput["audio"]``.

    Args:
        samples: One channel of signed 16-bit samples at
            ``AI_SPEECH_SAMPLE_RATE_HZ``.

    Returns:
        Signed 16-bit little-endian samples, concatenated.

    Raises:
        PluginError: ``invalid_params`` when a sample does not fit 16 bits.
    """
    try:
        return struct.pack(f"<{len(samples)}h", *samples)
    except struct.error as err:
        raise PluginError("invalid_params", "audio samples must fit 16 bits") from err


def unpack_speech_samples(data: bytes) -> list[int]:
    """Split the wire form of ``AiSpeechToTextInput["audio"]`` into samples.

    Args:
        data: Signed 16-bit little-endian samples, concatenated.

    Returns:
        The samples.

    Raises:
        PluginError: ``invalid_params`` when the bytes are not whole samples.
    """
    if len(data) % 2 != 0:
        raise PluginError("invalid_params", "audio bytes are not whole samples")
    return list(struct.unpack(f"<{len(data) // 2}h", data))


def _sent(**fields: Any) -> dict[str, Any]:
    """The given fields without those left out.

    Args:
        **fields: Wire field names with their values; ``None`` is left out.

    Returns:
        The fields to send.
    """
    return {name: value for name, value in fields.items() if value is not None}


class _ActivityPart:
    """One part of ``env.ACTIVITY`` over the adapter's grant."""

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def _change(self, patron_id: str, kind: str, value: Any) -> abi.ActivityOutcome:
        """Make one change.

        Args:
            patron_id: The patron to act for.
            kind: ``ActivityChange`` member name.
            value: That member's value.

        Returns:
            What came of it.
        """
        edit = {"patronId": patron_id, "change": {"kind": kind, "value": value}}
        return (await _settle(self._stub, "change", edit))["outcome"]

    async def _list(
        self,
        kind: abi.ActivityKind,
        patron_id: str | None,
        work_id: str | None,
        cursor: str | None,
        limit: int | None,
    ) -> dict[str, Any]:
        """Look up one page of a kind.

        Args:
            kind: The kind of entry.
            patron_id: Only this patron's entries.
            work_id: Only entries about this work.
            cursor: Where the page before ended.
            limit: Most entries to return.

        Returns:
            ``{"entries": [...], "cursor": ...}``.
        """
        query = _sent(kind=kind, patronId=patron_id, workId=work_id, cursor=cursor, limit=limit)
        page = await _settle(self._stub, "list", query)
        entries = [entry["value"] for entry in page["entries"] if entry["kind"] == kind]
        return {"entries": entries, "cursor": page.get("cursor") or None}


class WishlistActivity(_ActivityPart):
    """``env.ACTIVITY.wishlist``: the books patrons wish for."""

    async def list(
        self,
        *,
        patron_id: str | None = None,
        work_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Look up open wishes (``activity.wishlist:read``).

        Args:
            patron_id: Only this patron's; needs ``activity.wishlist.identity:read``.
            work_id: Only entries about this work.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most entries to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            ``{"entries": [...], "cursor": ...}``; each entry is an
            ``abi.WishEntry`` and ``cursor`` is ``None`` on the last page.
        """
        return await self._list("wish", patron_id, work_id, cursor, limit)

    async def add(
        self,
        patron_id: str,
        book: abi.BookRef,
        *,
        title: str | None = None,
        authors: str | None = None,
    ) -> abi.ActivityOutcome:
        """Wish for a book (``activity.wishlist:write``).

        A book the library does not know is looked up in the stores by its
        ``asin``, ``isbn`` or ``productId``.

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            title: Title to show until the stores answer.
            authors: Authors to show until the stores answer.

        Returns:
            ``unchanged`` when the patron already wished for it.
        """
        return await self._change(
            patron_id, "addWish", _sent(book=book, title=title, authors=authors)
        )

    async def remove(self, patron_id: str, book: abi.BookRef) -> abi.ActivityOutcome:
        """Stop wishing for a book (``activity.wishlist:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.

        Returns:
            ``unchanged`` when there was no such wish.
        """
        return await self._change(patron_id, "removeWish", book)


class FollowsActivity(_ActivityPart):
    """``env.ACTIVITY.follows``: the series and people patrons follow."""

    async def list(
        self,
        *,
        patron_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Look up follows (``activity.follows:read``).

        Args:
            patron_id: Only this patron's; needs ``activity.follows.identity:read``.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most entries to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            ``{"entries": [...], "cursor": ...}``; each entry is an
            ``abi.FollowEntry`` and ``cursor`` is ``None`` on the last page.
        """
        return await self._list("follow", patron_id, None, cursor, limit)

    async def add(
        self, patron_id: str, kind: abi.ActivityFollowKind, followed_id: str
    ) -> abi.ActivityOutcome:
        """Follow a series or a person (``activity.follows:write``).

        Args:
            patron_id: The patron to act for.
            kind: ``series`` or ``person``.
            followed_id: The library's series or person id, as events carry it.

        Returns:
            ``unchanged`` when the patron already follows it.
        """
        return await self._change(patron_id, "addFollow", {"kind": kind, "id": followed_id})

    async def remove(
        self, patron_id: str, kind: abi.ActivityFollowKind, followed_id: str
    ) -> abi.ActivityOutcome:
        """Stop following one (``activity.follows:write``).

        Args:
            patron_id: The patron to act for.
            kind: ``series`` or ``person``.
            followed_id: The library's series or person id.

        Returns:
            ``unchanged`` when the patron did not follow it.
        """
        return await self._change(patron_id, "removeFollow", {"kind": kind, "id": followed_id})


class ProgressActivity(_ActivityPart):
    """``env.ACTIVITY.progress``: how far patrons are, and their shelves."""

    async def list(
        self,
        *,
        patron_id: str | None = None,
        work_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Look up positions (``activity.progress:read``).

        Args:
            patron_id: Only this patron's; needs ``activity.progress.identity:read``.
            work_id: Only entries about this work.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most entries to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            ``{"entries": [...], "cursor": ...}``; each entry is an
            ``abi.ProgressEntry`` and ``cursor`` is ``None`` on the last page.
        """
        return await self._list("progress", patron_id, work_id, cursor, limit)

    async def list_statuses(
        self,
        *,
        patron_id: str | None = None,
        work_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Look up reading statuses (``activity.progress:read``).

        Args:
            patron_id: Only this patron's; needs ``activity.progress.identity:read``.
            work_id: Only entries about this work.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most entries to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            ``{"entries": [...], "cursor": ...}``; each entry is an
            ``abi.ReadingStatusEntry`` and ``cursor`` is ``None`` on the last page.
        """
        return await self._list("readingStatus", patron_id, work_id, cursor, limit)

    async def set_position(
        self,
        patron_id: str,
        book: abi.BookRef,
        position_ms: int,
        *,
        changed_at_unix_ms: int | None = None,
    ) -> abi.ActivityOutcome:
        """Set how far a patron is (``activity.progress:write``).

        Args:
            patron_id: The patron to act for.
            book: The book; an edition is the clearest name.
            position_ms: Milliseconds from the start of the library's copy.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``outdated`` when the library holds a newer position.
        """
        value = _sent(book=book, positionMs=position_ms, changedAtUnixMs=changed_at_unix_ms)
        return await self._change(patron_id, "setPosition", value)

    async def set_finished(
        self,
        patron_id: str,
        book: abi.BookRef,
        finished: bool,
        *,
        changed_at_unix_ms: int | None = None,
    ) -> abi.ActivityOutcome:
        """Mark a book finished, or not (``activity.progress:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            finished: Whether the patron finished it.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``outdated`` when the library holds a newer change.
        """
        value = _sent(book=book, finished=finished, changedAtUnixMs=changed_at_unix_ms)
        return await self._change(patron_id, "setFinished", value)

    async def set_status(
        self,
        patron_id: str,
        book: abi.BookRef,
        status: abi.ReadingStatus,
        *,
        started_on: str | None = None,
        finished_on: str | None = None,
        changed_at_unix_ms: int | None = None,
    ) -> abi.ActivityOutcome:
        """Put a book on a shelf, or take it off (``activity.progress:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            status: The shelf; ``none`` takes the book off every shelf.
            started_on: The day the patron started, ``YYYY-MM-DD``; ``None`` keeps it.
            finished_on: The day the patron finished; ``None`` keeps it.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``outdated`` when the library holds a newer change.
        """
        value = _sent(
            book=book,
            status=status,
            startedOn=started_on,
            finishedOn=finished_on,
            changedAtUnixMs=changed_at_unix_ms,
        )
        return await self._change(patron_id, "setReadingStatus", value)


class RatingsActivity(_ActivityPart):
    """``env.ACTIVITY.ratings``: the stars patrons gave books."""

    async def list(
        self,
        *,
        patron_id: str | None = None,
        work_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Look up ratings (``activity.ratings:read``).

        Args:
            patron_id: Only this patron's; needs ``activity.ratings.identity:read``.
            work_id: Only entries about this work.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most entries to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            ``{"entries": [...], "cursor": ...}``; each entry is an
            ``abi.RatingEntry`` and ``cursor`` is ``None`` on the last page.
        """
        return await self._list("rating", patron_id, work_id, cursor, limit)

    async def save(
        self,
        patron_id: str,
        book: abi.BookRef,
        *,
        overall: float | None = None,
        performance: float | None = None,
        story: float | None = None,
        changed_at_unix_ms: int | None = None,
    ) -> abi.ActivityOutcome:
        """Rate a book (``activity.ratings:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            overall: Stars for the book, 0.5 to 5 in half steps; ``None`` keeps them.
            performance: Stars for the narration; ``None`` keeps them.
            story: Stars for the story; ``None`` keeps them.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``outdated`` when the library holds a newer rating.
        """
        value = _sent(
            book=book,
            overall=overall,
            performance=performance,
            story=story,
            changedAtUnixMs=changed_at_unix_ms,
        )
        return await self._change(patron_id, "setRating", value)

    async def remove(
        self, patron_id: str, book: abi.BookRef, *, changed_at_unix_ms: int | None = None
    ) -> abi.ActivityOutcome:
        """Remove the ratings of a book (``activity.ratings:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``unchanged`` when there was none.
        """
        value = _sent(book=book, changedAtUnixMs=changed_at_unix_ms)
        return await self._change(patron_id, "removeRating", value)


class ReviewsActivity(_ActivityPart):
    """``env.ACTIVITY.reviews``: which books patrons reviewed."""

    async def list(
        self,
        *,
        patron_id: str | None = None,
        work_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> dict[str, Any]:
        """Look up reviews, without their text (``activity.reviews:read``).

        Args:
            patron_id: Only this patron's; needs ``activity.reviews.identity:read``.
            work_id: Only entries about this work.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most entries to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            ``{"entries": [...], "cursor": ...}``; each entry is an
            ``abi.ReviewEntry`` and ``cursor`` is ``None`` on the last page.
        """
        return await self._list("review", patron_id, work_id, cursor, limit)

    async def save(
        self,
        patron_id: str,
        book: abi.BookRef,
        text: str,
        *,
        title: str | None = None,
        changed_at_unix_ms: int | None = None,
    ) -> abi.ActivityOutcome:
        """Write a review, which stays in the library (``activity.reviews:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            text: The review, plain text.
            title: Headline, plain text.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``outdated`` when the library holds a newer review.
        """
        value = _sent(book=book, title=title, text=text, changedAtUnixMs=changed_at_unix_ms)
        return await self._change(patron_id, "setReview", value)

    async def remove(
        self, patron_id: str, book: abi.BookRef, *, changed_at_unix_ms: int | None = None
    ) -> abi.ActivityOutcome:
        """Remove a review (``activity.reviews:write``).

        Args:
            patron_id: The patron to act for.
            book: The book, by exactly one id.
            changed_at_unix_ms: When the patron did it; ``None`` means now.

        Returns:
            ``unchanged`` when there was none.
        """
        value = _sent(book=book, changedAtUnixMs=changed_at_unix_ms)
        return await self._change(patron_id, "removeReview", value)


class ActivityBinding:
    """``ACTIVITY`` binding, present when an Administrator approved any part of it.

    A plugin asks for each part under ``[bindings.activity.*]``. A part is
    ``None`` when neither reading nor changing it is approved. Every method
    raises :class:`PluginError`: ``forbidden`` for what was not approved,
    ``invalid_params`` for a malformed call, ``not_found`` for a book or
    patron the library does not know, ``rate_limited`` past
    ``ACTIVITY_CALLS_PER_MINUTE``, ``unavailable`` when it is worth trying
    again.

    Attributes:
        wishlist: The books patrons wish for.
        follows: What patrons follow.
        progress: How far patrons are, and their shelves.
        ratings: The stars patrons gave.
        reviews: Which books patrons reviewed.
    """

    def __init__(self, stub: Any, scopes: list[str]) -> None:
        def approved(area: str) -> bool:
            """Whether reading or changing ``area`` is approved."""
            return f"activity.{area}:read" in scopes or f"activity.{area}:write" in scopes

        self.wishlist = WishlistActivity(stub) if approved("wishlist") else None
        self.follows = FollowsActivity(stub) if approved("follows") else None
        self.progress = ProgressActivity(stub) if approved("progress") else None
        self.ratings = RatingsActivity(stub) if approved("ratings") else None
        self.reviews = ReviewsActivity(stub) if approved("reviews") else None

    def __bool__(self) -> bool:
        """Whether any part is approved."""
        return any((self.wishlist, self.follows, self.progress, self.ratings, self.reviews))


class PatronsBinding:
    """``PATRONS`` binding, present when an Administrator approved ``[bindings.patrons]``.

    Each call counts against ``PATRON_CALLS_PER_MINUTE``; what is not
    approved raises ``forbidden``.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def list(self, *, cursor: str | None = None, limit: int | None = None) -> abi.PatronPage:
        """List the active patrons by name (``patrons:read``).

        Args:
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most patrons to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page.
        """
        return await _settle(self._stub, "patrons", _sent(cursor=cursor, limit=limit))

    async def link_url(self, external_id: str, label: str) -> abi.PatronLinkUrl:
        """Make a one-time address that links an outside account (``patrons:write``).

        Args:
            external_id: The outside account's id.
            label: The name the patron knows the account by.

        Returns:
            The address, to be handed to that person alone.
        """
        params = {"externalId": external_id, "label": label}
        return await _settle(self._stub, "linkUrl", params)

    async def linked(self, external_id: str) -> str | None:
        """Find the patron an outside account is linked to (``patrons:write``).

        Args:
            external_id: The outside account's id.

        Returns:
            The patron, or ``None`` when it is linked to nobody.
        """
        reply = await _settle(self._stub, "linked", external_id) or {}
        return reply.get("patronId") or None

    async def unlink(self, external_id: str) -> None:
        """Remove the link of an outside account, if there is one (``patrons:write``).

        Args:
            external_id: The outside account's id.
        """
        await _settle(self._stub, "unlink", external_id)

    async def redeem_code(
        self,
        kind: abi.LinkCodeKind,
        *,
        code: str | None = None,
        code_hash: str | None = None,
        external_id: str | None = None,
        label: str | None = None,
    ) -> str | None:
        """Use up a link code someone made in the web app (``patrons:write``).

        A patron's code links the account it was typed from to them. A code
        that does not work, or is mistyped, raises ``not_found``.

        Args:
            kind: Whom the code is for: ``"patron"`` or ``"library"``.
            code: The code as it was typed.
            code_hash: Its hash instead, as ``LinkCodeMade`` gave it.
            external_id: For a patron's code, the outside account's id.
            label: For a patron's code, the name the patron knows it by.

        Returns:
            Whom the account is now linked to; ``None`` for a library's code.
        """
        params = _sent(
            kind=kind, code=code, codeHash=code_hash, externalId=external_id, label=label
        )
        reply = await _settle(self._stub, "redeemCode", params) or {}
        return reply.get("patronId") or None


class LibraryBooks:
    """``env.LIBRARY.books``: the books the library has."""

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def search(
        self,
        query: str | None = None,
        *,
        for_patron: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> abi.BookPage:
        """Find books by words, the best first, or walk all of them by title.

        Args:
            query: Words of a title, author, narrator or series; ``None``
                walks every book.
            for_patron: Only what this patron may see.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most books to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page.
        """
        params = _sent(query=query, forPatron=for_patron, cursor=cursor, limit=limit)
        return await _settle(self._stub, "books", params)

    async def get(self, book: abi.BookRef, *, for_patron: str | None = None) -> abi.LibraryBook:
        """Read one book with its editions, series and people.

        Args:
            book: The book, by exactly one id.
            for_patron: Only if this patron may see it.

        Returns:
            The book; an episode answers its podcast.
        """
        return await _settle(self._stub, "book", _sent(book=book, forPatron=for_patron))

    async def names(
        self,
        kind: abi.LibraryNameKind,
        *,
        for_patron: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> abi.NamePage:
        """List the series, authors or narrators of the library's books by name.

        Args:
            kind: Which: ``series``, ``author`` or ``narrator``.
            for_patron: Only those of books this patron may see.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most names to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page.
        """
        query = _sent(kind=kind, forPatron=for_patron, cursor=cursor, limit=limit)
        return await _settle(self._stub, "names", query)


class LibraryDownloads:
    """``env.LIBRARY.downloads``: how far downloads are, and asking for one."""

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def list(
        self,
        state: abi.DownloadFilter = "all",
        *,
        work_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> abi.DownloadPage:
        """List downloads (``library.downloads:read``).

        Args:
            state: Which states.
            work_id: Only the editions of this book.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most downloads to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page, in an order that does not say when they were asked for.
        """
        query = _sent(state=state, workId=work_id, cursor=cursor, limit=limit)
        return await _settle(self._stub, "downloads", query)

    async def request(
        self, book: abi.BookRef, *, for_patron: str | None = None
    ) -> abi.DownloadAskOutcome:
        """Ask for a download of a book that a store account here holds.

        Needs ``library.downloads:write``. It waits its turn like any other.

        Args:
            book: The book, by exactly one id.
            for_patron: The patron it is for, within their own limits.

        Returns:
            ``unchanged`` when the library has the book, or was asked before.
        """
        ask = _sent(book=book, forPatron=for_patron)
        return (await _settle(self._stub, "requestDownload", ask))["outcome"]


class LibraryHoldings:
    """``env.LIBRARY.holdings``: who bought or shared which editions."""

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def list(
        self,
        *,
        work_id: str | None = None,
        patron_id: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> abi.HoldingPage:
        """List holdings.

        They name patrons only when ``library.holdings.identity:read`` is
        approved too.

        Args:
            work_id: Only holdings of this book.
            patron_id: Only this patron's; needs
                ``library.holdings.identity:read``.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most holdings to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page, in an order that says nothing about who they belong to.
        """
        query = _sent(workId=work_id, patronId=patron_id, cursor=cursor, limit=limit)
        return await _settle(self._stub, "holdings", query)


class LibraryListings:
    """``env.LIBRARY.listings``: what the stores say about the editions held.

    It names no account and no patron.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def list(self, *, cursor: str | None = None, limit: int | None = None) -> abi.ListingPage:
        """List what each store says about each edition.

        Args:
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most listings to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page, in an order that says nothing about the editions.
        """
        return await _settle(self._stub, "listings", _sent(cursor=cursor, limit=limit))


class LibraryFingerprints:
    """``env.LIBRARY.fingerprints``: what the stored audio sounds like.

    A fingerprint identifies a recording and cannot be played.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def list(
        self, *, cursor: str | None = None, limit: int | None = None
    ) -> abi.FingerprintPage:
        """List the stored copies whose every audio file has a fingerprint.

        Args:
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most copies to return, at most ``MAX_ACTIVITY_PAGE``.

        Returns:
            One page, by edition; it can hold fewer copies than asked for
            while more follow.
        """
        return await _settle(self._stub, "fingerprints", _sent(cursor=cursor, limit=limit))

    async def get(self, digest: str, offset: int = 0) -> abi.FingerprintBytes:
        """Read one fingerprint's bytes, which together hash to its digest.

        Args:
            digest: ``digest`` of the fingerprint.
            offset: First byte wanted.

        Returns:
            At most ``MAX_FINGERPRINT_READ_BYTES`` bytes, and the size of the
            whole fingerprint.
        """
        read = {"digest": digest, "offset": offset}
        answer = await _settle(self._stub, "fingerprint", read)
        return {"bytes": bytes(answer["bytes"]), "size": answer["size"]}


class LibraryBinding:
    """``LIBRARY`` binding, present when an Administrator approved any part of it.

    A plugin asks for each part under ``[bindings.library.*]``. A part is
    ``None`` when neither reading nor changing it is approved. A lookup with
    ``for_patron`` answers only what that patron may see. Every method
    raises :class:`PluginError`: ``forbidden`` for what was not approved,
    ``invalid_params`` for a malformed call, ``not_found`` for a book or
    patron the library does not know, ``rate_limited`` past
    ``LIBRARY_CALLS_PER_MINUTE``, ``unavailable`` when it is worth trying
    again.

    Attributes:
        books: The books the library has.
        downloads: How far downloads are, and asking for one.
        holdings: Who bought or shared which editions.
        fingerprints: What the stored audio sounds like.
        listings: What the stores say about the editions held.
    """

    def __init__(self, stub: Any, scopes: list[str]) -> None:
        downloads = "library.downloads:read" in scopes or "library.downloads:write" in scopes
        self.books = LibraryBooks(stub) if "library.books:read" in scopes else None
        self.downloads = LibraryDownloads(stub) if downloads else None
        self.holdings = LibraryHoldings(stub) if "library.holdings:read" in scopes else None
        prints = "library.fingerprints:read" in scopes
        self.fingerprints = LibraryFingerprints(stub) if prints else None
        listings = "library.listings:read" in scopes
        self.listings = LibraryListings(stub) if listings else None

    def __bool__(self) -> bool:
        """Whether any part is approved."""
        return any((self.books, self.downloads, self.holdings, self.fingerprints, self.listings))


class DiscoverShelves:
    """``env.DISCOVER.shelves``: what the library recommends to a patron."""

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def list(self, patron_id: str) -> list[abi.ShelfInfo]:
        """List a patron's shelves in the order they see them.

        Args:
            patron_id: Whose.

        Returns:
            The shelves; none while the library has not worked them out yet.
        """
        return (await _settle(self._stub, "shelves", patron_id))["shelves"]

    async def get(
        self,
        patron_id: str,
        shelf_id: str,
        *,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> abi.StoreBookPage:
        """List the books on one shelf, the best first.

        Args:
            patron_id: Whose shelf.
            shelf_id: ``shelfId`` of the shelf.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most books to return, at most ``MAX_STORE_BOOK_PAGE``.

        Returns:
            One page.
        """
        query = _sent(patronId=patron_id, shelfId=shelf_id, cursor=cursor, limit=limit)
        return await _settle(self._stub, "shelf", query)


class DiscoverBinding:
    """``DISCOVER`` binding, present when an Administrator approved any part of it.

    A plugin asks for ``[bindings.discover.search]``,
    ``[bindings.discover.shelves]`` and ``[bindings.discover.matches]``. Only
    :meth:`matches` answers prices, to a patron who may see them. Every method
    raises :class:`PluginError` as :class:`LibraryBinding`'s do, with
    ``DISCOVER_CALLS_PER_MINUTE`` as its budget.

    Attributes:
        shelves: What the library recommends to a patron; ``None`` when that
            is not approved.
    """

    def __init__(self, stub: Any, scopes: list[str]) -> None:
        self._stub = stub
        self._searches = "discover.search:read" in scopes
        self._matches = "discover.matches:read" in scopes
        self.shelves = DiscoverShelves(stub) if "discover.shelves:read" in scopes else None

    def __bool__(self) -> bool:
        """Whether any part is approved."""
        return self._searches or self._matches or self.shelves is not None

    async def search(
        self,
        query: str,
        *,
        for_patron: str | None = None,
        cursor: str | None = None,
        limit: int | None = None,
    ) -> abi.StoreBookPage:
        """Search the stores the library is connected to (``discover.search:read``).

        Args:
            query: What to look for, at least 2 bytes.
            for_patron: Only what this patron may see.
            cursor: ``cursor`` of the page before; ``None`` starts over.
            limit: Most books to return, at most ``MAX_STORE_BOOK_PAGE``.

        Returns:
            One page, the best first. With ``for_patron`` it can hold fewer
            books than asked for, or none, while more follow.
        """
        params = _sent(query=query, forPatron=for_patron, cursor=cursor, limit=limit)
        return await _settle(self._stub, "stores", params)

    async def matches(
        self,
        patron_id: str,
        books: Sequence[abi.MatchBook],
        *,
        with_offers: bool = False,
        radar_limit: int | None = None,
    ) -> list[abi.BookMatch]:
        """Say how well books go with a patron's taste (``discover.matches:read``).

        Also says whether the library has them where that patron can see it.
        Keep the answer between you and that patron: it tells what they like.

        Args:
            patron_id: Whose taste.
            books: The books, from anywhere, at most ``MAX_MATCH_BOOKS``.
            with_offers: Also ask the stores where the patron can buy or hear
                each, for at most ``MAX_OFFER_BOOKS`` books.
            radar_limit: Request 1 to 6 private taste axes for one book.
                Requires ``library.books:read`` and a known score.

        Returns:
            One match for each book, in the order asked.
        """
        query = _sent(
            patronId=patron_id, books=list(books), withOffers=with_offers, radarLimit=radar_limit
        )
        return (await _settle(self._stub, "matches", query))["books"]


class AiBinding:
    """``AI`` binding, present when ``plugin.toml`` lists tasks under ``[ai].calls``.

    The host routes each run to the deployed plugin that serves the model.
    The adapter isolate owns the ai grant; this wrapper converts Python
    values into the JS values the adapter stub expects.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def run(
        self,
        model: str,
        *,
        text: str | list[str] | None = None,
        role: abi.AiTextRole = "document",
        audio: bytes | Sequence[int] | None = None,
        language: str | None = None,
        hints: Sequence[str] | None = None,
    ) -> dict[str, Any]:
        """Run one model on one input (``env.AI.run``).

        Pass ``text`` to a text-embedding model, or ``audio`` to a
        speech-to-text model.

        Args:
            model: ``@<plugin id>/<model id>``, or a task alias
                (``@library/text-embeddings``, ``@library/speech-to-text``)
                for the model the library chose.
            text: One text or a batch (at most ``MAX_AI_EMBED_TEXTS``), none empty.
            role: ``document`` for stored content, ``query`` for a search
                query matched against documents.
            audio: One channel at ``AI_SPEECH_SAMPLE_RATE_HZ``, as signed
                16-bit little-endian ``bytes`` or as a sequence of samples:
                at most ``MAX_AI_SPEECH_AUDIO_BYTES`` bytes and no longer
                than the model's ``maxAudioMs``.
            language: BCP 47 tag of the language spoken, when known.
            hints: Names and unusual words likely to be spoken, at most
                ``MAX_AI_SPEECH_HINTS``. A model may ignore them.

        Returns:
            For text, ``{"shape": [texts, dimensions], "data": [[...], ...],
            "model": ..., "revision": ..., "fallbacks": [...]}``; vectors are
            comparable only when their model and revision match. For audio,
            ``{"text": ..., "words": [{"text", "startMs", "endMs"}, ...],
            "model": ..., "revision": ...}`` with ``language`` and
            ``confidence`` (1 to 100) when the model states them; ``words``
            is empty when the model lists no word times.

        Raises:
            PluginError: ``invalid_params`` for a malformed run, ``not_found``
                when nothing deployed serves the model, ``forbidden`` for a
                task that is not granted, ``rate_limited`` past the plugin's
                budget, ``deadline_exceeded`` or ``unavailable`` when the
                model plugin cannot answer.
        """
        if not isinstance(model, str) or not model:
            raise PluginError("invalid_params", "run requires a model name")
        if audio is not None:
            if text is not None:
                raise PluginError("invalid_params", "run takes text or audio, not both")
            return await self._transcribe(model, audio, language, hints)
        texts = [text] if isinstance(text, str) else text
        if not isinstance(texts, list) or any(not isinstance(t, str) for t in texts):
            raise PluginError("invalid_params", "run requires text as a string or strings")
        reply = await _settle(self._stub, "run", model, {"text": texts, "role": role}) or {}
        shape = [int(n) for n in (_get(reply, "shape") or [0, 0])]
        return {
            "shape": shape,
            "data": [[float(n) for n in row] for row in (_get(reply, "data") or [])],
            "model": str(_get(reply, "model", model)),
            "revision": str(_get(reply, "revision", "")),
            "fallbacks": [int(n) for n in (_get(reply, "fallbacks") or [])],
        }

    async def _transcribe(
        self,
        model: str,
        audio: bytes | Sequence[int],
        language: str | None,
        hints: Sequence[str] | None,
    ) -> dict[str, Any]:
        """Run one speech-to-text model on one stretch of audio.

        Args:
            model: Model name or task alias.
            audio: Sample bytes or samples.
            language: Language spoken, when known.
            hints: Words likely to be spoken.

        Returns:
            The text, its words and the model that wrote them.

        Raises:
            PluginError: ``invalid_params`` for audio or hints of the wrong
                type; otherwise the host's refusal.
        """
        if isinstance(audio, (bytes, bytearray, memoryview)):
            data = bytes(audio)
        elif isinstance(audio, Sequence) and not isinstance(audio, str):
            data = pack_speech_samples(audio)
        else:
            raise PluginError("invalid_params", "run requires audio as bytes or samples")
        listed = list(hints or [])
        if isinstance(hints, str) or any(not isinstance(h, str) for h in listed):
            raise PluginError("invalid_params", "run requires hints as strings")
        request = _sent(audio=data, language=language or None, hints=listed)
        reply = await _settle(self._stub, "run", model, request) or {}
        heard: dict[str, Any] = {
            "text": str(_get(reply, "text", "")),
            "words": [
                {
                    "text": str(_get(word, "text", "")),
                    "startMs": int(_get(word, "startMs", 0)),
                    "endMs": int(_get(word, "endMs", 0)),
                }
                for word in (_get(reply, "words") or [])
            ],
            "model": str(_get(reply, "model", model)),
            "revision": str(_get(reply, "revision", "")),
        }
        spoken = _get(reply, "language")
        if spoken:
            heard["language"] = str(spoken)
        sure = _get(reply, "confidence")
        if sure:
            heard["confidence"] = int(sure)
        return heard


def transport_ai(stub: Any) -> AiBinding:
    """Wrap the adapter's granted ai stub as an :class:`AiBinding`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return AiBinding(stub)


class NotifyReport(TypedDict):
    """One report a notifier makes through :meth:`NotifyBinding.report`.

    Attributes:
        eventId: The service's id for this report; the host applies each id
            once per instance.
        kind: What happened; must be listed in ``[notifier].delivery_reports``.
        message: The ``providerId`` or ``messageId`` the send answered.
        recipient: Recipient key the report is about; leave out for the whole
            message.
        code: Short machine code (``5.1.1``), never the service's own text.
        occurredAtMs: When the service says it happened, in Unix milliseconds.
    """

    eventId: str
    kind: abi.NotifyReportKind
    message: str
    recipient: NotRequired[str]
    code: NotRequired[str]
    occurredAtMs: NotRequired[int]


class NotifySendResult(TypedDict, total=False):
    """What a notifier's ``send`` answers: any part of a ``NotifySent``.

    Attributes:
        providerId: The service's id for the message, when it gives one.
        messageId: The id the plugin itself gave the message, the same on
            every attempt.
        state: How far the message got; ``accepted`` when left out.
            ``deferred`` and ``rejected`` are for ``recipients`` only: raise an
            error when the whole message was put off or refused.
        recipients: What happened to each recipient of a message with several.
    """

    providerId: str
    messageId: str
    state: abi.NotifySendState
    recipients: list[abi.NotifyRecipientResult]


class NotifyBinding:
    """``NOTIFY`` binding for ``[[notifications.types]]`` or ``[notifier].delivery_reports``.

    The host routes each raise by the administrators' rules and each
    patron's preferences; the plugin never learns where it went. The adapter
    isolate owns the notify grant; this wrapper converts Python values into
    the JS values the adapter stub expects.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def raise_(
        self,
        notification_type: str,
        *,
        fields: list[abi.NotificationField] | dict[str, str] | None = None,
        patron_id: str = "",
        link_path: str = "",
        group_key: str = "",
        alert_action: abi.NotificationAlertAction = "none",
        alert_key: str = "",
    ) -> abi.NotifyRaised:
        """Raise one declared notification type (``env.NOTIFY.raise``).

        Args:
            notification_type: Type id from ``[[notifications.types]]``,
                without a plugin prefix.
            fields: Labelled values as ``{"name", "value"}`` rows or a plain
                ``name -> value`` dict (at most ``MAX_NOTIFICATION_FIELDS``).
            patron_id: Patron the notification is for; required for a
                ``patron`` type and must be inside the invocation's account scope.
            link_path: Path inside the library to link to (``/books/42``).
            group_key: Notifications with one group key may be threaded together.
            alert_action: ``none``, ``trigger`` or ``resolve``.
            alert_key: Alert to open or close; required unless ``alert_action``
                is ``none``.

        Returns:
            ``{"notificationId": ...}`` the host assigned.

        Raises:
            PluginError: ``invalid_params`` for an undeclared type or a
                malformed raise, ``forbidden`` for a patron outside the account
                scope, ``rate_limited`` past the per-instance raise budget.
        """
        if not isinstance(notification_type, str) or not notification_type:
            raise PluginError("invalid_params", "raise requires notification_type")
        if fields is None:
            rows: list[dict[str, str]] = []
        elif isinstance(fields, dict):
            rows = [{"name": str(k), "value": str(v)} for k, v in fields.items()]
        else:
            rows = [
                {"name": str(_get(f, "name", "")), "value": str(_get(f, "value", ""))}
                for f in fields
            ]
        raise_params: dict[str, Any] = {
            "notificationType": notification_type,
            "fields": rows,
            "alertAction": alert_action or "none",
        }
        if patron_id:
            raise_params["patronId"] = patron_id
        if link_path:
            raise_params["linkPath"] = link_path
        if group_key:
            raise_params["groupKey"] = group_key
        if alert_key:
            raise_params["alertKey"] = alert_key
        reply = await _settle(self._stub, "raise", raise_params) or {}
        return {"notificationId": str(_get(reply, "notificationId", ""))}

    async def report(self, reports: list[NotifyReport]) -> abi.NotifyReported:
        """Report what became of messages this instance sent (``env.NOTIFY.report``).

        Call it from a ``[[webhooks]]`` handler that has verified the
        service's signature. The host applies each ``eventId`` once and in
        any order.

        Args:
            reports: 1 to ``MAX_NOTIFY_REPORTS`` reports; ``occurredAtMs`` may
                be left out.

        Returns:
            How many were ``recorded`` or ``ignored``, and the ``unmatched``
            event ids that name no message of this instance (offer those again
            later: a report can outrun the ``send`` it is about).

        Raises:
            PluginError: ``invalid_params`` for a malformed report,
                ``forbidden`` for a kind the manifest does not declare,
                ``rate_limited`` past the plugin's report budget.
        """
        if not reports:
            raise PluginError("invalid_params", "report requires at least one report")
        rows: list[dict[str, Any]] = []
        for report in reports:
            row: dict[str, Any] = {
                "eventId": _get(report, "eventId"),
                "kind": _get(report, "kind"),
                "message": _get(report, "message"),
                "occurredAtMs": int(_get(report, "occurredAtMs") or 0),
            }
            for optional in ("recipient", "code"):
                if value := _get(report, optional):
                    row[optional] = value
            rows.append(row)
        reply = await _settle(self._stub, "report", rows) or {}
        return {
            "recorded": int(_get(reply, "recorded", 0)),
            "ignored": int(_get(reply, "ignored", 0)),
            "unmatched": [str(event) for event in (_get(reply, "unmatched") or [])],
        }


def transport_notify(stub: Any) -> NotifyBinding:
    """Wrap the adapter's granted notify stub as a :class:`NotifyBinding`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return NotifyBinding(stub)


class KvNamespace:
    """``[[kv_namespaces]]`` binding (``env.<BINDING>``): Workers ``KVNamespace``-shaped storage.

    The host serves the namespace from the library database, scoped to this
    plugin and the namespace the row names, so values follow the instance
    across hosts. The adapter isolate owns the kv grant; this wrapper converts
    Python values into the JS values the adapter stub expects.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def get(self, key: str, type: str = "text") -> Any:
        """Read one key.

        Args:
            key: Key, at most ``MAX_KV_KEY_BYTES`` UTF-8 bytes.
            type: ``text`` (``str``), ``json`` (decoded value), or ``bytes``.

        Returns:
            The value, or ``None`` when absent or expired.
        """
        value, _ = await self.get_with_metadata(key, type)
        return value

    async def get_with_metadata(self, key: str, type: str = "text") -> tuple[Any, Any]:
        """Read one key with its metadata.

        Args:
            key: Key to read.
            type: ``text``, ``json``, or ``bytes``.

        Returns:
            ``(value, metadata)``; both ``None`` when absent.
        """
        js_type = "arrayBuffer" if type == "bytes" else type
        if js_type not in ("text", "json", "arrayBuffer"):
            raise ValueError(f"unknown kv value type `{type}`")
        reply = await _settle(self._stub, "getWithMetadata", key, js_type) or {}
        value = _get(reply, "value")
        if js_type == "arrayBuffer" and value is not None and not isinstance(value, bytes):
            value = bytes(py(value) or b"")
        return value, _get(reply, "metadata")

    async def put(
        self,
        key: str,
        value: str | bytes,
        *,
        expiration: int | None = None,
        expiration_ttl: int | None = None,
        metadata: Any = None,
    ) -> None:
        """Write one key, replacing any previous value and metadata.

        Args:
            key: Key to write.
            value: ``str`` (stored as UTF-8) or ``bytes``.
            expiration: Absolute expiry in seconds since the Unix epoch.
            expiration_ttl: Relative expiry in seconds from the write.
            metadata: JSON-serializable metadata.
        """
        options: dict[str, Any] = {}
        if expiration is not None:
            options["expiration"] = int(expiration)
        if expiration_ttl is not None:
            options["expirationTtl"] = int(expiration_ttl)
        if metadata is not None:
            options["metadata"] = metadata
        await _settle(self._stub, "put", key, value, options)

    async def delete(self, key: str) -> None:
        """Delete one key; a missing key is not an error."""
        await _settle(self._stub, "delete", key)

    async def list(self, *, prefix: str = "", cursor: str = "", limit: int = 0) -> dict[str, Any]:
        """List keys in lexical order, one page at a time.

        Args:
            prefix: Only keys starting with this prefix.
            cursor: Cursor from a previous page.
            limit: Most keys to return (host default when 0).

        Returns:
            ``{"keys": [{"name", "expiration"?, "metadata"?}], "list_complete": bool, "cursor"?: str}``.
        """
        options: dict[str, Any] = {}
        if prefix:
            options["prefix"] = prefix
        if cursor:
            options["cursor"] = cursor
        if limit:
            options["limit"] = int(limit)
        reply = await _settle(self._stub, "list", options) or {}
        return dict(reply) if isinstance(reply, dict) else {"keys": [], "list_complete": True}


def transport_kv(stub: Any) -> KvNamespace:
    """Wrap the adapter's granted KV stub as a :class:`KvNamespace`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return KvNamespace(stub)


class Bucket:
    """``[[buckets]]`` binding (``env.<BINDING>``): R2-bucket-shaped object storage.

    The operator maps the binding to a folder of one storage destination on
    the consent form; keys are relative to that folder and can never reach
    outside it. Every call goes through the host's storage backend. The
    adapter isolate owns the bucket grant; this wrapper converts Python
    values into the JS values the adapter stub expects.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def head(self, key: str) -> dict[str, Any] | None:
        """Metadata for one key.

        Args:
            key: Key inside the bucket (``/``-separated segments).

        Returns:
            ``{"key", "size", "contentType"?, "etag"?, "modifiedAtMs"?}``, or
            ``None`` when the key does not exist.
        """
        reply = await _settle(self._stub, "head", key)
        return dict(reply) if isinstance(reply, dict) else None

    async def list(self, *, prefix: str = "", cursor: str = "", limit: int = 0) -> dict[str, Any]:
        """List keys in lexical order, one page at a time.

        Args:
            prefix: Only keys starting with this prefix (may end mid-segment).
            cursor: ``nextCursor`` from the previous page.
            limit: Most keys to return (host default when 0).

        Returns:
            ``{"objects": [{"key", "size", ...}], "nextCursor"?: str}``.
        """
        options: dict[str, Any] = {"prefix": prefix}
        if cursor:
            options["cursor"] = cursor
        if limit:
            options["limit"] = int(limit)
        reply = await _settle(self._stub, "list", options) or {}
        return dict(reply) if isinstance(reply, dict) else {"objects": []}

    async def get(
        self, key: str, *, offset: int | None = None, length: int | None = None
    ) -> dict[str, Any]:
        """Stream one object, or a byte range of it.

        Args:
            key: Key inside the bucket.
            offset: First byte to read.
            length: Most bytes to read from ``offset``.

        Returns:
            ``{"meta": {"key", "size", ...}, "body": AsyncIterator[bytes]}``.

        Raises:
            PluginError: ``not_found`` when the key does not exist.
        """
        options: dict[str, Any] = {}
        if offset is not None or length is not None:
            span: dict[str, Any] = {"offset": int(offset or 0)}
            if length is not None:
                span["length"] = int(length)
            options["range"] = span
        reply = await _settle(self._stub, "get", key, options) or {}
        body = _get(reply, "body")
        return {
            "meta": dict(py(_get(reply, "meta")) or {}),
            "body": _reader_chunks(body) if hasattr(body, "getReader") else _empty_chunks(),
        }

    async def put(
        self,
        key: str,
        body: bytes | str | AsyncIterator[bytes],
        *,
        content_type: str | None = None,
        content_length: int | None = None,
    ) -> dict[str, Any]:
        """Write one object, replacing any previous one.

        Args:
            key: Key inside the bucket.
            body: ``bytes``, ``str`` (UTF-8) or an async iterator of ``bytes``,
                which streams without being held whole in memory.
            content_type: MIME type to store with the object.
            content_length: Exact length, when known ahead of a stream.

        Returns:
            ``{"key", "bytesWritten", "etag"?}``.
        """
        if isinstance(body, str):
            body = body.encode()
        payload: Any = (
            bytes(body)
            if isinstance(body, (bytes, bytearray, memoryview))
            else _js_byte_stream(body.__aiter__())
        )
        options: dict[str, Any] = {}
        if content_type:
            options["contentType"] = content_type
        if content_length is not None:
            options["contentLength"] = int(content_length)
        elif isinstance(payload, bytes):
            options["contentLength"] = len(payload)
        reply = await _settle(self._stub, "put", key, payload, options) or {}
        return dict(reply) if isinstance(reply, dict) else {}

    async def delete(self, key: str) -> None:
        """Delete one key; a missing key is not an error."""
        await _settle(self._stub, "delete", key)


async def _empty_chunks() -> AsyncIterator[bytes]:
    """An empty body, for a reply that carried no stream."""
    for chunk in ():
        yield chunk


def transport_bucket(stub: Any) -> Bucket:
    """Wrap the adapter's granted bucket stub as a :class:`Bucket`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return Bucket(stub)


# ---------------------------------------------------------------------------
# ``[[metrics.datasets]]``: Workers Analytics Engine's ``writeDataPoint``
# ---------------------------------------------------------------------------

DataPointValue = str | bytes | bytearray | memoryview | None
"""A blob or index value: text, bytes, or ``None``."""

_PENDING_DATA_POINT_SENDS: set[asyncio.Future[None]] = set()
"""Buffered writes on their way to the host; the dispatch awaits them before it settles."""


@dataclass
class _DataPointBudget:
    """What one invocation's dataset bindings share: the point count.

    Attributes:
        written: Points written so far in the invocation.
    """

    written: int = 0


def _wire_data_value(value: Any, what: str, at: int) -> tuple[Any, int]:
    """One blob or index in wire form, with its size in bytes.

    Args:
        value: The value the plugin wrote.
        what: ``blob`` or ``index``, for the error.
        at: Position from 1, for the error.

    Returns:
        The wire value (``str``, ``None`` or ``{"b64": str}``) and its size.

    Raises:
        PluginError: ``invalid_params`` for a value of another type.
    """
    if value is None:
        return None, 0
    if isinstance(value, str):
        return value, len(value.encode())
    if isinstance(value, (bytes, bytearray, memoryview)):
        raw = bytes(value)
        return {"b64": _b64(raw)}, len(raw)
    raise PluginError.from_wire("invalid_params", f"{what}{at} must be a str, bytes or None")


def wire_data_point(point: Mapping[str, Any] | None) -> dict[str, list[Any]]:
    """Check one data point against the per-point limits and put it in wire form.

    Args:
        point: ``{"blobs", "doubles", "indexes"}``, each optional.

    Returns:
        ``{"blobs", "doubles", "indexes"}`` as the host's ``/metrics/write``
        route reads them (bytes as ``{"b64": ...}``).

    Raises:
        PluginError: ``invalid_params`` naming the first limit broken.
    """
    data = point or {}
    blobs = data.get("blobs") or []
    doubles = data.get("doubles") or []
    indexes = data.get("indexes") or []
    if not all(isinstance(v, (list, tuple)) for v in (blobs, doubles, indexes)):
        raise PluginError.from_wire("invalid_params", "blobs, doubles and indexes must be lists")
    if len(blobs) > MAX_DATA_POINT_BLOBS:
        raise PluginError.from_wire(
            "invalid_params",
            f"a data point has {len(blobs)} blobs; max is {MAX_DATA_POINT_BLOBS}",
        )
    if len(doubles) > MAX_DATA_POINT_DOUBLES:
        raise PluginError.from_wire(
            "invalid_params",
            f"a data point has {len(doubles)} doubles; max is {MAX_DATA_POINT_DOUBLES}",
        )
    if len(indexes) > MAX_DATA_POINT_INDEXES:
        raise PluginError.from_wire(
            "invalid_params",
            f"a data point has {len(indexes)} indexes; max is {MAX_DATA_POINT_INDEXES}",
        )
    wire_doubles: list[float] = []
    for at, value in enumerate(doubles, start=1):
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise PluginError.from_wire("invalid_params", f"double{at} must be a finite number")
        number = float(value)
        if number != number or number in (float("inf"), float("-inf")):
            raise PluginError.from_wire("invalid_params", f"double{at} must be a finite number")
        wire_doubles.append(number)
    blob_bytes = 0
    wire_blobs: list[Any] = []
    for at, value in enumerate(blobs, start=1):
        wire, size = _wire_data_value(value, "blob", at)
        blob_bytes += size
        wire_blobs.append(wire)
    if blob_bytes > MAX_DATA_POINT_BLOB_BYTES:
        raise PluginError.from_wire(
            "invalid_params",
            f"a data point's blobs are {blob_bytes} bytes; max is {MAX_DATA_POINT_BLOB_BYTES}",
        )
    wire_indexes: list[Any] = []
    for at, value in enumerate(indexes, start=1):
        wire, size = _wire_data_value(value, "index", at)
        if size > MAX_DATA_POINT_INDEX_BYTES:
            raise PluginError.from_wire(
                "invalid_params",
                f"a data point's index is {size} bytes; max is {MAX_DATA_POINT_INDEX_BYTES}",
            )
        wire_indexes.append(wire)
    return {"blobs": wire_blobs, "doubles": wire_doubles, "indexes": wire_indexes}


class MetricsDataset:
    """``[[metrics.datasets]]`` binding (``env.<BINDING>``), shaped like Workers Analytics Engine.

    The host aggregates each point into OTLP metrics named
    ``<dataset>.<double name>``, with the blobs as attributes, and sends them
    to every observability destination that takes metrics.
    :meth:`write_data_point` checks a point at once and raises for a bad one,
    then buffers it; the buffer is sent once the handler yields, and the
    dispatch waits for it before it answers, so a handler never awaits a
    write. One invocation writes at most ``MAX_DATA_POINTS_PER_INVOCATION``
    points across its dataset bindings.
    """

    def __init__(self, stub: Any, budget: _DataPointBudget) -> None:
        self._stub = stub
        self._budget = budget
        self._buffer: list[dict[str, list[Any]]] = []
        self._scheduled = False

    def write_data_point(self, point: Mapping[str, Any] | None = None) -> None:
        """Write one data point; returns at once.

        Args:
            point: ``blobs`` (attributes, at most 20 and 16 KiB together),
                ``doubles`` (values, at most 20, each finite) and ``indexes``
                (the sampling key, at most one of at most 96 bytes).

        Raises:
            PluginError: ``invalid_params`` for a point past a limit,
                ``limit_exceeded`` past ``MAX_DATA_POINTS_PER_INVOCATION``
                points in one invocation.
        """
        wire = wire_data_point(point)
        if self._budget.written >= MAX_DATA_POINTS_PER_INVOCATION:
            raise PluginError.from_wire(
                "limit_exceeded",
                f"maxDataPointsPerInvocation: {MAX_DATA_POINTS_PER_INVOCATION} "
                "data points per invocation",
            )
        self._budget.written += 1
        self._buffer.append(wire)
        if not self._scheduled:
            self._scheduled = True
            sent = asyncio.ensure_future(self._flush())
            _PENDING_DATA_POINT_SENDS.add(sent)
            sent.add_done_callback(_PENDING_DATA_POINT_SENDS.discard)

    async def _flush(self) -> None:
        """Send the buffered points; a failure is reported, never raised."""
        self._scheduled = False
        points, self._buffer = self._buffer, []
        if not points:
            return
        try:
            await _settle(self._stub, "writeDataPoints", points)
        except Exception as err:  # noqa: BLE001 - a write never fails the handler
            print(f"metrics dataset write failed: {err}", file=sys.stderr)


async def _drain_data_point_sends() -> None:
    """Wait for every buffered data point write still on its way to the host."""
    while _PENDING_DATA_POINT_SENDS:
        await asyncio.gather(*list(_PENDING_DATA_POINT_SENDS), return_exceptions=True)


def transport_metrics_dataset(stub: Any, budget: _DataPointBudget | None = None) -> MetricsDataset:
    """Wrap the adapter's granted dataset stub as a :class:`MetricsDataset`.

    Args:
        stub: ``SettledTransport`` JS stub from the granted context.
        budget: The invocation's shared point count; a fresh one when omitted.

    Returns:
        The author-facing binding.
    """
    return MetricsDataset(stub, budget if budget is not None else _DataPointBudget())


# ---------------------------------------------------------------------------
# ``[sockets]``: host-brokered WebSockets shaped like hibernatable Workers sockets
# ---------------------------------------------------------------------------


def _b64(data: bytes) -> str:
    """Standard base64 text of ``data``."""
    return base64.b64encode(data).decode("ascii")


def _from_b64(text: Any) -> bytes:
    """Decode standard base64; anything that is not a non-empty string is empty."""
    if not isinstance(text, str) or not text:
        return b""
    return base64.b64decode(text)


def _route_frame(data: str | bytes | bytearray | memoryview) -> dict[str, str]:
    """Route JSON form of one socket message, checked against ``MAX_SOCKET_FRAME_BYTES``.

    Args:
        data: ``str`` for a text message, bytes-like for a binary one.

    Returns:
        ``{"text": ...}`` or ``{"binary": <base64>}``.

    Raises:
        PluginError: ``invalid_params`` for another type, ``payload_too_large``
            for a message over ``MAX_SOCKET_FRAME_BYTES`` bytes.
    """
    if isinstance(data, str):
        size = _utf8_len(data)
        raw: bytes | None = None
    elif isinstance(data, (bytes, bytearray, memoryview)):
        raw = bytes(data)
        size = len(raw)
    else:
        raise PluginError.from_wire("invalid_params", "a socket message must be str or bytes")
    if size > MAX_SOCKET_FRAME_BYTES:
        raise PluginError.from_wire(
            "payload_too_large",
            f"socket message of {size} bytes exceeds {MAX_SOCKET_FRAME_BYTES}",
        )
    return {"binary": _b64(raw)} if raw is not None else {"text": data}  # type: ignore[dict-item]


@dataclass(frozen=True)
class SocketHeartbeat:
    """A message the host sends on a timer while the guest sleeps.

    A matcher in ``acks`` or ``requests`` is one exact message (``str`` or
    bytes), or a ``dict``: it then matches a text message that is a JSON object
    with every one of these members, each equal, whatever other members it has.
    Only messages of at most 256 bytes are compared, and none of the matched
    ones wakes the guest.

    Attributes:
        message: What the host sends at each beat.
        interval_ms: Time between beats, ``MIN_SOCKET_HEARTBEAT_MS`` to
            ``MAX_SOCKET_HEARTBEAT_MS``. The first beat goes out at a random
            point of the first interval.
        acks: Messages that acknowledge a beat, at most
            ``MAX_SOCKET_HEARTBEAT_MATCHES``. When a beat is due and none
            arrived since the last one, the host drops the connection without
            a close message and ``web_socket_close`` gets code 1006. Empty
            expects no acknowledgement.
        requests: Messages by which the server asks for a beat at once, at
            most ``MAX_SOCKET_HEARTBEAT_MATCHES``.
    """

    message: str | bytes
    interval_ms: int
    acks: Sequence[str | bytes | dict[str, Any]] = ()
    requests: Sequence[str | bytes | dict[str, Any]] = ()


def _route_match(match: Any) -> dict[str, Any]:
    """Route JSON form of one heartbeat matcher.

    Args:
        match: Exact message, or a ``dict`` of JSON members to compare.

    Returns:
        ``{"exact": ...}`` or ``{"json": <text>}``.

    Raises:
        PluginError: ``invalid_params`` for another type or members JSON
            cannot encode.
    """
    if not isinstance(match, dict):
        return {"exact": _route_frame(match)}
    try:
        return {"json": json.dumps(match, separators=(",", ":"), allow_nan=False)}
    except (TypeError, ValueError) as err:
        raise PluginError.from_wire(
            "invalid_params", f"socket heartbeat matcher is not JSON: {err}"
        ) from err


def _heartbeat_body(heartbeat: SocketHeartbeat | None) -> dict[str, Any]:
    """Route JSON fields of one heartbeat; a zero interval stops it.

    Args:
        heartbeat: What to send and when, or ``None``.

    Returns:
        The ``heartbeat`` body without the socket id.

    Raises:
        PluginError: ``invalid_params`` for an interval that is not a positive
            whole number.
    """
    if heartbeat is None:
        return {"intervalMs": 0}
    interval = heartbeat.interval_ms
    if not isinstance(interval, int) or isinstance(interval, bool) or interval <= 0:
        raise PluginError.from_wire(
            "invalid_params", "a heartbeat interval is a whole number of milliseconds"
        )
    return {
        "intervalMs": interval,
        "frame": _route_frame(heartbeat.message),
        "acks": [_route_match(m) for m in heartbeat.acks],
        "requests": [_route_match(m) for m in heartbeat.requests],
    }


def encode_socket_attachment(value: Any) -> bytes:
    """Encode a socket attachment as the host stores it: UTF-8 JSON.

    Args:
        value: JSON-serializable value; ``None`` stores no bytes.

    Returns:
        At most ``MAX_SOCKET_ATTACHMENT_BYTES`` bytes.

    Raises:
        PluginError: ``invalid_params`` when JSON cannot encode the value,
            ``payload_too_large`` when it does not fit.
    """
    if value is None:
        return b""
    try:
        text = json.dumps(value, separators=(",", ":"))
    except (TypeError, ValueError) as err:
        raise PluginError.from_wire(
            "invalid_params", f"socket attachment is not JSON: {err}"
        ) from err
    data = text.encode("utf-8")
    if len(data) > MAX_SOCKET_ATTACHMENT_BYTES:
        raise PluginError.from_wire(
            "payload_too_large",
            f"socket attachment of {len(data)} bytes exceeds {MAX_SOCKET_ATTACHMENT_BYTES}",
        )
    return data


def decode_socket_attachment(data: bytes) -> Any:
    """Decode stored socket attachment bytes.

    Args:
        data: Bytes the host kept.

    Returns:
        The JSON value, ``None`` when empty, or the text itself when the bytes
        are not JSON (an attachment another SDK stored).
    """
    if not data:
        return None
    text = data.decode("utf-8", errors="replace")
    try:
        return json.loads(text)
    except ValueError:
        return text


def socket_message_asks_poll(returned: Any) -> bool:
    """Whether a ``web_socket_message`` return value asks the host to poll now.

    Args:
        returned: What the handler returned: ``None``, or a mapping with
            ``poll_events`` / ``pollEvents``.

    Returns:
        ``True`` only for an explicit ``True`` under either key.
    """
    if not isinstance(returned, dict):
        return False
    return returned.get("poll_events") is True or returned.get("pollEvents") is True


def socket_message_data(frame: Any) -> str | bytes:
    """The message a handler receives for one wire frame.

    Args:
        frame: Decoded wire ``SocketFrame`` (``{"kind", "value"}``).

    Returns:
        ``str`` for a text frame, ``bytes`` for a binary one.
    """
    frame = py(frame)
    if _get(frame, "kind") == "binary":
        return _bytes(_get(frame, "value"))
    value = _get(frame, "value")
    return value if isinstance(value, str) else ""


async def _socket_call(stub: Any, op: str, body: dict[str, Any]) -> dict[str, Any]:
    """Make one ``POST /sockets/<op>`` call through the adapter's grant.

    Args:
        stub: The adapter's ``SocketsTransport`` stub, or ``None`` when not granted.
        op: ``connect``, ``send``, ``close``, ``attachment``, ``list`` or ``heartbeat``.
        body: That operation's JSON fields (bytes already base64).

    Returns:
        The reply body.

    Raises:
        PluginError: ``unavailable`` without a grant, otherwise the host's code.
    """
    if stub is None:
        raise PluginError.from_wire("unavailable", "SOCKETS is not granted to this invocation")
    try:
        raw = await stub.call(op, js(body))
    except PluginError:
        raise
    except Exception as err:  # noqa: BLE001 - an RPC failure has no type of its own
        raise PluginError.from_wire("unavailable", f"sockets {op}: {err}") from err
    reply = py(raw) or {}
    err = _get(reply, "err")
    if err is not None:
        raise PluginError.from_wire(
            str(_get(err, "code", "") or "internal"), str(_get(err, "message", "") or "")
        )
    ok = _get(reply, "ok")
    return dict(ok) if isinstance(ok, dict) else {}


class HostWebSocket:
    """One host-held WebSocket, shaped like a hibernatable Workers ``WebSocket``.

    The broker owns the connection; this handle only names it, so it stays
    valid across invocations and the guest may sleep between messages.

    Attributes:
        id: Socket id the host assigned (``connect`` / ``get_web_sockets``).
        url: URL the socket dialed, without credentials.
        protocol: Subprotocol the server chose, or an empty string.
    """

    def __init__(self, stub: Any, fields: Any) -> None:
        fields = py(fields) or {}
        self.id = str(_get(fields, "socket", "") or "")
        url = _get(fields, "url", "")
        self.url = url if isinstance(url, str) else ""
        protocol = _get(fields, "protocol", "")
        self.protocol = protocol if isinstance(protocol, str) else ""
        self._stub = stub
        attachment = _get(fields, "attachment")
        self._attachment = (
            attachment
            if isinstance(attachment, bytes)
            else _from_b64(attachment)
            if isinstance(attachment, str)
            else _bytes(attachment)
        )

    async def send(self, message: str | bytes) -> None:
        """Send one message.

        Args:
            message: ``str`` (text frame) or bytes (binary frame), at most
                ``MAX_SOCKET_FRAME_BYTES`` bytes.
        """
        await _socket_call(self._stub, "send", {"socket": self.id, "frame": _route_frame(message)})

    async def close(self, code: int = 0, reason: str = "") -> None:
        """Close the socket.

        Args:
            code: Close code; ``0`` sends 1000.
            reason: Close reason, at most 123 UTF-8 bytes.
        """
        await _socket_call(
            self._stub,
            "close",
            {"socket": self.id, "code": max(0, int(code or 0)), "reason": str(reason or "")},
        )

    async def serialize_attachment(self, value: Any) -> None:
        """Store a JSON value with the socket, handed back with every message.

        Args:
            value: JSON-serializable value of at most
                ``MAX_SOCKET_ATTACHMENT_BYTES`` encoded bytes; ``None`` clears it.
        """
        data = encode_socket_attachment(value)
        await _socket_call(self._stub, "attachment", {"socket": self.id, "attachment": _b64(data)})
        self._attachment = data

    async def set_heartbeat(self, heartbeat: SocketHeartbeat | None) -> None:
        """Have the host send a message on a timer while the guest sleeps.

        For a server that expects heartbeats from its client. Calling it again
        replaces the message; a heartbeat whose interval stays the same keeps
        its timer, so a guest can update a sequence number in the message each
        time it handles one.

        Args:
            heartbeat: What to send and when, or ``None`` to stop.
        """
        await _socket_call(
            self._stub, "heartbeat", {"socket": self.id, **_heartbeat_body(heartbeat)}
        )

    def deserialize_attachment(self) -> Any:
        """The stored attachment value, or ``None`` when none is set."""
        return decode_socket_attachment(self._attachment)


class SocketsBinding:
    """``[sockets]`` binding (``env.SOCKETS``): dial host-held WebSockets.

    Every URL must pass the plugin's network grant. Messages arrive on the
    default entrypoint's ``web_socket_message(ws, message)``, closes on
    ``web_socket_close(ws, code, reason, was_clean)``.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def connect(
        self,
        url: str,
        *,
        protocols: list[str] | None = None,
        headers: dict[str, str] | list[tuple[str, str]] | None = None,
        auto_responses: list[tuple[str | bytes, str | bytes]] | None = None,
        attachment: Any = None,
    ) -> HostWebSocket:
        """Open one socket the host holds.

        Args:
            url: ``wss://`` or ``ws://`` URL on the network grant.
            protocols: Requested subprotocols.
            headers: Extra request headers (values may be credentials).
            auto_responses: ``(request, response)`` heartbeat pairs the host
                answers without waking the guest.
            attachment: Initial JSON attachment.

        Returns:
            The socket handle.
        """
        pairs = list(headers.items()) if isinstance(headers, dict) else list(headers or [])
        body = {
            "url": str(url or ""),
            "protocols": [str(p) for p in (protocols or [])],
            "headers": [{"name": str(n), "value": str(v)} for n, v in pairs],
            "autoResponses": [
                {"request": _route_frame(req), "response": _route_frame(resp)}
                for req, resp in (auto_responses or [])
            ],
            "attachment": _b64(encode_socket_attachment(attachment)),
        }
        return HostWebSocket(self._stub, await _socket_call(self._stub, "connect", body))

    async def get_web_sockets(self) -> list[HostWebSocket]:
        """The plugin's open sockets, oldest first."""
        reply = await _socket_call(self._stub, "list", {})
        sockets = reply.get("sockets")
        return (
            [HostWebSocket(self._stub, info) for info in (sockets or [])]
            if isinstance(sockets, list)
            else []
        )


def transport_sockets(stub: Any) -> SocketsBinding:
    """Wrap the adapter's granted sockets stub as a :class:`SocketsBinding`.

    Args:
        stub: ``SocketsTransport``-shaped JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return SocketsBinding(stub)


def _sockets_stub(context: Any) -> tuple[str, Any] | None:
    """The granted ``[sockets]`` entry of a context, as ``(name, stub)``."""
    for entry in _get(context, "sockets") or []:
        name = _get(entry, "name")
        stub = _get(entry, "sockets")
        if isinstance(name, str) and name and stub is not None:
            return name, stub
    return None


# ---------------------------------------------------------------------------
# ``[[webhooks]]``: inbound webhook requests, read like a pulled queue
# ---------------------------------------------------------------------------

#: Batch size a pull uses when the author passes none.
DEFAULT_WEBHOOK_PULL_BATCH = 10

_WEBHOOK_NAME = re.compile(r"^[a-z0-9][a-z0-9-]*$")
_WEBHOOK_LEASE = re.compile(r"^[A-Za-z0-9_-]+$")


def _check_webhook_name(name: Any) -> str:
    """Check a webhook name the way the host does.

    Args:
        name: Name the author passed.

    Returns:
        The name.

    Raises:
        PluginError: ``invalid_params`` for a malformed name.
    """
    text = str(name or "")
    if not text or len(text) > MAX_WEBHOOK_NAME_BYTES or not _WEBHOOK_NAME.match(text):
        raise PluginError.from_wire("invalid_params", "malformed webhook name")
    return text


def _check_webhook_leases(leases: Any) -> list[str]:
    """Check one list of lease ids.

    Args:
        leases: Ids the author passed.

    Returns:
        The ids as strings.

    Raises:
        PluginError: ``invalid_params`` for a malformed id or too many ids.
    """
    out = [str(lease) for lease in (leases or [])]
    if len(out) > MAX_WEBHOOK_PULL_BATCH:
        raise PluginError.from_wire(
            "invalid_params",
            f"a webhook ack names at most {MAX_WEBHOOK_PULL_BATCH} leases in each list",
        )
    for lease in out:
        if len(lease) > MAX_WEBHOOK_LEASE_ID_BYTES or not _WEBHOOK_LEASE.match(lease):
            raise PluginError.from_wire("invalid_params", "malformed webhook lease id")
    return out


@dataclass(frozen=True)
class WebhookMessage:
    """One stored webhook request, leased to this pull.

    Attributes:
        lease_id: Pass to :meth:`WebhooksBinding.ack` to finish or retry it.
        timestamp: When the host received it.
        attempts: How many pulls have leased it, this one included.
        headers: The kept headers, lowercase names.
        body: The request body as sent.
    """

    lease_id: str
    timestamp: datetime
    attempts: int
    headers: dict[str, str]
    body: bytes


@dataclass(frozen=True)
class WebhookPullResult:
    """One pull's leased requests.

    Attributes:
        messages: Leased requests, oldest first.
        missed: True when requests expired or were dropped since the last
            pull, so the plugin should resynchronize another way.
    """

    messages: list[WebhookMessage]
    missed: bool


@dataclass(frozen=True)
class IncomingWebhookRequest:
    """One verified request for a ``[[webhooks]]`` row with ``respond = true``.

    Attributes:
        name: The ``[[webhooks]]`` row.
        timestamp: When the host received the request.
        deadline: When the host stops waiting and answers the sender
            with 504. Work that takes longer belongs in a queue or a job.
        headers: Kept request headers, lowercase names: those the row lists,
            plus ``content-type``.
        body: Request body as received.
    """

    name: str
    timestamp: datetime
    deadline: datetime
    headers: dict[str, str]
    body: bytes


@dataclass(frozen=True)
class WebhookAnswer:
    """What ``webhook_request`` returns, sent back to the sender.

    Attributes:
        status: HTTP status, 200 to 299 or 400 to 599.
        body: ``bytes`` as they are, ``str`` as UTF-8 text, a ``dict`` or
            ``list`` as JSON, or ``None`` for none; at most
            ``MAX_WEBHOOK_RESPONSE_BYTES``.
        content_type: JSON, plain text or XML. Left out, it follows the
            body: ``application/json`` for JSON, ``text/plain`` for text.
            Bytes need one.
    """

    status: int = 200
    body: bytes | str | dict[str, Any] | list[Any] | None = None
    content_type: str | None = None


def _webhook_headers(wire: Any) -> dict[str, str]:
    """Kept headers of a wire request as a name-to-value ``dict``."""
    headers: dict[str, str] = {}
    for header in _get(wire, "headers") or []:
        name = _get(header, "name")
        if isinstance(name, str):
            headers[name] = str(_get(header, "value", "") or "")
    return headers


def _datetime_from_unix_ms(value: Any) -> datetime:
    """A wire Unix time in milliseconds as an aware ``datetime``."""
    return datetime.fromtimestamp(int(value or 0) / 1000, tz=UTC)


def _incoming_webhook_request(wire: Any) -> IncomingWebhookRequest:
    """The author view of a wire ``WebhookRequest``.

    Args:
        wire: The decoded request.

    Returns:
        The argument of ``webhook_request``.
    """
    return IncomingWebhookRequest(
        name=str(_get(wire, "name", "") or ""),
        timestamp=_datetime_from_unix_ms(_get(wire, "receivedAtUnixMs")),
        deadline=_datetime_from_unix_ms(_get(wire, "deadlineUnixMs")),
        headers=_webhook_headers(wire),
        body=_bytes(_get(wire, "body")),
    )


def _webhook_response(answer: Any) -> dict[str, Any]:
    """The wire ``WebhookResponse`` for what ``webhook_request`` returned.

    Args:
        answer: The author's :class:`WebhookAnswer`.

    Returns:
        ``status``, ``body`` and, when known, ``contentType``. The host checks
        the status and the type.

    Raises:
        PluginError: ``invalid_params`` for anything but a
            :class:`WebhookAnswer` with a sendable body, ``payload_too_large``
            for a body over ``MAX_WEBHOOK_RESPONSE_BYTES``.
    """
    if not isinstance(answer, WebhookAnswer):
        raise PluginError.from_wire("invalid_params", "webhook_request must return a WebhookAnswer")
    content_type = answer.content_type
    if answer.body is None:
        body = b""
    elif isinstance(answer.body, (bytes, bytearray, memoryview)):
        body = bytes(answer.body)
    elif isinstance(answer.body, str):
        body = answer.body.encode("utf-8")
        content_type = content_type or "text/plain; charset=utf-8"
    else:
        try:
            body = json.dumps(answer.body, separators=(",", ":"), allow_nan=False).encode("utf-8")
        except (TypeError, ValueError) as err:
            raise PluginError.from_wire(
                "invalid_params", f"webhook answer is not JSON: {err}"
            ) from err
        content_type = content_type or "application/json"
    if len(body) > MAX_WEBHOOK_RESPONSE_BYTES:
        raise PluginError.from_wire(
            "payload_too_large",
            f"webhook response of {len(body)} bytes exceeds {MAX_WEBHOOK_RESPONSE_BYTES}",
        )
    response: dict[str, Any] = {"status": int(answer.status), "body": body}
    if content_type:
        response["contentType"] = content_type
    return response


def _webhook_message(wire: Any) -> WebhookMessage:
    """The author view of one route ``deliveries`` entry."""
    return WebhookMessage(
        lease_id=str(_get(wire, "leaseId", "") or ""),
        timestamp=_datetime_from_unix_ms(_get(wire, "receivedAtUnixMs")),
        attempts=int(_get(wire, "attempt", 0) or 0),
        headers=_webhook_headers(wire),
        body=_from_b64(_get(wire, "body")),
    )


class WebhooksBinding:
    """``[[webhooks]]`` binding (``env.WEBHOOKS``).

    Requests outside services send to the webhook's URL wait in the library
    until the plugin pulls them; each pull leases a batch, and ``ack``
    finishes or retries each lease.
    """

    def __init__(self, stub: Any) -> None:
        self._stub = stub

    async def _call(self, op: str, body: dict[str, Any]) -> dict[str, Any]:
        """Make one ``POST /webhooks/<op>`` call through the adapter's grant.

        Raises:
            PluginError: ``unavailable`` on a transport failure, otherwise the
                host's code.
        """
        try:
            raw = await self._stub.call(op, js(body))
        except PluginError:
            raise
        except Exception as err:  # noqa: BLE001 - an RPC failure has no type of its own
            raise PluginError.from_wire("unavailable", f"webhooks {op}: {err}") from err
        reply = py(raw) or {}
        err = _get(reply, "err")
        if err is not None:
            raise PluginError.from_wire(
                str(_get(err, "code", "") or "internal"), str(_get(err, "message", "") or "")
            )
        ok = _get(reply, "ok")
        return ok if isinstance(ok, dict) else {}

    async def url(self, name: str) -> str | None:
        """The URL an outside service should call for webhook ``name``.

        Returns:
            The URL, or ``None`` when the library cannot be reached from the
            Internet or webhooks are turned off.
        """
        reply = await self._call("url", {"name": _check_webhook_name(name)})
        url = reply.get("url")
        return url if isinstance(url, str) and url else None

    async def pull(
        self,
        name: str,
        *,
        batch_size: int = DEFAULT_WEBHOOK_PULL_BATCH,
        visibility_timeout_ms: int = 0,
    ) -> WebhookPullResult:
        """Lease up to ``batch_size`` waiting requests, oldest first.

        Args:
            name: The ``[[webhooks]]`` row.
            batch_size: 1 to ``MAX_WEBHOOK_PULL_BATCH``.
            visibility_timeout_ms: How long leased requests stay hidden from
                the next pull; 0 means one minute.

        Returns:
            The leased requests and whether any were missed.

        Raises:
            PluginError: ``invalid_params`` for an out-of-range option.
        """
        if not 1 <= int(batch_size) <= MAX_WEBHOOK_PULL_BATCH:
            raise PluginError.from_wire(
                "invalid_params", f"webhook batch size must be 1..={MAX_WEBHOOK_PULL_BATCH}"
            )
        if not 0 <= int(visibility_timeout_ms) <= MAX_WEBHOOK_VISIBILITY_MS:
            raise PluginError.from_wire(
                "invalid_params",
                f"webhook visibility timeout must be at most {MAX_WEBHOOK_VISIBILITY_MS} ms",
            )
        reply = await self._call(
            "pull",
            {
                "name": _check_webhook_name(name),
                "batchSize": int(batch_size),
                "visibilityTimeoutMs": int(visibility_timeout_ms),
            },
        )
        deliveries = reply.get("deliveries")
        return WebhookPullResult(
            messages=[_webhook_message(d) for d in deliveries]
            if isinstance(deliveries, list)
            else [],
            missed=reply.get("missed") is True,
        )

    async def ack(
        self,
        name: str,
        *,
        acks: list[str] | None = None,
        retries: list[str] | None = None,
    ) -> None:
        """Finish or retry leased requests.

        Args:
            name: The ``[[webhooks]]`` row.
            acks: Leases whose requests are done and deleted.
            retries: Leases whose requests the next pull offers again.

        Raises:
            PluginError: ``invalid_params`` for a malformed lease, too many
                leases, or a lease in both lists.
        """
        done = _check_webhook_leases(acks)
        again = _check_webhook_leases(retries)
        if set(done) & set(again):
            raise PluginError.from_wire(
                "invalid_params", "a webhook lease is both acknowledged and retried"
            )
        await self._call("ack", {"name": _check_webhook_name(name), "acks": done, "retries": again})


def transport_webhooks(stub: Any) -> WebhooksBinding:
    """Wrap the adapter's granted webhooks stub as a :class:`WebhooksBinding`.

    Args:
        stub: ``WebhooksTransport``-shaped JS stub from the granted context.

    Returns:
        The author-facing binding.
    """
    return WebhooksBinding(stub)


# ---------------------------------------------------------------------------
# Job trigger: ``job(controller)`` shaped like Workers ``scheduled(controller)``
# ---------------------------------------------------------------------------


class JobController:
    """Everything one job invocation may touch.

    Carries the durable envelope, ``input`` / ``output`` streams, ``progress()``,
    ``cancelled``, and the terminal-outcome recorders ``suspend()`` /
    ``retry_later()``. Returning normally without a recorded outcome completes
    the job; raising rejects it (``unavailable`` / ``deadline_exceeded`` errors
    are retryable, ``cancelled`` is cancelled).
    """

    def __init__(self, invocation: Any, granted: Any = None) -> None:
        inv = py(invocation) or {}
        self.invocation: dict[str, Any] = dict(inv) if isinstance(inv, dict) else {}
        self.id: str = str(_get(inv, "invocationId", ""))
        self.type: str = str(_get(inv, "commandType", ""))
        self.payload_json: str = str(_get(inv, "payloadJson", ""))
        self.payload_schema_version: int = int(_get(inv, "payloadSchemaVersion", 0) or 0)
        self.idempotency_key: str = str(_get(inv, "idempotencyKey", ""))
        self.attempt: int = int(_get(inv, "attempt", 1) or 1)
        self.deadline_unix_ms: int = int(_get(inv, "deadlineUnixMs", 0) or 0)
        self.correlation_id: str = str(_get(inv, "correlationId", ""))
        self.causation_id: str = str(_get(inv, "causationId", ""))
        self.invocation_sequence: int = int(_get(inv, "invocationSequence", 0) or 0)
        self.step_id: str = str(_get(inv, "stepId", ""))
        checkpoint_json = str(_get(inv, "checkpointJson", ""))
        self.checkpoint: dict[str, Any] | None = (
            {
                "json": checkpoint_json,
                "schemaVersion": int(_get(inv, "checkpointSchemaVersion", 0) or 0),
            }
            if checkpoint_json
            else None
        )
        self.input: Any = _get(granted, "input")
        self.output: Any = _get(granted, "output")
        self._progress: Any = _get(granted, "progress")
        self.cancelled: bool = False
        self._result: dict[str, Any] | None = None

    def json(self) -> Any:
        """Decode ``payload_json`` (``{}`` when empty).

        Returns:
            The parsed job payload.
        """
        return json.loads(self.payload_json) if self.payload_json else {}

    async def progress(self, percent: float, message: str = "") -> None:
        """Report ``percent`` in ``0..=100`` with an operator-facing ``message``.

        Args:
            percent: Completion percentage.
            message: Operator-facing status text.
        """
        if self._progress is None:
            return
        await self._progress.report(float(percent or 0), str(message or ""))

    @property
    def result(self) -> dict[str, Any] | None:
        """Recorded terminal outcome (flat ``{"kind": ...}``), or ``None`` while running."""
        return self._result

    def _record(self, result: dict[str, Any]) -> None:
        if self._result is None:
            self._result = result

    def suspend(
        self,
        *,
        checkpoint: Any = None,
        checkpoint_schema_version: int = 1,
        wake_at: datetime | int | float | None = None,
    ) -> None:
        """Release with a bounded checkpoint; the host resumes at ``wake_at``.

        Args:
            checkpoint: JSON-serializable checkpoint (at most ``MAX_CHECKPOINT_BYTES``).
            checkpoint_schema_version: Schema version of ``checkpoint``.
            wake_at: Earliest resume instant (``datetime`` or Unix ms).

        Raises:
            PluginError: ``payload_too_large`` when the checkpoint exceeds the cap.
        """
        self._record(
            {
                "kind": "suspended",
                "checkpoint": {
                    "schemaVersion": int(checkpoint_schema_version or 1),
                    "json": _checkpoint_text(checkpoint),
                },
                "wakeAtUnixMs": _unix_ms(wake_at),
            }
        )

    def retry_later(
        self, *, retry_at: datetime | int | float | None = None, reason: str = ""
    ) -> None:
        """Give up this attempt and let the host retry at ``retry_at`` (or its default).

        Args:
            retry_at: Earliest retry instant (``datetime`` or Unix ms).
            reason: Short operator-facing reason.
        """
        self._record(
            {
                "kind": "retryable",
                "message": str(reason or ""),
                "retryAfterUnixMs": _unix_ms(retry_at),
            }
        )

    def cancel(self) -> None:
        """Host-side cancellation observed (adapter-internal)."""
        self.cancelled = True


STREAM_COPY_COMMAND = "stream_copy"
"""The job command type :func:`stream_copy` runs."""


def stream_copy_commit_token(idempotency_key: str, step_id: str, dest_key: str) -> str:
    """The retry-stable commit token for one stream-copy step.

    ``sc-`` and 32 hex digits of SHA-256 over the idempotency key, a zero
    byte, the step id (``stream_copy`` when empty), a zero byte and the
    destination key, as the Rust and TypeScript SDKs write it. It leaves out
    the invocation id and attempt: publishing is at-least-once, so a
    reclaimed attempt stages and commits the same token.

    Args:
        idempotency_key: The job's durable idempotency key.
        step_id: The step id; empty for a single-step job.
        dest_key: The destination object key.

    Returns:
        The token (letters, digits and ``-`` only).
    """
    digest = hashlib.sha256(
        idempotency_key.encode()
        + b"\0"
        + (step_id or STREAM_COPY_COMMAND).encode()
        + b"\0"
        + dest_key.encode()
    ).hexdigest()
    return f"sc-{digest[:32]}"


def _stream_copy_spec(payload_json: str) -> tuple[str, str]:
    """Read a ``stream_copy`` payload as its ``(from, to)`` keys.

    Args:
        payload_json: The job payload text.

    Returns:
        The source and destination keys.

    Raises:
        PluginError: ``invalid_params`` when it is not an object with string
            ``from`` and ``to``.
    """
    try:
        value = json.loads(payload_json)
    except ValueError as err:
        raise PluginError.from_wire("invalid_params", f"stream_copy spec: {err}") from err
    if not isinstance(value, dict):
        raise PluginError.from_wire("invalid_params", "stream_copy spec: expected an object")
    source, dest = value.get("from"), value.get("to")
    if not isinstance(source, str) or not isinstance(dest, str):
        raise PluginError.from_wire(
            "invalid_params", "stream_copy spec: `from` and `to` are strings"
        )
    return source, dest


async def stream_copy(job: JobController) -> dict[str, Any]:
    """Run one ``stream_copy`` job, as the Rust and TypeScript SDKs do.

    Opens ``from`` on the job's input, stages it on the output under
    :func:`stream_copy_commit_token`, checks for cancellation, then commits.
    Cancellation, or a failed put, progress report or commit, aborts the
    stage (best effort) before the error goes back. Call it from the default
    entrypoint's ``job``::

        async def job(self, job: JobController) -> dict:
            return await stream_copy(job)

    Args:
        job: The job invocation.

    Returns:
        The completion, carrying the bytes written.

    Raises:
        PluginError: ``unsupported`` for another command type,
            ``invalid_params`` for a bad payload, ``unavailable`` when the host
            granted no input or output, ``cancelled`` when the host cancelled
            the job, or the input's or output's own error.
    """
    if job.cancelled:
        raise PluginError.from_wire("cancelled", "cancelled before stream_copy")
    if job.type != STREAM_COPY_COMMAND:
        raise PluginError.from_wire("unsupported", f"unsupported job command `{job.type}`")
    source, dest = _stream_copy_spec(job.payload_json)
    if job.input is None or job.output is None:
        raise PluginError.from_wire("unavailable", "stream_copy needs the job's input and output")
    output = job.output
    token = stream_copy_commit_token(job.idempotency_key, job.step_id, dest)

    async def abort() -> None:
        try:
            await _await_maybe(output.abortStage(dest, token))
        except Exception:  # noqa: BLE001  (best effort: the caller sees the first error)
            pass

    await job.progress(0, "opening source")
    read = await _await_maybe(job.input.open(source))
    meta = py(_get(read, "meta")) or {}
    options: dict[str, Any] = {"commitToken": token, "stageOnly": True}
    if isinstance(meta, dict):
        if isinstance(meta.get("contentType"), str):
            options["contentType"] = meta["contentType"]
        size = meta.get("size")
        if isinstance(size, int) and size > 0:
            options["contentLength"] = size
        sha = meta.get("sha256")
        if isinstance(sha, bytes) and sha:
            options["sha256"] = sha
    await job.progress(10, "staging")
    try:
        put = await _await_maybe(output.put(dest, _get(read, "body"), js(options)))
    except BaseException:
        await abort()
        raise
    written = int(_get(py(put), "bytesWritten", 0) or 0)
    if job.cancelled:
        await abort()
        raise PluginError.from_wire("cancelled", "cancelled after stage")
    try:
        await job.progress(90, "committing")
        await _await_maybe(output.commit(dest, token))
    except BaseException:
        await abort()
        raise
    await job.progress(100, "done")
    return {"message": f"copied {source} -> {dest}", "bytesCopied": written}


def job_outcome_for(
    job: JobController, returned: Any, failed: BaseException | None
) -> dict[str, Any]:
    """Translate a ``job()`` return / raise into the wire ``JobOutcome``.

    Args:
        job: The controller handed to the author.
        returned: The author's return value (``{"message", "bytesCopied"}`` or ``None``).
        failed: Exception raised by the author, if any.

    Returns:
        A flat ``{"kind": ...}`` outcome record.
    """
    if job.result is not None:
        return job.result
    if failed is not None:
        code = getattr(failed, "wire_code", None) or getattr(failed, "code", None)
        if job.cancelled or code == "cancelled":
            return {"kind": "cancelled", "message": _error_message(failed)}
        if code in ("unavailable", "deadline_exceeded"):
            return {"kind": "retryable", "message": _error_message(failed), "retryAfterUnixMs": 0}
        return {"kind": "rejected", "message": _error_message(failed)}
    extra = py(returned) if returned is not None else {}
    if not isinstance(extra, dict):
        extra = {}
    return {
        "kind": "completed",
        "message": str(extra.get("message") or ""),
        "bytesCopied": int(extra.get("bytesCopied") or 0),
    }


@dataclass(frozen=True)
class ScheduledController:
    """One ``[triggers] crons`` fire, as ``scheduled(controller)`` receives it.

    Fires are delivered at least once; a fire that raises is retried with the
    same ``scheduled_time`` and ``fire_id``, so dedupe on ``fire_id``.

    Attributes:
        cron: The schedule that fired, normalized to single spaces.
        scheduled_time: Fire time in UTC Unix milliseconds (a whole minute).
        fire_id: Durable id of this fire, stable across retries.
        attempt: Failure attempt, starting at 1.
        deadline_unix_ms: Deadline hint in Unix milliseconds; the host fence
            is authoritative.

    Once the host stops awaiting the fire (fence loss or operator cancel),
    :attr:`cancelled` turns ``True`` and :meth:`wait_cancelled` returns; stop
    side effects then.
    """

    cron: str = ""
    scheduled_time: int = 0
    fire_id: str = ""
    attempt: int = 0
    deadline_unix_ms: int = 0
    _cancelled: asyncio.Event = field(
        default_factory=asyncio.Event, repr=False, compare=False, hash=False
    )

    @property
    def cancelled(self) -> bool:
        """Whether the host has cancelled this fire."""
        return self._cancelled.is_set()

    async def wait_cancelled(self) -> None:
        """Return once the host cancels this fire (never, when it sent no probe)."""
        await self._cancelled.wait()

    def _cancel(self) -> None:
        """Host-side cancellation observed (adapter-internal)."""
        self._cancelled.set()

    @classmethod
    def from_wire(cls, wire: Any) -> ScheduledController:
        """Builds the controller from a wire ``ScheduledController``.

        Args:
            wire: Decoded wire struct (a JS proxy or a dict); fields may be
                missing.

        Returns:
            The controller with every field present.
        """
        return cls(
            cron=str(_get(wire, "cron", "") or ""),
            scheduled_time=int(_get(wire, "scheduledTime", 0) or 0),
            fire_id=str(_get(wire, "fireId", "") or ""),
            attempt=int(_get(wire, "attempt", 0) or 0),
            deadline_unix_ms=int(_get(wire, "deadlineUnixMs", 0) or 0),
        )


async def _watch_cancel(cancel: Any, controller: ScheduledController) -> None:
    """Mark ``controller`` cancelled once the host's cancel watch resolves.

    Args:
        cancel: The adapter's cancel watch (``wait()`` resolves on cancel).
        controller: The fire to mark.
    """
    try:
        await _await_maybe(cancel.wait())
    except Exception:  # noqa: BLE001 - a failed watch never cancels the fire
        return
    controller._cancel()


# ---------------------------------------------------------------------------
# Author base classes
# ---------------------------------------------------------------------------


class BookclerkEntrypoint(WorkerEntrypoint):
    """Default-export base for ``api_version = 3`` Python Workers guests.

    Optional trigger methods: ``event(batch)`` (for ``[[events.consumers]]``),
    ``queue(batch)`` (for ``[[queues.consumers]]``), ``scheduled(controller)``
    (for ``[triggers] crons``) and ``job(job)`` (for ``[triggers] jobs``);
    optional ``describe()``
    (presentation fields beyond ``plugin.toml``), ``database_migrations(binding)``,
    and ``shutdown()``. Return plain Python values; the SDK converts them.

    The ``bookclerk*`` methods are the adapter-facing dispatch surface; authors
    neither call nor override them.
    """

    async def fetch(self, _request=None):
        """Reject HTTP fetch — workerd guests are Workers-RPC only.

        Args:
            _request: Incoming HTTP request (unused by the default stub).

        Returns:
            A 404 ``Response``.
        """
        return Response.new(None, {"status": 404})

    async def bookclerkSettle(self, method: Any = "", args: Any = None) -> Any:
        """Adapter entry for every dispatch method: run it and settle the outcome.

        Args:
            method: One of the ``bookclerk*`` dispatch methods below.
            args: That method's arguments, as one list.

        Returns:
            ``{"ok": value}`` or ``{"err": {"code", "message", "details"}}``.
        """
        return await _settle_author_call(self, _AUTHOR_DISPATCH_METHODS, method, args)

    async def bookclerkDescribe(self):
        """Adapter dispatch: the author's optional ``describe()`` (or ``None``)."""
        describe = getattr(self, "describe", None)
        if not callable(describe):
            return None
        return js(await _await_maybe(describe()))

    async def bookclerkEvent(self, context=None, wire_batch=None):
        """Adapter dispatch: deliver one ``EventBatch`` to ``event(batch)``.

        Raises:
            PluginError: ``unsupported`` when the author defines no ``event``.
        """
        handler = getattr(self, "event", None)
        if not callable(handler):
            raise _unsupported("event")
        _apply_invocation_env(self, context)
        batch = EventBatch(_get(wire_batch, "events", []) or [], _invocation_of(context))
        try:
            await _await_maybe(handler(batch))
        except Exception as err:  # noqa: BLE001 - every failure becomes a retry
            return js(event_batch_results(batch, err))
        return js(event_batch_results(batch, None))

    async def bookclerkQueue(self, context=None, wire_batch=None):
        """Adapter dispatch: deliver one ``QueueBatch`` to ``queue(batch)``.

        Raises:
            PluginError: ``unsupported`` when the author defines no ``queue``.
        """
        handler = getattr(self, "queue", None)
        if not callable(handler):
            raise _unsupported("queue")
        _apply_invocation_env(self, context)
        batch = QueueBatch(
            _get(wire_batch, "queue", ""),
            _get(wire_batch, "messages", []) or [],
            _invocation_of(context),
        )
        try:
            await _await_maybe(handler(batch))
        except Exception as err:  # noqa: BLE001 - every failure becomes a retry
            return js(queue_batch_results(batch, err))
        return js(queue_batch_results(batch, None))

    async def bookclerkScheduled(
        self, context: Any = None, wire_controller: Any = None, cancel: Any = None
    ) -> None:
        """Adapter dispatch: run one cron fire through ``scheduled(controller)``.

        The handler receives a :class:`ScheduledController`. Returning
        completes the fire; raising has the host retry the same fire.

        Args:
            context: Granted bindings for this invocation.
            wire_controller: Wire ``ScheduledController``.
            cancel: Host cancel watch for this fire, when the host sent one.

        Raises:
            PluginError: ``unsupported`` when the author defines no ``scheduled``.
        """
        handler = getattr(self, "scheduled", None)
        if not callable(handler):
            raise _unsupported("scheduled")
        _apply_invocation_env(self, context)
        controller = ScheduledController.from_wire(wire_controller)
        watch = (
            asyncio.ensure_future(_watch_cancel(cancel, controller))
            if cancel is not None and callable(getattr(cancel, "wait", None))
            else None
        )
        try:
            await _await_maybe(handler(controller))
        finally:
            if watch is not None:
                watch.cancel()

    def _socket_handle(self, context: Any, wire: Any) -> HostWebSocket:
        """The :class:`HostWebSocket` a socket event names."""
        entry = _sockets_stub(context)
        return HostWebSocket(
            entry[1] if entry else None,
            {"socket": _get(wire, "socket", ""), "attachment": _get(wire, "attachment")},
        )

    async def bookclerkSocketMessage(self, context: Any = None, wire: Any = None) -> Any:
        """Adapter dispatch: one host-held socket message to ``web_socket_message(ws, message)``.

        Text arrives as ``str``, binary as ``bytes``. The handler may return
        ``{"poll_events": True}`` (or ``pollEvents``) when the message announced
        something ``poll_events`` hands over, such as a new user; the host then
        polls now instead of at its next scheduled poll.

        Returns:
            The wire ``SocketMessageOk``: ``{"pollEvents": bool}``.

        Raises:
            PluginError: ``unsupported`` when the author defines no handler.
        """
        handler = getattr(self, "web_socket_message", None) or getattr(
            self, "webSocketMessage", None
        )
        if not callable(handler):
            raise _unsupported("webSocketMessage")
        _apply_invocation_env(self, context)
        wire = py(wire) or {}
        asked = py(
            await _await_maybe(
                handler(
                    self._socket_handle(context, wire), socket_message_data(_get(wire, "frame"))
                )
            )
        )
        return js({"pollEvents": socket_message_asks_poll(asked)})

    async def bookclerkSocketClosed(self, context: Any = None, wire: Any = None) -> None:
        """Adapter dispatch: a host-held socket closed, to ``web_socket_close(ws, code, reason, was_clean)``.

        Without a handler the close is acknowledged and ignored.
        """
        handler = getattr(self, "web_socket_close", None) or getattr(self, "webSocketClose", None)
        if not callable(handler):
            return
        _apply_invocation_env(self, context)
        wire = py(wire) or {}
        await _await_maybe(
            handler(
                self._socket_handle(context, wire),
                int(_get(wire, "code", 0) or 0),
                str(_get(wire, "reason", "") or ""),
                _get(wire, "clean") is True,
            )
        )

    async def bookclerkWebhookDelivered(self, context: Any = None, wire: Any = None) -> None:
        """Adapter dispatch: the host stored requests, to ``webhook_delivered(name, waiting)``.

        Without a handler the call is acknowledged and ignored; the plugin
        pulls on its own schedule.
        """
        handler = getattr(self, "webhook_delivered", None) or getattr(
            self, "webhookDelivered", None
        )
        if not callable(handler):
            return
        _apply_invocation_env(self, context)
        wire = py(wire) or {}
        await _await_maybe(
            handler(str(_get(wire, "name", "") or ""), int(_get(wire, "waiting", 0) or 0))
        )

    async def bookclerkWebhookRequest(self, context: Any = None, wire: Any = None) -> Any:
        """Adapter dispatch: answer one verified request, to ``webhook_request(request)``.

        Serves ``[[webhooks]]`` rows with ``respond = true``. The handler gets an
        :class:`IncomingWebhookRequest` and returns a :class:`WebhookAnswer`.
        Raising, or defining no handler, answers the sender with 503.

        Returns:
            The wire ``WebhookResponse``.

        Raises:
            PluginError: ``unsupported`` when the author defines no handler.
        """
        handler = getattr(self, "webhook_request", None) or getattr(self, "webhookRequest", None)
        if not callable(handler):
            raise _unsupported("webhookRequest")
        _apply_invocation_env(self, context)
        answer = await _await_maybe(handler(_incoming_webhook_request(py(wire) or {})))
        return js(_webhook_response(answer))

    async def bookclerkJob(self, context=None, invocation=None, granted=None):
        """Adapter dispatch: run one durable job through ``job(controller)``.

        Raises:
            PluginError: ``unsupported`` when the author defines no ``job``.
        """
        handler = getattr(self, "job", None)
        if not callable(handler):
            raise _unsupported("job")
        _apply_invocation_env(self, context)
        job = JobController(invocation, granted)
        try:
            returned = await _await_maybe(handler(job))
        except Exception as err:  # noqa: BLE001 - every failure becomes an outcome
            return js(job_outcome_for(job, None, err))
        return js(job_outcome_for(job, returned, None))

    async def bookclerkDatabaseMigrations(self, binding=""):
        """Adapter dispatch: the author's ``database_migrations(binding)`` (or ``[]``)."""
        from .plugin_migration import require_plugin_migration_registration

        handler = getattr(self, "database_migrations", None) or getattr(
            self, "databaseMigrations", None
        )
        if not callable(handler):
            return js([])
        migrations = py(await _await_maybe(handler(str(binding or ""))))
        return js(require_plugin_migration_registration(migrations or []))

    async def bookclerkShutdown(self):
        """Adapter dispatch: the author's optional ``shutdown()``."""
        handler = getattr(self, "shutdown", None)
        if callable(handler):
            await _await_maybe(handler())
        return None


class NamedEntrypoint(WorkerEntrypoint):
    """Base for named entrypoints.

    Subclasses list their RPC surface on ``bookclerk_methods``; the adapter
    reaches them only through :meth:`bookclerkInvoke`, which installs the
    granted bindings on ``env`` before dispatching. Method arguments arrive as
    plain Python values (``py``) and return values are converted with ``js``.
    """

    bookclerk_methods: tuple[str, ...] = ()

    async def fetch(self, _request=None):
        """Reject HTTP fetch — workerd guests are Workers-RPC only.

        Args:
            _request: Incoming HTTP request (unused by the default stub).

        Returns:
            A 404 ``Response``.
        """
        return Response.new(None, {"status": 404})

    async def bookclerkSettle(self, method: Any = "", args: Any = None) -> Any:
        """Adapter entry for :meth:`bookclerkInvoke`: run it and settle the outcome.

        Args:
            method: ``bookclerkInvoke``.
            args: Its arguments (granted context, method name, arguments).

        Returns:
            ``{"ok": value}`` or ``{"err": {"code", "message", "details"}}``.
        """
        return await _settle_author_call(self, _NAMED_DISPATCH_METHODS, method, args)

    async def bookclerkInvoke(self, context=None, method="", *args):
        """Adapter dispatch: call ``method`` with the granted bindings installed.

        Raises:
            PluginError: ``unsupported`` for methods outside ``bookclerk_methods``.
        """
        method = str(method)
        target = getattr(self, method, None)
        if method not in type(self).bookclerk_methods or not callable(target):
            raise _unsupported(method)
        _apply_invocation_env(self, context)
        self.invocation = _invocation_of(context)
        result = await _await_maybe(target(*(py(a) for a in args)))
        return js(result)


PURCHASE_HINTS_BUDGET_SECONDS = 4.0
"""How long the default ``purchaseHints`` keeps starting one-title lookups
before answering with what it has. Well under the host's 10 s batch
deadline, so even a slow last lookup lands before it and a store without a
bulk endpoint still returns the titles it priced. The titles it did not reach
are answered as ``incomplete``, so the host asks for them again."""

PURCHASE_HINTS_CONCURRENCY = 4
"""How many one-title lookups the default ``purchaseHints`` keeps in flight
at once. A store without a bulk endpoint answers a page of cards in about a
quarter of the time one lookup after another takes, while staying a polite
handful of requests rather than a burst."""

STOREFRONT_METHODS: tuple[str, ...] = (
    "login",
    "scan",
    "fetchTitle",
    "listAccounts",
    "loginStart",
    "loginComplete",
    "loginRequest",
    "searchCatalog",
    "expandCandidates",
    "purchaseHint",
    "purchaseHints",
    "listDeals",
    "catalogDetail",
    "revokeAccount",
    "qualityOffers",
    "refreshCredentials",
    "listSeries",
    "listContributor",
    "listFeeds",
    "readFeed",
    "readPersonalState",
    "writePersonalState",
    "listWantedTitles",
    "diagnose",
    "health",
)
"""RPC surface of the ``storefront`` entrypoint."""


class StorefrontEntrypoint(NamedEntrypoint):
    """``storefront`` entrypoint (``ContentSource`` interface).

    Every method takes and returns the generated :mod:`bookclerk_plugin_sdk.abi`
    TypedDict shapes as plain dicts (``LoginParams`` → ``LoginResult``, …).
    Override only the operations the storefront supports; the rest raise
    ``unsupported``.
    """

    bookclerk_methods = STOREFRONT_METHODS

    async def bookclerkInvoke(self, context=None, method="", *args):
        """Adapter dispatch with the streamed fetch hand-off.

        A ``fetchTitle`` reply's bodies stay in this isolate behind markers
        (see :mod:`bookclerk_plugin_sdk.fetch_stream`), and
        ``openFetchStream`` opens one when the host reads that file, answering
        ``{"ok": body}`` or ``{"err": {"code", "message", "details"}}``;
        ``releaseFetchStreams`` drops the ones the host let go of unopened;
        ``fetchStreamFailure`` answers ``None``, since no Python body records
        a typed error after sending bytes.

        Raises:
            PluginError: ``unsupported`` for methods outside ``bookclerk_methods``.
        """
        from .fetch_stream import prepare_fetch_reply

        method = str(method)
        if method in _STREAM_BODY_VERBS:
            return await _stream_body_verb(method, args)
        if method == "fetchTitle":
            target = getattr(self, method, None)
            if method not in type(self).bookclerk_methods or not callable(target):
                raise _unsupported(method)
            _apply_invocation_env(self, context)
            self.invocation = _invocation_of(context)
            result = await _await_maybe(target(*(py(a) for a in args)))
            return js(prepare_fetch_reply(result))
        return await super().bookclerkInvoke(context, method, *args)

    async def login(self, _params: abi.LoginParams):
        """Password or one-shot OAuth login (``LoginParams`` → ``LoginResult``)."""
        raise _unsupported("login")

    async def scan(self, _params: abi.ScanParams):
        """Return one page of one account's library (``ScanParams`` → ``ScanPage``)."""
        raise _unsupported("scan")

    async def fetchTitle(self, _params: abi.FetchTitleParams):
        """Fetch one title's files as streamed bodies (see :mod:`bookclerk_plugin_sdk.fetch_stream`).

        Returns a ``PlainFetch``-shaped dict whose files carry a ``body``
        instead of a path: ``bytes``, or a function (sync or async) called
        when the host reads that file, which returns ``bytes`` or makes the
        JS ``Response`` or ``ReadableStream`` there (one made earlier is
        refused: workerd does not let a later request read it).
        ``params["resume"]`` says how much of each file the host holds.
        """
        raise _unsupported("fetchTitle")

    async def listAccounts(self):
        """List accounts known to this storefront (list of ``SourceAccount``)."""
        raise _unsupported("listAccounts")

    async def loginStart(self, _params: abi.LoginParams):
        """Begin an interactive OAuth login (``LoginParams`` → ``LoginStartResult``)."""
        raise _unsupported("loginStart")

    async def loginComplete(self, _params: abi.LoginCompleteParams):
        """Finish an interactive OAuth login (``LoginCompleteParams`` → ``LoginResult``)."""
        raise _unsupported("loginComplete")

    async def loginRequest(self, _params: abi.SignInRequest):
        """Answer one browser request of a sign-in (``SignInRequest`` → ``SignInResponse``).

        Like a Workers ``fetch`` handler: the host serves ``signIn.path`` from
        ``loginStart``'s ``LoginParams`` on the library's own origin and hands
        every request under it here. Answer with the page, a redirect under
        that path or to the provider's ``https://`` page, or the "you can
        close this tab" page with ``finished`` set, which the host replaces
        with its own; the host keeps only ``content-type`` and ``location``
        and adds its own sandbox headers.
        """
        raise _unsupported("loginRequest")

    async def searchCatalog(self, _params: abi.SearchCatalogParams):
        """Free-text catalog search (``SearchCatalogParams`` → list of ``CatalogHit``)."""
        raise _unsupported("searchCatalog")

    async def expandCandidates(self, _params: abi.ExpandCandidatesParams):
        """Related-title expansion (``ExpandCandidatesParams`` → list of ``CatalogHit``).

        A store that declares ``catalog.relatedListing`` answers a seed naming
        only one of its own product ids (no title, people or series) with that
        product's related list and nothing else; the host's catalog fill sends
        such seeds for the books the library holds or wishes for.
        """
        raise _unsupported("expandCandidates")

    async def purchaseHint(self, _params: abi.PurchaseHintParams):
        """Purchase link / price hint (``PurchaseHintParams`` → ``PurchaseHint``).

        ``params["lookup"]`` says how the host names the title (``"product"``,
        ``"isbn"``, ``"asin"``, ``"title"`` or ``"unspecified"``). For a
        ``"title"`` lookup, return ``{"hint": ..., "records": [...]}`` with
        every priced listing the search matched (each ``{"record":
        CatalogHit, "hint": PurchaseHint}``) so the host can keep the
        recording it asked for; a bare ``PurchaseHint`` or ``None`` also works.

        ``None`` says the store does not sell the title. When the store's site
        did not answer, return ``{"hint": None, "records": [], "incomplete":
        True}`` instead (with whatever was found), so the host asks again.
        """
        raise _unsupported("purchaseHint")

    async def purchaseHints(self, params: abi.PurchaseHintsParams):
        """Purchase links / price hints for several titles at once.

        Asks :meth:`purchaseHint` for each query,
        :data:`PURCHASE_HINTS_CONCURRENCY` at a time, those that already name
        a product id first (one lookup each) and title searches after, and
        starts nothing once :data:`PURCHASE_HINTS_BUDGET_SECONDS` has passed,
        answering the rest as ``incomplete``, so the host's batch gets what
        the store managed and asks for the others again. A store whose catalog
        prices many products per request overrides this to make one request,
        and marks what it did not finish the same way. Raise a ``rate_limited``
        :class:`PluginError` (with ``details.retryAfterMs``) when the store
        asks to slow down.

        Args:
            params: The titles to price, in order.

        Returns:
            One ``PurchaseHint``, answer with records, or ``None`` per query.
        """
        started = time.monotonic()
        queries = params["queries"]
        # Every title starts as not looked up yet; an answer replaces it.
        out: list[Any] = [{"hint": None, "records": [], "incomplete": True} for _ in queries]
        order = sorted(
            range(len(queries)),
            key=lambda i: not (queries[i].get("productId") or "").strip(),
        )
        pending = iter(order)

        async def lane() -> None:
            # Each lane takes the next query in order until the budget runs out.
            for i in pending:
                if time.monotonic() - started >= PURCHASE_HINTS_BUDGET_SECONDS:
                    return
                out[i] = await self.purchaseHint(queries[i])

        lanes = [
            asyncio.ensure_future(lane())
            for _ in range(min(PURCHASE_HINTS_CONCURRENCY, len(order)))
        ]
        try:
            # The first failure (a rate limit included) fails the batch.
            await asyncio.gather(*lanes)
        finally:
            for task in lanes:
                task.cancel()
        return out

    async def listDeals(self, _params: abi.ListDealsParams):
        """Current storefront deals (``ListDealsParams`` → list of ``CatalogHit``)."""
        raise _unsupported("listDeals")

    async def catalogDetail(self, _params: abi.CatalogDetailParams):
        """Full catalog record (``CatalogDetailParams`` → ``CatalogHit``)."""
        raise _unsupported("catalogDetail")

    async def revokeAccount(self, _params: abi.RevokeAccountParams) -> None:
        """Sign the account out at the store before the host deletes its credentials.

        Best effort: the host revokes the account whatever this returns. The
        default does nothing (``RevokeAccountParams`` → ``None``).
        """
        return None

    async def qualityOffers(self, _params: abi.QualityOffersParams) -> abi.QualityOffersResult:
        """Audio quality one account would download for each title.

        One answer per title id in order (``found`` false when the store
        cannot say); it must not license or download anything. The host asks
        only a store that declares ``catalog.qualityOffers``; the default
        raises unsupported (``QualityOffersParams`` → ``QualityOffersResult``).
        """
        raise _unsupported("qualityOffers")

    async def listSeries(self, _params: abi.ListSeriesParams) -> abi.EntityListing:
        """One page of the books of a series, by the store's own series id.

        The id is the ``storeSeriesId`` the store's series entries carry; the
        answer carries the series' profile and the next page. The host asks
        only a store that declares ``catalog.seriesListing``; the default
        raises unsupported (``ListSeriesParams`` → ``EntityListing``).
        """
        raise _unsupported("listSeries")

    async def listContributor(self, _params: abi.ListContributorParams) -> abi.EntityListing:
        """One page of the books of a contributor, by the store's own id for them.

        The id is the ``storeContributorId`` the store's credits carry; the
        answer carries the person's biography and photo. The host asks only
        a store that declares ``catalog.contributorListing``; the default
        raises unsupported (``ListContributorParams`` → ``EntityListing``).
        """
        raise _unsupported("listContributor")

    async def listFeeds(self) -> abi.FeedList:
        """The feeds this install offers, given its settings.

        Each feed is a ranked list of books (bestsellers, deals, editors'
        picks) the host shows as a Discover shelf. The host asks only a store
        that declares ``catalog.feeds``; the default raises unsupported
        (→ ``FeedList``).
        """
        raise _unsupported("listFeeds")

    async def readFeed(self, _params: abi.ReadFeedParams) -> abi.FeedPage:
        """One page of one feed ``listFeeds`` named, in list order.

        The host resolves an audio entry by its identifiers first and, when
        none matches, by a unique title and credited-author match; a print
        or ebook entry would be matched to other formats by identifiers only
        (not done yet, so such entries make no shelf today). The host asks
        only a store that declares ``catalog.feeds``; the default raises
        unsupported
        (``ReadFeedParams`` → ``FeedPage``).
        """
        raise _unsupported("readFeed")

    async def readPersonalState(
        self, _params: abi.ReadPersonalStateParams
    ) -> abi.ReadPersonalStateResult:
        """The account holder's own state on the store for the asked titles.

        For each title: listening position with the runtime it applies to,
        finished flag, ratings on the store's ``catalog.ratingScale`` (the
        three whole-star ratings, or ``ratingSteps``; 0 unrated), review,
        reading status and start and finish days, each with the time it
        last changed. Answer only the fields in ``fields`` that
        ``describe()`` declares in ``catalog.personalReads``, and only the
        asked product ids (every title changed since ``syncToken`` when none
        are asked). A store whose ``catalog.personalMatch`` is
        ``"identifiers"`` finds each of ``titles`` by its identifiers or
        ``storeRef`` and answers with the title's ``productId`` and its own
        ``storeRef``. An entry without a position says the store has none and
        may get Bookclerk's, so leave a title that could not be looked up
        out. The host merges the answer with Bookclerk's state; the
        default raises unsupported (``ReadPersonalStateParams`` →
        ``ReadPersonalStateResult``).
        """
        raise _unsupported("readPersonalState")

    async def writePersonalState(
        self, _params: abi.WritePersonalStateParams
    ) -> abi.WritePersonalStateResult:
        """Saves the account holder's own state on the store.

        For each change, write only the fields its ``fields`` names (a
        subset of ``catalog.personalWrites``), and answer one outcome per
        product id: ``applied``, ``refused`` (the store does not allow it,
        such as clearing a rating; the host keeps the patron's value and
        does not send it again until it changes) or ``failed`` (retried
        later). When the store asks to slow down or refuses the sign-in
        part-way, answer the outcomes so far with ``stopCode``
        (``rate_limited`` or ``unauthorized``) and the store's wait in
        ``stopRetryAfterMs``: the host waits and sends the rest again.
        With no outcome yet, raise that error instead. The host posts a
        review only when the patron asked for it. The default raises
        unsupported
        (``WritePersonalStateParams`` → ``WritePersonalStateResult``).
        """
        raise _unsupported("writePersonalState")

    async def listWantedTitles(self, _params: abi.ListWantedTitlesParams) -> abi.WantedTitles:
        """One page of the titles the account holder wants to read.

        For a store whose ``describe()`` declares ``catalog.wantedTitles``.
        The host keeps the list and that patron's wishlist the same. All
        pages together are the whole list: a title missing
        from every page reads as no longer wanted, so raise rather than
        leave out titles that could not be read. The default raises
        unsupported (``ListWantedTitlesParams`` → ``WantedTitles``).
        """
        raise _unsupported("listWantedTitles")

    async def refreshCredentials(
        self, _params: abi.RefreshCredentialsParams
    ) -> abi.RefreshCredentialsResult:
        """Refresh one account's sign-in ahead of expiry and say until when it holds.

        Refresh when the access token expires within ``refreshWithinMs``. The
        install that keeps a single-keeper account calls this so the libraries
        sharing the account get the new sign-in before the old one lapses; it
        must not license or download anything. The default raises unsupported
        (``RefreshCredentialsParams`` → ``RefreshCredentialsResult``).
        """
        raise _unsupported("refreshCredentials")

    async def health(self):
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def diagnose(self):
        """Operator-facing diagnostic lines (list of strings)."""
        return []


STORAGE_METHODS: tuple[str, ...] = (
    "head",
    "list",
    "get",
    "put",
    "copy",
    "delete",
    "commit",
    "abortStage",
    "move",
    "moveMany",
    "deleteIfMatch",
    "deleteMany",
    "headMany",
    "changes",
    "translateKeys",
)
"""RPC surface of the ``storage`` entrypoint."""


class StorageEntrypoint(NamedEntrypoint):
    """``storage`` entrypoint (``Destination`` interface): an object store the host writes to."""

    bookclerk_methods = STORAGE_METHODS

    async def head(self, _key: str):
        """Object metadata or ``None``."""
        raise _unsupported("head")

    async def list(self, _options: Any):
        """One page of objects under a prefix."""
        raise _unsupported("list")

    async def get(self, _key: str, _options: Any = None):
        """Read an object (optionally a byte range)."""
        raise _unsupported("get")

    async def put(self, _key: str, _body: Any, _options: Any = None):
        """Write an object from a byte stream."""
        raise _unsupported("put")

    async def copy(self, _from_key: str, _to_key: str):
        """Server-side copy."""
        raise _unsupported("copy")

    async def delete(self, _key: str):
        """Delete an object."""
        raise _unsupported("delete")

    async def commit(self, _key: str, _commit_token: str):
        """Publish a staged object."""
        raise _unsupported("commit")

    async def abortStage(self, _key: str, _commit_token: str):
        """Discard a staged object."""
        raise _unsupported("abortStage")

    async def move(self, _from_key: str, _to_key: str, _options: Any = None):
        """Move one object (declare ``storage.move``).

        ``options`` may carry ``noOverwrite`` and ``ifSourceMatch``. Returns
        ``{"atomic": bool, "alreadyMoved": bool}``; ``alreadyMoved`` reports a
        retried move whose source is gone and whose target exists.
        """
        raise _unsupported("move")

    async def moveMany(self, _request: Any):
        """Move explicit pairs or one page of a prefix (declare ``storage.moveMany``).

        ``request["target"]`` is ``{"kind": "pairs", "value": [...]}`` (at
        most ``MAX_BATCH_KEYS``) or ``{"kind": "prefix", "value": {...}}``,
        paged through ``cursor``. Returns ``{"results", "nextCursor",
        "atomic", "objectsMoved"}``, one result per pair in order.
        """
        raise _unsupported("moveMany")

    async def deleteIfMatch(self, _key: str, _etag: str) -> None:
        """Delete the exact listed identity using a provider-enforced condition."""
        raise _unsupported("deleteIfMatch")

    async def deleteMany(self, _keys: list[str]):
        """Delete up to ``MAX_BATCH_KEYS`` objects (declare ``storage.deleteMany``).

        Returns one ``{"key", "error"?}`` outcome per key, in order; a
        missing object counts as deleted.
        """
        raise _unsupported("deleteMany")

    async def headMany(self, _keys: list[str]):
        """Metadata for up to ``MAX_BATCH_KEYS`` objects (declare ``storage.headMany``).

        Returns one entry per key, in order: object metadata or ``None``.
        """
        raise _unsupported("headMany")

    async def changes(self, _request: Any):
        """One page of the change feed after a cursor (declare ``storage.changes``).

        Returns ``{"changes", "cursor", "more", "complete"}``; ``complete``
        is false when changes may have been missed and the host must relist.
        """
        raise _unsupported("changes")

    async def translateKeys(self, _keys: list[str]):
        """Translate up to ``MAX_BATCH_KEYS`` host keys (declare ``storage.translateKeys``).

        A host key is ``/``-joined segments, none empty, ``.``, ``..`` or
        holding a backslash or a control character. Returns one relative key
        per host key, in order: the key this destination stores it under.
        The same host key must always translate to the same key; without the
        feature the host stores each host key as written.
        """
        raise _unsupported("translateKeys")


REMOTE_LIBRARY_METHODS: tuple[str, ...] = (
    "health",
    "diagnose",
    "start",
    "stop",
    "scanLibrary",
    "syncListening",
    "pollEvents",
    "ackEvents",
    "listeningSessions",
)
"""RPC surface of the ``remoteLibrary`` entrypoint."""


class RemoteLibraryEntrypoint(NamedEntrypoint):
    """``remoteLibrary`` entrypoint: lifecycle, rescan, listening sync, user polling."""

    bookclerk_methods = REMOTE_LIBRARY_METHODS

    async def health(self):
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def diagnose(self):
        """Operator-facing diagnostic lines (list of strings)."""
        return []

    async def start(self):
        """Start background work after the host has granted bindings."""
        return None

    async def stop(self):
        """Stop background work."""
        return None

    async def scanLibrary(self, _params: abi.ScanLibraryParams):
        """Re-sync the remote library."""
        raise _unsupported("scanLibrary")

    async def syncListening(self):
        """Push / pull listening progress (list of ``ListeningProgress``)."""
        raise _unsupported("syncListening")

    async def pollEvents(self, _params: abi.EventPollParams | None = None):
        """``ExternalUser`` records observed since the last poll.

        Args:
            _params: ``{"ackFollows": True}`` when the host calls
                :meth:`ackEvents` with every user it passes on, so a user
                should be returned again until it is acknowledged. ``None``
                or ``False`` from hosts that predate ``ackEvents``.
        """
        raise _unsupported("pollEvents")

    async def ackEvents(self, _params: abi.EventAckParams) -> None:
        """The host passed these users on; stop returning them.

        Args:
            _params: ``{"externalUserIds": [...]}``, the
                ``externalUserId`` of each user the host received.
        """
        return None

    async def listeningSessions(
        self, _params: abi.ListeningSessionsParams
    ) -> abi.ListeningSessionsResult:
        """One page of the listening sessions the remote library recorded.

        Leave this out when the remote library keeps no sessions. A session
        sent again under its id replaces the stored one.

        Args:
            _params: ``{"cursor": ...}``, the cursor of the last page the
                host stored; empty to begin.

        Returns:
            ``{"items": [...], "cursor": ..., "more": ...}``: what is new or
            changed since the cursor, the cursor after it, and whether the
            host should ask again now.
        """
        raise _unsupported("listeningSessions")

    async def bookclerkInvoke(self, context=None, method="", *args):
        """Dispatch as the base adapter does, keeping old ``pollEvents`` overrides working.

        A ``pollEvents`` written before it took params (``async def
        pollEvents(self)``) is called without them, as it was before.

        Args:
            context: The invocation context.
            method: The method name.
            *args: The method's wire arguments.

        Returns:
            The method's wire result.
        """
        if str(method) == "pollEvents" and args and not _takes_positional(self.pollEvents):
            args = ()
        return await super().bookclerkInvoke(context, method, *args)


def _takes_positional(fn: Any) -> bool:
    """Whether ``fn`` (a bound method) accepts at least one positional argument.

    Args:
        fn: The callable.

    Returns:
        ``True`` when one positional argument can be passed.
    """
    try:
        params = inspect.signature(fn).parameters.values()
    except (TypeError, ValueError):
        return True
    return any(
        p.kind in (p.POSITIONAL_ONLY, p.POSITIONAL_OR_KEYWORD, p.VAR_POSITIONAL) for p in params
    )


_ADAPTER_SESSIONS: dict[str, Any] = {}
"""Open adapter sessions by id.

Workers RPC stubs cannot be retained across bridge requests, so the session
object stays in the author isolate and the launcher names it through
``X-Bookclerk-Target``.
"""

_ADAPTER_SESSION_METHODS: frozenset[str] = frozenset(
    {
        "capabilities",
        "execute",
        "close",
        "bootstrap",
        "exportIdentity",
        "importIdentity",
        "listUserRelations",
        "prepareUnitRestore",
        "dropUserRelations",
        "assertRestoreConstraints",
        "executeStreamed",
        "openReadView",
        "openStagedUnit",
        "executeOnHandle",
        "exportHandleIdentity",
        "importHandleIdentity",
        "assertHandleConstraints",
        "commitStagedUnit",
        "closeHandle",
        "subscribe",
        "awaitNotifications",
        "unsubscribe",
        "openSnapshot",
        "beginTransaction",
        "commitTransaction",
        "rollbackTransaction",
    }
)


def _untyped_commit_failure(err: Exception) -> Exception:
    """Map a commit failure without an ABI error code to ``outcome_unknown``.

    An untyped error would settle as ``internal``, which the host takes for
    a confirmed rollback. A driver's own failure (a reset connection, a
    SQLSTATE) can come from a commit that reached the engine, so only a
    ``PluginError`` with an ABI code is an answer; anything else leaves the
    outcome to the host's receipt.

    Args:
        err: What the adapter session's ``commitTransaction`` raised.

    Returns:
        ``err`` when it is a ``PluginError`` with an ABI code, else an
        ``outcome_unknown`` ``PluginError``.
    """
    if isinstance(err, PluginError) and err.code in PLUGIN_ERROR_CODES:
        return err
    return PluginError.from_wire(
        "outcome_unknown",
        f"commit failed without a typed answer ({err}); "
        "the transaction may or may not have committed",
    )


def _fresh_session_id() -> str:
    import secrets

    return secrets.token_hex(16)


_STREAM_BODY_VERBS: frozenset[str] = frozenset(
    {"openFetchStream", "releaseFetchStreams", "fetchStreamFailure"}
)
"""Verbs the bridge uses on a body this isolate registered (a storefront's
fetched file, an adapter's streamed frames)."""


async def _stream_body_verb(method: str, args: tuple[Any, ...]) -> Any:
    """Answer one of :data:`_STREAM_BODY_VERBS`.

    ``openFetchStream`` opens a body when the host reads it, answering
    ``{"ok": body}`` or ``{"err": {"code", "message", "details"}}`` (settled,
    not raised: a raised error loses its code and details on the Workers RPC
    hop); ``releaseFetchStreams`` drops the ones the host let go of unopened;
    ``fetchStreamFailure`` answers ``None``, since no Python body records a
    typed error after sending bytes.

    Args:
        method: The verb.
        args: Its arguments.

    Returns:
        The verb's answer, converted with :func:`js`.
    """
    from .fetch_stream import open_fetch_stream, release_fetch_streams

    if method == "openFetchStream":
        try:
            value = await open_fetch_stream(str(py(args[0]) if args else ""))
        except PluginError as err:
            return js(_err_arm(err))
        return js({"ok": bytes(value) if isinstance(value, bytearray) else value})
    if method == "releaseFetchStreams":
        ids = py(args[0]) if args else []
        release_fetch_streams([str(i) for i in ids] if isinstance(ids, list) else [])
        return None
    # A Python body is bytes, a JavaScript ``Response`` or ``ReadableStream``,
    # or frames from Python, none of which records a typed error after
    # sending bytes (a streamed read ends with its own ``err`` frame).
    return None


def prepare_streamed_frames(value: Any) -> Any:
    """What ``executeStreamed`` returned, as it crosses to the bridge.

    Frames within one scalar stay ``bytes``. Larger frames, and a function
    that makes the frames on the host's read, are registered in this isolate
    (see :mod:`bookclerk_plugin_sdk.fetch_stream`) and replaced by
    ``{"fetchStream": id}``; the bridge answers the host with a byte stream
    it opens through ``openFetchStream``.

    Args:
        value: The session's answer.

    Returns:
        The bytes, or the marker.

    Raises:
        PluginError: ``internal`` when the answer is neither bytes nor a
            function; ``unavailable`` when the registry is full.
    """
    from .fetch_stream import register_fetch_reply, register_fetch_stream

    if isinstance(value, (bytes, bytearray, memoryview)):
        frames = bytes(value)
        if len(frames) <= MAX_SCALAR_BYTES:
            return frames
        # Bytes past one scalar are a write's frames (reads arrive as a
        # function): the batch committed, so the reply must not be refused
        # or dropped for room, here or in the bridge.
        [stream_id] = register_fetch_reply([lambda: frames], pinned=True)
        return {"fetchStream": stream_id, "pinned": True}
    if callable(value):
        make = value

        async def opened() -> Any:
            made = make()
            if inspect.isawaitable(made):
                made = await made
            return _frames_body(made)

        return {"fetchStream": register_fetch_stream(opened)}
    raise PluginError.from_wire(
        "internal",
        "executeStreamed must return bytes of frames or a function that makes them",
    )


def _frames_body(source: Any) -> Any:
    """Streamed frames as a body the registry hands the bridge.

    Args:
        source: ``bytes``, an async iterable of ``bytes``, or a JavaScript
            ``ReadableStream``.

    Returns:
        ``bytes``, a JavaScript byte stream over the iterable (inside the
        isolate; under the authoring stubs the iterator itself), or the
        stream unchanged.
    """
    if isinstance(source, (bytes, bytearray, memoryview)):
        return bytes(source)
    if hasattr(source, "__aiter__"):
        return _js_byte_stream(source.__aiter__())
    return source


def _js_byte_stream(chunks: Any) -> Any:
    """A JavaScript byte ``ReadableStream`` pulled from a Python async iterator.

    Each pull takes one chunk; a cancel closes the iterator, which runs its
    ``finally`` (a streamed read rolls back there). Under the authoring
    stubs there is no JavaScript, so the iterator itself is returned.

    Args:
        chunks: Async iterator of ``bytes``.

    Returns:
        The stream, or ``chunks`` outside the isolate.
    """
    if _to_js is None or Object is None:
        return chunks
    from js import ReadableStream, Uint8Array  # type: ignore[import-not-found]
    from pyodide.ffi import create_proxy  # type: ignore[import-not-found]

    proxies: list[Any] = []
    in_flight: asyncio.Task[Any] | None = None

    def destroy() -> None:
        # The JavaScript side holds the proxies until the stream settles.
        for proxy in proxies:
            with contextlib.suppress(Exception):
                proxy.destroy()
        proxies.clear()

    async def pull(controller: Any) -> None:
        nonlocal in_flight
        # Empty chunks are skipped here: a pull that enqueues nothing is not
        # called again, which would stall the stream.
        while True:
            in_flight = asyncio.ensure_future(chunks.__anext__())
            try:
                chunk = await in_flight
            except StopAsyncIteration:
                controller.close()
                request = getattr(controller, "byobRequest", None)
                if request is not None:
                    request.respond(0)
                destroy()
                return
            except BaseException:
                # The stream errors and is never pulled or cancelled again.
                destroy()
                raise
            finally:
                in_flight = None
            if chunk:
                controller.enqueue(Uint8Array.new(_to_js(bytes(chunk))))
                return

    async def cancel(_reason: Any = None) -> None:
        # ``aclose`` refuses while a step is running, so let the pending pull
        # finish first; the generator's ``finally`` then rolls a read back.
        pending = in_flight
        if pending is not None:
            with contextlib.suppress(BaseException):
                await pending
        close = getattr(chunks, "aclose", None)
        try:
            if close is not None:
                await close()
        finally:
            destroy()

    pull_proxy = create_proxy(pull)
    cancel_proxy = create_proxy(cancel)
    proxies.extend([pull_proxy, cancel_proxy])
    source = _to_js(
        {"type": "bytes", "pull": pull_proxy, "cancel": cancel_proxy},
        dict_converter=Object.fromEntries,
    )
    return ReadableStream.new(source)


class DatabaseAdapterEntrypoint(NamedEntrypoint):
    """``databaseAdapter`` entrypoint: opens typed SQL sessions for the host library.

    The adapter isolate drives sessions through two dispatch verbs on
    :meth:`bookclerkInvoke`: ``openSession`` returns a fresh session id, and
    ``session(id, method, *params)`` calls ``method`` on the retained
    :class:`AdapterDatabaseSession`; ``close`` releases the entry. A streamed
    answer past one scalar, or made on the host's read, stays in this isolate
    behind a marker (:func:`prepare_streamed_frames`), and ``openFetchStream``,
    ``releaseFetchStreams`` and ``fetchStreamFailure`` serve it as they serve
    a storefront's files.
    """

    bookclerk_methods = ("openSession", "dropUnit")

    async def openSession(self):
        """Open an :class:`AdapterDatabaseSession`."""
        raise _unsupported("openSession")

    async def dropUnit(self, _unit_ref: str):
        """Physically drop one provisioned binding unit.

        Args:
            _unit_ref: Adapter-native unit identity.

        Returns:
            ``None`` when the unit is dropped.

        Raises:
            PluginError: ``unsupported`` unless a subclass implements the drop.
        """
        raise _unsupported("dropUnit")

    async def bookclerkInvoke(self, context=None, method="", *args):
        """Adapter dispatch: ``openSession`` → session id; ``dropUnit``; ``session`` → call on a retained session.

        Args:
            context: Granted bindings for this invocation.
            method: ``openSession``, ``dropUnit``, ``session``, or a stream
                body verb.
            *args: For ``session``: ``(id, session_method, *params)``.

        Returns:
            The session id (``str``) for ``openSession``, else the session
            method result converted with :func:`js`.

        Raises:
            PluginError: ``invalid_params`` for an unknown session id,
                ``unsupported`` for a method outside the session surface.
        """
        method = str(method)
        if method == "openSession":
            session = await super().bookclerkInvoke(context, "openSession")
            if session is None:
                raise PluginError.from_wire("internal", "openSession returned no session")
            session_id = _fresh_session_id()
            _ADAPTER_SESSIONS[session_id] = session
            return session_id
        if method == "dropUnit":
            _apply_invocation_env(self, context)
            self.invocation = _invocation_of(context)
            unit_ref = str(py(args[0])) if args else ""
            await _await_maybe(self.dropUnit(unit_ref))
            return None
        if method == "session":
            if not args:
                raise PluginError.from_wire("invalid_params", "session requires an id")
            session_id = py(args[0])
            session = _ADAPTER_SESSIONS.get(session_id) if isinstance(session_id, str) else None
            if session is None:
                raise PluginError.from_wire(
                    "invalid_params", f"unknown adapter session {session_id!r}"
                )
            name = str(py(args[1])) if len(args) > 1 else ""
            target = getattr(session, name, None)
            if name not in _ADAPTER_SESSION_METHODS or not callable(target):
                raise _unsupported(name)
            _apply_invocation_env(self, context)
            self.invocation = _invocation_of(context)
            try:
                result = await _await_maybe(target(*(py(a) for a in args[2:])))
            except Exception as err:
                if name == "commitTransaction":
                    raise _untyped_commit_failure(err) from err
                raise
            finally:
                if name == "close":
                    _ADAPTER_SESSIONS.pop(session_id, None)
            if name == "executeStreamed":
                result = prepare_streamed_frames(result)
            return js(result)
        if method in _STREAM_BODY_VERBS:
            return await _stream_body_verb(method, args)
        return await super().bookclerkInvoke(context, method, *args)


class CliEntrypoint(NamedEntrypoint):
    """``cli`` entrypoint (``PluginCli``): ``describe()`` → ``CliSchema``, ``invoke(params)`` → ``CliInvokeResult``."""

    bookclerk_methods = ("describe", "invoke")

    async def describe(self):
        """Guest CLI schema (``{"commands": []}`` when the guest has no CLI)."""
        return {"commands": []}

    async def invoke(self, _params: abi.CliInvokeParams):
        """Invoke a guest CLI command (use :func:`cli_args` / :func:`json_payload`)."""
        raise _unsupported("invoke")


class OidcEntrypoint(NamedEntrypoint):
    """``oidc`` entrypoint: relying-party client templates and credential verification."""

    bookclerk_methods = ("clients", "authenticateUser")

    async def clients(self):
        """Plugin-provided OIDC client templates (list of ``OidcClientTemplate``)."""
        return []

    async def authenticateUser(self, _params: abi.AuthenticateUserParams):
        """Verify remote credentials on behalf of the host (``ExternalUser``)."""
        raise _unsupported("authenticateUser")


class MetadataEntrypoint(NamedEntrypoint):
    """``metadata`` entrypoint: bibliographic lookups against a public catalog.

    Records describe editions; the host decides identity.
    """

    bookclerk_methods = ("health", "lookup", "search", "chapters", "editions", "passages", "person")

    async def health(self) -> abi.HealthOk:
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def lookup(self, _params: abi.MetadataLookupParams) -> list[abi.MetadataRecord]:
        """Records for the editions the identifiers name (list of ``MetadataRecord``)."""
        raise _unsupported("lookup")

    async def search(self, _params: abi.MetadataSearchParams) -> list[abi.MetadataRecord]:
        """Records matching a title and author (list of ``MetadataRecord``)."""
        raise _unsupported("search")

    async def chapters(self, _params: abi.MetadataChaptersParams) -> abi.MetadataChapters:
        """Chapter layout of one edition (``MetadataChapters``)."""
        raise _unsupported("chapters")

    async def editions(self, _params: abi.MetadataEditionsParams) -> abi.MetadataEditions:
        """The work each identifier belongs to and that work's other editions.

        The host uses it to place a print or ebook ISBN from a bestseller
        list under a work and find the work's audio editions. Answer a group
        only for identifiers you could place, echoing the identifier as
        sent, and list only editions in ``mediaKinds`` (any when empty)
        (``MetadataEditionsParams`` → ``MetadataEditions``).
        """
        raise _unsupported("editions")

    async def passages(self, _params: abi.MetadataPassagesParams) -> abi.MetadataPassages:
        """Free-licensed text about one work, such as a plot summary.

        Find the work by its identifiers, never by its title. Answer only in
        ``languages`` (any when empty), as plain text with the page's
        ``https://`` address, its revision id and the text's SPDX licence.
        The host embeds the text into the work's narrative vector and keeps
        the text with its address, revision and licence
        (``MetadataPassagesParams`` → ``MetadataPassages``).
        """
        raise _unsupported("passages")

    async def person(self, _params: abi.MetadataPersonParams) -> abi.MetadataPerson:
        """Biographies and pictures of one author or narrator.

        Find the person by their own ``ids`` or by following
        ``workIdentifiers`` to the author or narrator with this name; a name
        alone answers only where one person is left it can be. Answer
        biographies only in ``languages`` (any when empty), as plain text,
        and give each entry the source name and licence its credit line
        needs. Return both lists, empty when the person is not known
        (``MetadataPersonParams`` → ``MetadataPerson``).
        """
        raise _unsupported("person")


class MediaDownloadEntrypoint(NamedEntrypoint):
    """``covers`` entrypoint: downloads cover images for the host.

    The host passes a ``sink`` destination; put the body for ``urls[i]`` under
    the key ``str(i)`` and return one ``DownloadResult`` per URL, in request
    order. The host sniffs, decodes and re-encodes every body.
    """

    bookclerk_methods = ("health", "downloadMedia")

    async def health(self) -> abi.HealthOk:
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def downloadMedia(
        self, _params: abi.MediaDownloadParams, _sink: Any
    ) -> list[abi.DownloadResult]:
        """Fetch each URL into ``_sink`` under its index (list of ``DownloadResult``)."""
        raise _unsupported("downloadMedia")


class MetadataFilesEntrypoint(NamedEntrypoint):
    """``metadataFiles`` entrypoint: reads and writes metadata files for the host.

    The host reads every file, chooses every path and writes every result, so
    the entrypoint only converts bytes. Each dialect is a
    ``[[metadata_files.dialects]]`` row in ``plugin.toml``; ``params["dialect"]``
    names the row.
    """

    bookclerk_methods = ("health", "parse", "render")

    async def health(self) -> abi.HealthOk:
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def parse(self, _params: abi.MetadataFileParseParams) -> abi.MetadataFileRecord:
        """What one file says (``MetadataFileRecord``).

        List every field the file states in ``present``, including ones it
        states as empty. Raise ``invalid_params`` for a file the dialect cannot
        read.
        """
        raise _unsupported("parse")

    async def render(self, _params: abi.MetadataFileRenderParams) -> bytes | str:
        """The new file: ``existing`` with ``fields`` set from ``record``.

        Everything else in the file is kept; a ``str`` is written as UTF-8.
        """
        raise _unsupported("render")


class AiEntrypoint(NamedEntrypoint):
    """``ai`` entrypoint: serves models to the host and to plugins with the grant.

    ``[ai].serves`` in ``plugin.toml`` declares the tasks. The host checks
    every listing and every reply, so a wrong vector count or length fails
    the run.
    """

    bookclerk_methods = ("health", "models", "run")

    async def health(self) -> abi.HealthOk:
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def models(self) -> abi.AiModelList:
        """The models served now (``AiModelList``).

        Must be cheap: do not load a model here. Change a model's
        ``revision`` whenever its weights, tokenizer or loaded language packs
        change, because outputs are comparable only within one revision.
        """
        return {"models": []}

    async def run(self, _params: abi.AiRunParams) -> abi.AiRunOk:
        """Run one model on one input (``AiRunOk``).

        Raise ``not_found`` for a model this plugin does not serve and
        ``invalid_params`` for an input of another task. For text embeddings
        return one vector per text, in input order
        (:func:`pack_embedding_vectors`), with the model's listed
        ``dimensions`` and ``revision``. For speech to text read the samples
        with :func:`unpack_speech_samples` and return the text as one line
        with the model's listed ``revision``, and the words with their times
        only when the model lists ``wordTimes``; audio without speech is an
        empty text. Return only the output of the model's task and leave
        ``model`` unset.
        """
        raise _unsupported("run")


class NotifierEntrypoint(NamedEntrypoint):
    """``notifier`` entrypoint: delivers messages the host already rendered.

    The host decides what to send and where; the entrypoint only sends to
    one outside service (a chat webhook, a mail relay, a paging service).
    ``[notifier]`` in ``plugin.toml`` declares the destination kinds, formats
    and personal address fields.
    """

    bookclerk_methods = ("health", "send", "validateDestination")

    async def health(self) -> abi.HealthOk:
        """Liveness / readiness probe (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def send(self, _params: abi.NotifySendParams) -> NotifySendResult | None:
        """Deliver one message to one destination (``NotifySent``).

        Raise ``rate_limited`` (with ``retryAfterMs`` in the details when the
        service says when) or ``unavailable`` for a failure worth retrying; any
        other error fails this destination. Never log the message when
        ``sensitive`` is set, nor ``addressJson``. ``None`` means the service
        took the message and gave no message id. ``state`` is ``delivered``
        only when the recipient's own service is known to have it, and
        ``ambiguous`` when it may have gone out but the answer was lost.
        """
        raise _unsupported("send")

    async def validateDestination(self, params: abi.NotifyValidateParams) -> abi.NotifyValidated:
        """Check and normalise a personal address (``NotifyValidated``).

        Raise ``invalid_params`` for an address the service would refuse. The
        default accepts the address as given.
        """
        return {"addressJson": params["addressJson"]}


class ObservabilityDestinationEntrypoint(NamedEntrypoint):
    """``observabilityDestination`` entrypoint: sends logs, traces and metrics.

    The host taps its own telemetry after redaction, batches it per signal
    and calls one handler per batch; each batch's ``body`` is one OTLP export
    request in the ``[observability] encoding`` the manifest chose. The host
    owns retries: return :func:`observability_retry` (or raise
    ``unavailable`` / ``rate_limited``) for a failure worth retrying, and
    :func:`otlp_outcome` turns an OTLP/HTTP answer into the right outcome.
    """

    bookclerk_methods = (
        "health",
        "logs",
        "traces",
        "metrics",
        "query",
        "hotRows",
        "dataPoints",
        "tail",
    )

    async def health(self) -> abi.HealthOk:
        """Report whether the platform can be reached (``HealthOk``)."""
        return {"ok": True, "detail": ""}

    async def logs(self, _batch: abi.ObservabilityBatch) -> abi.ObservabilityOutcome:
        """Send one ``ExportLogsServiceRequest`` (``ObservabilityOutcome``)."""
        raise _unsupported("logs")

    async def traces(self, _batch: abi.ObservabilityBatch) -> abi.ObservabilityOutcome:
        """Send one ``ExportTraceServiceRequest`` (``ObservabilityOutcome``)."""
        raise _unsupported("traces")

    async def metrics(self, _batch: abi.ObservabilityBatch) -> abi.ObservabilityOutcome:
        """Send one ``ExportMetricsServiceRequest`` (``ObservabilityOutcome``)."""
        raise _unsupported("metrics")

    async def query(self, _request: abi.ObservabilityQuery) -> abi.ObservabilityRows:
        """Answer a read-only SQL query over what a local store keeps.

        Only a store (``[observability] store = true``) overrides this; the
        default answers ``unsupported``. ``rows`` is one UTF-8 JSON array of
        arrays, one scalar per column; ``omittedKeys`` names the entries of
        ``pagedOutKeys`` whose files were not read.
        """
        raise _unsupported("query")

    async def hotRows(self, _request: abi.ObservabilityHotRequest) -> abi.ObservabilityHotReply:
        """Hand over the rows a local store holds in memory.

        Only a store overrides this: it answers ``{"kind": "rows", "value":
        {"tables": [...], "skipKeys": [...]}}`` with one Parquet file per
        table, or writes the rows to its files and answers ``{"kind":
        "pagedOutFiles", "value": {"keys": [...]}}`` (or ``{"kind":
        "pagedOut"}``, which names no file) when they do not fit
        ``maxBytes``. The default answers ``unsupported``.
        """
        raise _unsupported("hotRows")

    async def dataPoints(self, _batch: abi.ObservabilityBatch) -> abi.ObservabilityOutcome:
        """Keep one batch of plugins' custom data points, for a local store.

        The body is an OTLP ``ExportLogsServiceRequest`` in which every log
        record is one point, an event named
        ``OBSERVABILITY_DATA_POINT_EVENT`` with the dataset, ``index1``,
        ``blob1`` onwards, ``double1`` onwards and ``_sample_interval`` as
        attributes. Only a store overrides this; the default answers
        ``unsupported``.
        """
        raise _unsupported("dataPoints")

    async def tail(self, _batch: abi.ObservabilityBatch) -> abi.ObservabilityOutcome:
        """Receive one batch of tail items, for a tail consumer.

        A destination the library's ``tail_consumers`` names gets every
        finished request, job, event delivery, pass and plugin call with its
        logs and exceptions; read the body with ``parse_tail_items``. Other
        destinations keep this default, which answers ``unsupported``.
        """
        raise _unsupported("tail")


_OTLP_RETRYABLE_STATUSES = frozenset({408, 429, 502, 503, 504})

#: The largest rejected-record count read from an OTLP answer (2^53 - 1), as
#: in the Rust and TypeScript SDKs; a larger count is read as this one.
MAX_REJECTED_RECORDS = (1 << 53) - 1
"""HTTP statuses the OTLP/HTTP specification says to retry."""


def observability_ok() -> abi.ObservabilityOutcome:
    """The platform took every record.

    Returns:
        The ``ok`` outcome.
    """
    return {"kind": "ok"}


def observability_partial(
    rejected_records: int, message: str | None = None
) -> abi.ObservabilityOutcome:
    """The platform took the batch but refused some records for good.

    Args:
        rejected_records: Records the platform refused.
        message: The platform's reason.

    Returns:
        The ``partial`` outcome; never retried.
    """
    value: abi.ObservabilityPartial = {"rejectedRecords": rejected_records}
    if message:
        value["message"] = _clip_message(message)
    return {"kind": "partial", "value": value}


def observability_retry(
    retry_after_ms: int | None = None, message: str | None = None
) -> abi.ObservabilityOutcome:
    """The batch was not taken and may succeed later.

    Args:
        retry_after_ms: The platform's ``Retry-After`` in milliseconds; ``None``
            lets the host back off on its own.
        message: Why.

    Returns:
        The ``retry`` outcome.
    """
    value: abi.ObservabilityRetry = {}
    if retry_after_ms is not None:
        value["retryAfterMs"] = min(max(0, retry_after_ms), MAX_OBSERVABILITY_RETRY_AFTER_MS)
    if message:
        value["message"] = _clip_message(message)
    return {"kind": "retry", "value": value}


def observability_failed(message: str) -> abi.ObservabilityOutcome:
    """The batch was refused for good.

    Args:
        message: Why.

    Returns:
        The ``failed`` outcome.
    """
    return {"kind": "failed", "value": _clip_message(message)}


def otlp_outcome(
    status: int,
    retry_after: str | None,
    content_type: str | None,
    body: bytes,
    now: float | None = None,
) -> abi.ObservabilityOutcome:
    """Turn one OTLP/HTTP answer into an outcome.

    ``2xx`` is ``ok``, or ``partial`` when its ``partial_success`` rejected
    records; ``408``, ``429``, ``502``, ``503`` and ``504`` are ``retry``
    with the receiver's ``Retry-After``; anything else is ``failed`` with the
    receiver's message.

    Args:
        status: The HTTP status code.
        retry_after: The ``Retry-After`` header, or ``None``.
        content_type: The ``Content-Type`` header, or ``None``.
        body: The response body.
        now: The current Unix time in seconds, for an HTTP-date
            ``Retry-After``; defaults to the clock.

    Returns:
        What became of the batch.
    """
    if 200 <= status < 300:
        partial = parse_partial_success(content_type, body)
        if partial is not None and partial[0] > 0:
            return observability_partial(partial[0], partial[1] or None)
        return observability_ok()
    reason = f"HTTP {status}{_otlp_status_message(content_type, body)}"
    if status in _OTLP_RETRYABLE_STATUSES:
        return observability_retry(
            parse_retry_after(retry_after, time.time() if now is None else now), reason
        )
    return observability_failed(reason)


async def outcome_from_otlp_response(resp: Any) -> abi.ObservabilityOutcome:
    """Read a ``fetch`` answer from an OTLP/HTTP receiver; see :func:`otlp_outcome`.

    Args:
        resp: The receiver's response (a JS ``Response`` or anything with
            ``status``, ``headers.get`` and ``arrayBuffer()``). Its body is
            consumed.

    Returns:
        What became of the batch.
    """
    headers = resp.headers
    body = bytes(await resp.arrayBuffer()) if hasattr(resp, "arrayBuffer") else b""
    return otlp_outcome(
        int(resp.status), headers.get("retry-after"), headers.get("content-type"), body
    )


def outcome_from_network_error(error: BaseException) -> abi.ObservabilityOutcome:
    """Turn a failed ``fetch`` (no answer at all) into a ``retry``.

    Args:
        error: What ``fetch`` raised.

    Returns:
        A ``retry`` outcome that lets the host back off.
    """
    return observability_retry(None, f"network: {error}")


def gzip_body(body: bytes) -> bytes:
    """Compress a body with gzip, for ``Content-Encoding: gzip``.

    Args:
        body: The bytes to compress.

    Returns:
        The gzip stream's bytes.
    """
    import gzip

    return gzip.compress(body, mtime=0)


def parse_retry_after(value: str | None, now: float) -> int | None:
    """Parse a ``Retry-After`` header: delay seconds or an HTTP date.

    Args:
        value: The header, or ``None``.
        now: The current Unix time in seconds.

    Returns:
        The wait in milliseconds, capped at ``MAX_OBSERVABILITY_RETRY_AFTER_MS``,
        or ``None`` when the header is absent or unreadable.
    """
    if value is None:
        return None
    text = value.strip()
    if not text:
        return None
    if text.isascii() and text.isdigit():
        wait_ms = int(text[:12]) * 1000 if len(text) <= 12 else MAX_OBSERVABILITY_RETRY_AFTER_MS
    else:
        from email.utils import parsedate_to_datetime

        try:
            at = parsedate_to_datetime(text)
        except (TypeError, ValueError, IndexError):
            return None
        if at.tzinfo is None:
            at = at.replace(tzinfo=UTC)
        wait_ms = round((at.timestamp() - now) * 1000)
    return min(max(0, wait_ms), MAX_OBSERVABILITY_RETRY_AFTER_MS)


def parse_partial_success(content_type: str | None, body: bytes) -> tuple[int, str] | None:
    """Read the ``partial_success`` of an OTLP export response.

    The three signals share its layout: field 1 holds the rejected count,
    field 2 the message.

    Args:
        content_type: The ``Content-Type`` header, or ``None``.
        body: The response body.

    Returns:
        ``(rejected, message)``, or ``None`` when the body has none or cannot
        be read (an unreadable ``2xx`` body still means the batch was taken).
    """
    if not body:
        return None
    if _is_json_content(content_type):
        parsed = _otlp_json(body)
        partial = parsed.get("partialSuccess") if isinstance(parsed, dict) else None
        if not isinstance(partial, dict):
            return None
        rejected = 0
        for key in ("rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"):
            count = _otlp_json_count(partial.get(key))
            if count > 0:
                rejected = count
        message = partial.get("errorMessage")
        return rejected, message if isinstance(message, str) else ""
    outer = _protobuf_fields(body)
    if outer is None:
        return None
    inner = next((v for n, v in outer if n == 1 and isinstance(v, bytes)), None)
    if inner is None:
        return None
    fields = _protobuf_fields(inner)
    if fields is None:
        return None
    rejected, message = 0, ""
    for number, value in fields:
        if number == 1 and isinstance(value, int):
            rejected = min(value, MAX_REJECTED_RECORDS)
        elif number == 2 and isinstance(value, bytes):
            message = value.decode("utf-8", errors="replace")
    return rejected, message


def _otlp_json(body: bytes) -> Any:
    """Parse a JSON body as the Rust and TypeScript SDKs do, or ``None``.

    The body must be UTF-8 with no byte order mark, and ``NaN`` or
    ``Infinity`` are not JSON.
    """

    def refuse(constant: str) -> Any:
        raise ValueError(constant)

    try:
        return json.loads(body.decode("utf-8"), parse_constant=refuse)
    except (ValueError, UnicodeDecodeError, RecursionError):
        return None


def _otlp_json_count(value: object) -> int:
    """Read a JSON rejected count.

    A string of ASCII digits (protobuf JSON's spelling of a 64-bit integer)
    or a whole, non-negative number counts, capped at
    ``MAX_REJECTED_RECORDS``; anything else is ``0``.
    """
    count = 0
    if isinstance(value, str) and value.isascii() and value.isdigit():
        stripped = value.lstrip("0")
        count = MAX_REJECTED_RECORDS if len(stripped) > 16 else int(stripped or "0")
    elif isinstance(value, bool):
        count = 0
    elif isinstance(value, int):
        count = max(value, 0)
    elif isinstance(value, float) and value.is_integer() and value > 0:
        count = MAX_REJECTED_RECORDS if value >= MAX_REJECTED_RECORDS else int(value)
    return min(count, MAX_REJECTED_RECORDS)


def _is_json_content(content_type: str | None) -> bool:
    """Whether a content type is ``application/json`` (parameters ignored)."""
    return (content_type or "").split(";")[0].strip().lower() == "application/json"


def _protobuf_fields(data: bytes) -> list[tuple[int, int | bytes]] | None:
    """Split a protobuf message into varint and length-delimited fields.

    Fixed-width fields are skipped.

    Args:
        data: The message bytes.

    Returns:
        ``(field number, value)`` pairs, or ``None`` when the message is
        malformed.
    """
    fields: list[tuple[int, int | bytes]] = []
    at = 0
    while at < len(data):
        key = _read_varint(data, at)
        if key is None:
            return None
        tag, at = key
        number, wire = tag >> 3, tag & 7
        if number == 0:
            return None
        if wire == 0:
            value = _read_varint(data, at)
            if value is None:
                return None
            fields.append((number, value[0]))
            at = value[1]
        elif wire == 2:
            length = _read_varint(data, at)
            if length is None or length[0] > len(data) - length[1]:
                return None
            end = length[1] + length[0]
            fields.append((number, data[length[1] : end]))
            at = end
        elif wire in (1, 5):
            at += 8 if wire == 1 else 4
            if at > len(data):
                return None
        else:
            return None
    return fields


def _read_varint(data: bytes, at: int) -> tuple[int, int] | None:
    """Read one base-128 varint.

    Args:
        data: The message bytes.
        at: Where the varint starts.

    Returns:
        ``(value, offset after it)``, or ``None`` past the end or ten bytes.
    """
    value = 0
    for i in range(10):
        if at + i >= len(data):
            return None
        byte = data[at + i]
        value |= (byte & 0x7F) << (7 * i)
        if not byte & 0x80:
            return value & 0xFFFF_FFFF_FFFF_FFFF, at + i + 1
    return None


def _otlp_status_message(content_type: str | None, body: bytes) -> str:
    """Read the message of an error body (``google.rpc.Status``), if any.

    Args:
        content_type: The ``Content-Type`` header, or ``None``.
        body: The response body.

    Returns:
        ``": <message>"``, or an empty string.
    """
    if not body:
        return ""
    kind = (content_type or "").lower()
    if _is_json_content(content_type):
        parsed = _otlp_json(body)
        message = parsed.get("message") if isinstance(parsed, dict) else None
        return f": {message}" if isinstance(message, str) and message else ""
    if kind.startswith("application/x-protobuf"):
        fields = _protobuf_fields(body) or []
        raw = next((v for n, v in fields if n == 2 and isinstance(v, bytes)), None)
        text = "" if raw is None else raw.decode("utf-8", errors="replace")
        return f": {text}" if text else ""
    if kind.startswith("text/"):
        text = body[:MAX_OBSERVABILITY_MESSAGE_BYTES].decode("utf-8", errors="replace").strip()
        return f": {text}" if text else ""
    return ""


def _clip_message(message: str) -> str:
    """Cut a message to ``MAX_OBSERVABILITY_MESSAGE_BYTES`` UTF-8 bytes on a character boundary."""
    # A lone surrogate (JSON allows one) becomes U+FFFD, as the TypeScript
    # SDK's encoder does, rather than failing to encode.
    message = message.encode("utf-16", "surrogatepass").decode("utf-16", "replace")
    raw = message.encode("utf-8")
    if len(raw) <= MAX_OBSERVABILITY_MESSAGE_BYTES:
        return message
    return raw[:MAX_OBSERVABILITY_MESSAGE_BYTES].decode("utf-8", errors="ignore")


# --- records encoding: Loki, Splunk HEC, syslog (RFC 5424) and GELF ---------
#
# A ``records`` batch body (``[observability] encoding = "records"``) is one
# JSON document: a ``resource`` object and a ``records`` array, each record
# mirroring the OTLP log data model with plain JSON values. These helpers
# match the TypeScript (``@bookclerk/plugin-sdk/records``) and Rust
# (``bookclerk_plugin_sdk::records``) ones, which the shared fixture
# ``records-formats.json`` checks.

#: Default ``max_bytes`` of :func:`syslog_line`, what RFC 5425 receivers should take.
SYSLOG_DEFAULT_MAX_BYTES = 8192
#: Smallest ``max_bytes`` of :func:`syslog_line`: room for the header.
SYSLOG_MIN_MAX_BYTES = 480
#: Default SD-ID (32473 is the private enterprise number for documentation).
SYSLOG_DEFAULT_SD_ID = "bookclerk@32473"

_TIME_TEXT = re.compile(r"[0-9]{1,20}")
_LOKI_UNSAFE = re.compile(r"[^A-Za-z0-9_]")
_HEADER_UNSAFE = re.compile(r"[^\x21-\x7e]")
_SD_NAME_UNSAFE = re.compile(r"[^\x21-\x7e]|[= \]\"]")
_SD_VALUE_ESCAPE = re.compile(r"[\"\\\]]")
_GELF_UNSAFE = re.compile(r"[^A-Za-z0-9_.\-]")


#: ``scriptName`` of work the host itself ran (requests, jobs, passes).
TAIL_HOST_SCRIPT_NAME = "bookclerkd"

#: Most log lines one tail item carries.
MAX_TAIL_ITEM_LOGS = 1000

_TAIL_KINDS = frozenset({"request", "job", "event", "scheduled", "pluginCall"})
_TAIL_OUTCOMES = frozenset({"ok", "exception", "exceededDeadline", "canceled"})
_TAIL_EVENT_TEXT = ("method", "route", "jobKind", "eventType", "service", "plugin", "rpcMethod")
_MAX_SAFE_INTEGER = (1 << 53) - 1


def _is_count(value: object) -> bool:
    """Tell whether ``value`` is a whole number from 0 to 2^53 - 1 (never a bool)."""
    return (
        isinstance(value, int) and not isinstance(value, bool) and 0 <= value <= _MAX_SAFE_INTEGER
    )


def parse_tail_items(body: bytes) -> list[dict[str, Any]]:
    """Parse a ``tail`` batch body: one finished unit of work per item.

    A tail consumer (a destination the library's ``tail_consumers`` names)
    receives every finished request, job, event delivery, service pass and
    plugin call with the logs and exceptions recorded while it ran, after
    redaction. The shapes follow Cloudflare's ``TailItem`` and match the
    Rust and TypeScript SDKs (shared fixture ``tail-items.json``).

    Args:
        body: The batch's ``body``, at most ``MAX_OBSERVABILITY_BATCH_BYTES``.

    Returns:
        The items, in order: ``scriptName``, ``event`` (``kind`` and the
        fields its kind has), ``eventTimestamp`` and ``wallTimeMs`` (ms),
        ``outcome``, ``logs`` (``timestamp``, ``level``, ``message``,
        ``fields``), ``exceptions`` (``timestamp``, ``name``, ``message``),
        ``traceId``, ``spanId`` and ``truncated``; missing lists, fields and
        flags filled in, unknown fields dropped.

    Raises:
        ValueError: The body is larger than a batch may be, is not a JSON
            array, or an item lacks a field or has one of the wrong type.
    """
    if len(body) > MAX_OBSERVABILITY_BATCH_BYTES:
        raise ValueError("tail: the body is larger than a batch may be")
    try:
        parsed = json.loads(body.decode("utf-8", errors="replace"))
    except ValueError as err:
        raise ValueError("tail: the body is not JSON") from err
    if not isinstance(parsed, list):
        raise ValueError("tail: the body is not an array")
    return [_tail_item(item, index) for index, item in enumerate(parsed)]


def _tail_item(value: object, index: int) -> dict[str, Any]:
    """Check one tail item's shape and return it with defaults filled in.

    Args:
        value: The parsed item.
        index: Its place in the batch, for the error.

    Returns:
        The item.

    Raises:
        ValueError: A field is missing or has the wrong type.
    """

    def bad(field_name: str) -> ValueError:
        return ValueError(f"tail: item {index} has a bad `{field_name}`")

    if not isinstance(value, dict):
        raise bad("item")
    event = value.get("event")
    kind = event.get("kind") if isinstance(event, dict) else None
    if not isinstance(event, dict) or not isinstance(kind, str) or kind not in _TAIL_KINDS:
        raise bad("event")
    out_event: dict[str, Any] = {"kind": event["kind"]}
    for name in _TAIL_EVENT_TEXT:
        got = event.get(name)
        if got is None:
            continue
        if not isinstance(got, str):
            raise bad(f"event.{name}")
        out_event[name] = got
    status = event.get("status")
    if status is not None:
        if not _is_count(status) or status > 65535:
            raise bad("event.status")
        out_event["status"] = status
    outcome = value.get("outcome")
    if not isinstance(outcome, str) or outcome not in _TAIL_OUTCOMES:
        raise bad("outcome")
    logs = value.get("logs", [])
    if not isinstance(logs, list):
        raise bad("logs")
    exceptions = value.get("exceptions", [])
    if not isinstance(exceptions, list):
        raise bad("exceptions")
    truncated = value.get("truncated", False)
    if not isinstance(truncated, bool):
        raise bad("truncated")
    out_logs = []
    for line in logs:
        if (
            not isinstance(line, dict)
            or not _is_count(line.get("timestamp"))
            or not isinstance(line.get("level"), str)
            or not isinstance(line.get("message"), str)
        ):
            raise bad("logs")
        fields = line.get("fields", {})
        if not isinstance(fields, dict):
            raise bad("logs")
        out_logs.append(
            {
                "timestamp": line["timestamp"],
                "level": line["level"],
                "message": line["message"],
                "fields": fields,
            }
        )
    out_exceptions = []
    for error in exceptions:
        if (
            not isinstance(error, dict)
            or not _is_count(error.get("timestamp"))
            or not isinstance(error.get("name"), str)
            or not isinstance(error.get("message"), str)
        ):
            raise bad("exceptions")
        out_exceptions.append(
            {"timestamp": error["timestamp"], "name": error["name"], "message": error["message"]}
        )
    texts = {}
    for name in ("scriptName", "traceId", "spanId"):
        if not isinstance(value.get(name), str):
            raise bad(name)
        texts[name] = value[name]
    counts = {}
    for name in ("eventTimestamp", "wallTimeMs"):
        if not _is_count(value.get(name)):
            raise bad(name)
        counts[name] = value[name]
    return {
        "scriptName": texts["scriptName"],
        "event": out_event,
        "eventTimestamp": counts["eventTimestamp"],
        "wallTimeMs": counts["wallTimeMs"],
        "outcome": outcome,
        "logs": out_logs,
        "exceptions": out_exceptions,
        "traceId": texts["traceId"],
        "spanId": texts["spanId"],
        "truncated": truncated,
    }


def parse_records(body: bytes) -> dict[str, Any]:
    """Parse a ``records`` batch body.

    Args:
        body: The batch's ``body``, at most ``MAX_OBSERVABILITY_BATCH_BYTES``.

    Returns:
        ``{"resource": {...}, "records": [...]}``; each record has
        ``timeUnixNano`` and ``observedTimeUnixNano`` (decimal text),
        ``severityNumber``, ``severityText``, ``body``, ``attributes``,
        ``scope`` and, when set, ``traceId``, ``spanId`` and ``eventName``.

    Raises:
        ValueError: The body is larger than a batch may be or is not a
            records document.
    """
    if len(body) > MAX_OBSERVABILITY_BATCH_BYTES:
        raise ValueError("records: the body is larger than a batch may be")
    try:
        parsed = json.loads(body.decode("utf-8", errors="replace"))
    except ValueError as err:
        raise ValueError("records: the body is not JSON") from err
    if not isinstance(parsed, dict):
        raise ValueError("records: the body is not an object")
    resource = parsed.get("resource")
    records = parsed.get("records")
    if not isinstance(resource, dict):
        raise ValueError("records: `resource` is not an object")
    if not isinstance(records, list):
        raise ValueError("records: `records` is not an array")
    for index, record in enumerate(records):
        _check_record(record, index)
    return {"resource": resource, "records": records}


def _check_record(value: object, index: int) -> None:
    """Check one record's shape.

    Args:
        value: The parsed record.
        index: Its place in the batch, for the error.

    Raises:
        ValueError: A field is missing or has the wrong type.
    """

    def bad(name: str) -> ValueError:
        return ValueError(f"records: record {index} has a bad `{name}`")

    if not isinstance(value, dict):
        raise bad("record")
    for name in ("timeUnixNano", "observedTimeUnixNano"):
        time_text = value.get(name)
        if (
            not isinstance(time_text, str)
            or not _TIME_TEXT.fullmatch(time_text)
            or int(time_text) >= 1 << 64
        ):
            raise bad(name)
    number = value.get("severityNumber")
    if isinstance(number, bool) or not isinstance(number, int | float) or number != int(number):
        raise bad("severityNumber")
    if not isinstance(value.get("severityText"), str):
        raise bad("severityText")
    if not isinstance(value.get("attributes"), dict):
        raise bad("attributes")
    if not isinstance(value.get("scope"), str):
        raise bad("scope")
    for name in ("traceId", "spanId", "eventName"):
        if name in value and not isinstance(value[name], str):
            raise bad(name)
    if "body" not in value:
        raise bad("body")


def _number_text(value: float) -> str:
    """A number as JavaScript's ``String`` writes it, for the common cases.

    Args:
        value: An int or float from JSON.

    Returns:
        A whole number without a decimal point, anything else as ``repr``.
    """
    if isinstance(value, int):
        return str(value)
    if value.is_integer() and abs(value) < 1e21:
        return str(int(value))
    return repr(value)


def value_text(value: Any) -> str | None:
    """A value as text.

    Args:
        value: A plain JSON value.

    Returns:
        A string as it is, ``true``/``false``, a number in its shortest form,
        arrays and objects as compact JSON, or ``None`` for ``null``.
    """
    if value is None:
        return None
    if isinstance(value, str):
        return value
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int | float):
        return _number_text(value)
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def body_text(record: Mapping[str, Any]) -> str:
    """The text of a record's body; an absent body is empty.

    Args:
        record: The record.

    Returns:
        The message text.
    """
    return value_text(record.get("body")) or ""


def syslog_severity(severity_number: int) -> int:
    """The syslog severity (RFC 5424) of an OTel severity number.

    Args:
        severity_number: The OTel severity number.

    Returns:
        7 for TRACE and DEBUG, 6 for INFO or unset, 4 for WARN, 3 for ERROR,
        2 for FATAL.
    """
    if severity_number >= 21:
        return 2
    if severity_number >= 17:
        return 3
    if severity_number >= 13:
        return 4
    if severity_number >= 9 or severity_number <= 0:
        return 6
    return 7


def level_name(record: Mapping[str, Any]) -> str:
    """The lower-case level name of a record.

    Args:
        record: The record.

    Returns:
        Its severity text in lower case, else ``trace``, ``debug``, ``info``,
        ``warn``, ``error``, ``fatal`` or ``unknown`` from its number.
    """
    text = record["severityText"]
    if text:
        return str(text).lower()
    n = record["severityNumber"]
    for floor, name in ((21, "fatal"), (17, "error"), (13, "warn"), (9, "info"), (5, "debug")):
        if n >= floor:
            return name
    return "trace" if n >= 1 else "unknown"


def record_time(record: Mapping[str, Any]) -> int:
    """A record's time in nanoseconds: its own, else when the host saw it.

    Args:
        record: The record.

    Returns:
        Nanoseconds since the Unix epoch; 0 when neither is set.
    """
    time_nanos = int(record["timeUnixNano"])
    return time_nanos if time_nanos != 0 else int(record["observedTimeUnixNano"])


def epoch_seconds(nanos: int) -> float:
    """Seconds since the Unix epoch with millisecond precision (HEC, GELF).

    Args:
        nanos: Nanoseconds since the Unix epoch.

    Returns:
        Seconds, with three decimals at most.
    """
    return (nanos // 1_000_000) / 1000


def _resource_text(resource: Mapping[str, Any], key: str) -> str | None:
    """The text of a resource attribute, when it is set and not empty."""
    if key not in resource:
        return None
    return value_text(resource[key]) or None


def loki_label_name(name: str) -> str:
    """A name made safe for a Loki label or structured metadata key.

    Args:
        name: The attribute name.

    Returns:
        Characters outside ``[A-Za-z0-9_]`` as ``_``, with a ``_`` before a
        leading digit; ``_`` for an empty name.
    """
    out = _LOKI_UNSAFE.sub("_", name)
    if out == "" or out[0].isascii() and out[0].isdigit():
        out = f"_{out}"
    return out


def loki_push(
    doc: Mapping[str, Any],
    labels: Sequence[str] = (),
    structured_metadata: bool = True,
) -> dict[str, Any]:
    """Turn a records document into a Loki push request (JSON).

    Each record becomes one line (its body text) in the stream of its
    labels: ``service_name`` from the resource, ``level`` and any of
    ``labels`` the record or resource carries. Other attributes,
    ``trace_id``, ``span_id`` and ``scope_name`` go into structured metadata.

    Args:
        doc: The parsed batch.
        labels: Attribute names to send as stream labels; keep them few.
        structured_metadata: Whether to send structured metadata (Loki 3).

    Returns:
        ``{"streams": [...]}``, streams in order of their first record.
    """
    streams: dict[tuple[tuple[str, str], ...], dict[str, Any]] = {}
    service = _resource_text(doc["resource"], "service.name")
    for record in doc["records"]:
        stream_labels: dict[str, str] = {}
        if service is not None:
            stream_labels["service_name"] = service
        stream_labels["level"] = level_name(record)
        promoted: set[str] = set()
        for name in labels:
            value = record["attributes"].get(name)
            if value is None:
                value = doc["resource"].get(name)
            text = value_text(value)
            if not text:
                continue
            stream_labels[loki_label_name(name)] = text
            promoted.add(name)
        key = tuple(sorted(stream_labels.items()))
        stream = streams.setdefault(key, {"stream": stream_labels, "values": []})
        time_text = str(record_time(record))
        line = body_text(record)
        if not structured_metadata:
            stream["values"].append([time_text, line])
            continue
        metadata: dict[str, str] = {}
        for name, value in record["attributes"].items():
            if name in promoted:
                continue
            text = value_text(value)
            if text is not None:
                metadata[loki_label_name(name)] = text
        if "traceId" in record:
            metadata["trace_id"] = record["traceId"]
        if "spanId" in record:
            metadata["span_id"] = record["spanId"]
        metadata["scope_name"] = record["scope"]
        stream["values"].append([time_text, line, metadata])
    return {"streams": list(streams.values())}


def hec_events(
    doc: Mapping[str, Any],
    index: str | None = None,
    host: str | None = None,
    source: str | None = None,
    sourcetype: str = "bookclerk:log",
) -> list[dict[str, Any]]:
    """Turn a records document into Splunk HEC events, one per record.

    Args:
        doc: The parsed batch.
        index: The index; the token's default when ``None``.
        host: ``host``; default the resource's ``host.name``, else
            ``service.instance.id``.
        source: ``source``; default the resource's ``service.name``.
        sourcetype: ``sourcetype``.

    Returns:
        Events with ``time``, ``event`` (body text) and ``fields``
        (``severity``, ``trace_id``, ``span_id``, ``scope`` and every
        attribute that is not ``null``, as text); see :func:`hec_body`.
    """
    resource = doc["resource"]
    if host is None:
        host = _resource_text(resource, "host.name") or _resource_text(
            resource, "service.instance.id"
        )
    if source is None:
        source = _resource_text(resource, "service.name")
    events = []
    for record in doc["records"]:
        fields: dict[str, str] = {}
        for name, value in record["attributes"].items():
            text = value_text(value)
            if text is not None:
                fields[name] = text
        fields["severity"] = level_name(record)
        if "traceId" in record:
            fields["trace_id"] = record["traceId"]
        if "spanId" in record:
            fields["span_id"] = record["spanId"]
        fields["scope"] = record["scope"]
        event: dict[str, Any] = {
            "time": epoch_seconds(record_time(record)),
            "sourcetype": sourcetype,
            "event": body_text(record),
            "fields": fields,
        }
        if host is not None:
            event["host"] = host
        if source is not None:
            event["source"] = source
        if index is not None:
            event["index"] = index
        events.append(event)
    return events


def hec_body(events: Sequence[Mapping[str, Any]]) -> str:
    """Join HEC events into one request body, one JSON object per line."""
    return "\n".join(json.dumps(e, separators=(",", ":"), ensure_ascii=False) for e in events)


def _header_field(text: str | None, limit: int) -> str:
    """Text cut to printable US-ASCII and ``limit`` characters, or ``-``."""
    kept = _HEADER_UNSAFE.sub("", text or "")[:limit]
    return kept or "-"


def syslog_sd_name(name: str) -> str:
    """An SD-NAME: printable US-ASCII except ``=``, space, ``]``, ``"``; 32 at most.

    Args:
        name: The name.

    Returns:
        The name with other characters as ``_``; ``_`` for an empty name.
    """
    return _SD_NAME_UNSAFE.sub("_", name)[:32] or "_"


def syslog_timestamp(nanos: int) -> str:
    """An RFC 3339 UTC time with microseconds, as RFC 5424 takes it.

    Args:
        nanos: Nanoseconds since the Unix epoch.

    Returns:
        ``YYYY-MM-DDTHH:MM:SS.ffffffZ``.
    """
    seconds, rest = divmod(nanos, 1_000_000_000)
    stamp = datetime.fromtimestamp(seconds, UTC).strftime("%Y-%m-%dT%H:%M:%S")
    return f"{stamp}.{rest // 1000:06d}Z"


def _cut_utf8(text: str, limit: int) -> str:
    """Cut ``text`` to at most ``limit`` UTF-8 bytes on a character boundary."""
    raw = text.encode("utf-8", errors="replace")
    if len(raw) <= limit:
        return text
    if limit <= 0:
        return ""
    return raw[:limit].decode("utf-8", errors="ignore")


def syslog_line(
    record: Mapping[str, Any],
    resource: Mapping[str, Any],
    facility: int = 1,
    hostname: str | None = None,
    app_name: str | None = None,
    msgid: str | None = None,
    structured_data_id: str = SYSLOG_DEFAULT_SD_ID,
    bom: bool = False,
    max_bytes: int = SYSLOG_DEFAULT_MAX_BYTES,
) -> str:
    """Format one record as an RFC 5424 syslog message.

    ``<PRI>1 TIMESTAMP HOSTNAME APP-NAME - MSGID [SD] MSG``: one structured
    data element with ``trace_id``, ``span_id``, ``scope`` and each
    attribute; MSG the body text. A message longer than ``max_bytes`` loses
    the end of MSG, then the structured data if the header leaves no room.

    Args:
        record: The record.
        resource: The batch's resource attributes.
        facility: Facility, 0 to 23 (1, user-level, by default).
        hostname: HOSTNAME; default the resource's ``host.name``, else
            ``service.instance.id``.
        app_name: APP-NAME; default the resource's ``service.name``.
        msgid: MSGID; default ``-``.
        structured_data_id: The SD-ID.
        bom: Whether MSG starts with a byte order mark.
        max_bytes: Longest message in bytes, at least
            ``SYSLOG_MIN_MAX_BYTES``.

    Returns:
        The message, without framing (see :func:`syslog_frame`).

    Raises:
        ValueError: ``facility`` is not 0 to 23 or ``max_bytes`` is too small.
    """
    if isinstance(facility, bool) or not 0 <= facility <= 23:
        raise ValueError("syslog: facility must be 0 to 23")
    if max_bytes < SYSLOG_MIN_MAX_BYTES:
        raise ValueError(f"syslog: maxBytes must be at least {SYSLOG_MIN_MAX_BYTES}")
    pri = facility * 8 + syslog_severity(record["severityNumber"])
    when = record_time(record)
    host = _header_field(
        hostname
        if hostname is not None
        else _resource_text(resource, "host.name")
        or _resource_text(resource, "service.instance.id"),
        255,
    )
    app = _header_field(
        app_name if app_name is not None else _resource_text(resource, "service.name"), 48
    )
    stamp = "-" if when == 0 else syslog_timestamp(when)
    header = f"<{pri}>1 {stamp} {host} {app} - {_header_field(msgid, 32)}"

    def escape(value: str) -> str:
        return _SD_VALUE_ESCAPE.sub(lambda m: "\\" + m.group(0), value)

    params: list[str] = []
    if "traceId" in record:
        params.append(f'trace_id="{escape(record["traceId"])}"')
    if "spanId" in record:
        params.append(f'span_id="{escape(record["spanId"])}"')
    params.append(f'scope="{escape(record["scope"])}"')
    for name, value in record["attributes"].items():
        text = value_text(value)
        if text is not None:
            params.append(f'{syslog_sd_name(name)}="{escape(text)}"')
    sd = f"[{syslog_sd_name(structured_data_id)} {' '.join(params)}]"
    if len(f"{header} {sd} ".encode(errors="replace")) > max_bytes:
        sd = "-"
    head = f"{header} {sd} "
    message = ("﻿" if bom else "") + body_text(record)
    return head + _cut_utf8(message, max_bytes - len(head.encode(errors="replace")))


def syslog_frame(line: str) -> bytes:
    """Frame a syslog message for a stream (RFC 6587 octet counting).

    Args:
        line: The message.

    Returns:
        Its length in bytes, a space and the message.
    """
    raw = line.encode("utf-8", errors="replace")
    return f"{len(raw)} ".encode() + raw


def gelf_field_name(name: str) -> str:
    """A GELF additional field name for an attribute, with its leading ``_``.

    Args:
        name: The attribute name.

    Returns:
        Characters outside ``[A-Za-z0-9_.-]`` as ``_``; ``id`` (GELF reserves
        ``_id``) as ``id_``.
    """
    out = _GELF_UNSAFE.sub("_", name)
    if out == "id":
        out = "id_"
    return f"_{out}"


def gelf_message(
    record: Mapping[str, Any],
    resource: Mapping[str, Any],
    host: str | None = None,
) -> dict[str, Any]:
    """Format one record as a GELF 1.1 message.

    Args:
        record: The record.
        resource: The batch's resource attributes.
        host: ``host``; default the resource's ``host.name``, then
            ``service.instance.id``, ``service.name``, then ``bookclerk``.

    Returns:
        The message, with ``_trace_id``, ``_span_id``, ``_scope``,
        ``_severity`` and each attribute (numbers as numbers, anything else
        as text) as additional fields.
    """
    body = body_text(record)
    first = body.split("\n", 1)[0]
    if first.endswith("\r"):
        first = first[:-1]
    if host is None:
        host = (
            _resource_text(resource, "host.name")
            or _resource_text(resource, "service.instance.id")
            or _resource_text(resource, "service.name")
            or "bookclerk"
        )
    message: dict[str, Any] = {
        "version": "1.1",
        "host": host,
        "short_message": first or "-",
        "timestamp": epoch_seconds(record_time(record)),
        "level": syslog_severity(record["severityNumber"]),
    }
    if "\n" in body:
        message["full_message"] = body
    for name, value in record["attributes"].items():
        if value is None:
            continue
        if isinstance(value, int | float) and not isinstance(value, bool):
            message[gelf_field_name(name)] = value
        else:
            message[gelf_field_name(name)] = value_text(value) or ""
    message["_severity"] = level_name(record)
    if "traceId" in record:
        message["_trace_id"] = record["traceId"]
    if "spanId" in record:
        message["_span_id"] = record["spanId"]
    message["_scope"] = record["scope"]
    return message


class ProvisioningEntrypoint(NamedEntrypoint):
    """``provisioning`` entrypoint: guided setup at a cloud provider.

    The host collects a short-lived grant from the operator (a pasted API
    token), hands it to :meth:`provision` and stores what it returns: settings
    listed in ``[provisioning] outputs`` and credentials it seals. The grant is
    dropped after the call, so return any lasting credential you create. On a
    re-run ``CONFIG`` and ``SECRETS`` hold the earlier outputs: update or rotate
    rather than create again.
    """

    bookclerk_methods = ("provision", "deprovision")

    async def provision(self, request: abi.ProvisionRequest) -> abi.Provisioned:
        """Create (or update) what the instance needs.

        Args:
            request: The operator's grant and choices (``inputsJson``, a JSON
                object keyed by ``[provisioning] inputs``).

        Returns:
            Settings to store, credentials to seal and summary lines; see
            :func:`provisioned`.
        """
        raise _unsupported("provision")

    async def deprovision(self, request: abi.DeprovisionRequest) -> None:
        """Remove what :meth:`provision` created; what is already gone is not an error.

        Args:
            request: The operator's grant, or kind ``none`` to use stored secrets.
        """
        raise _unsupported("deprovision")


def provisioned(
    settings: dict[str, str | int | float | bool] | None = None,
    secrets: dict[str, str] | None = None,
    summary: list[str] | None = None,
) -> abi.Provisioned:
    """Build a ``Provisioned`` answer from plain values.

    Args:
        settings: Settings to store, by setting key.
        secrets: Credentials to seal, by ``secret`` setting key.
        summary: Lines for the setup screen.

    Returns:
        The wire shape :meth:`ProvisioningEntrypoint.provision` returns.
    """
    return {
        "settingsJson": json.dumps(settings or {}, separators=(",", ":")),
        "secrets": [{"key": key, "value": value} for key, value in (secrets or {}).items()],
        "summary": list(summary or []),
    }


class IngressEntrypoint(NamedEntrypoint):
    """``ingress`` entrypoint: gives the library a public ``https`` address.

    The host starts at most one ingress instance at a time. The Python SDK
    serves ``[ingress] kind = "direct"`` plugins (dynamic DNS, port mapping),
    which keep the address current and never receive requests; the ``ORIGIN``
    binding a relay plugin hands requests to is provided by the TypeScript
    SDK only.
    """

    bookclerk_methods = ("start", "health", "stop")

    async def start(self) -> abi.IngressStarted:
        """Bring the address up and return it once it serves (``IngressStarted``).

        The origin is ``https://`` and a host name, with no port, path or
        trailing slash.
        """
        raise _unsupported("start")

    async def health(self) -> abi.IngressHealth:
        """Whether the address is serving (``IngressHealth``)."""
        return {"serving": True}

    async def stop(self) -> None:
        """Take the address down; the host stops relying on it after this returns."""
        return None


# ---------------------------------------------------------------------------
# Database capabilities
# ---------------------------------------------------------------------------


class GuestDatabase:
    """Host-granted SQL transport behind a named ``[[databases]]`` binding."""

    async def execute(self, _request: ExecuteRequest) -> ExecuteReply:
        """Host-mediated typed batch (``ExecuteRequest`` → ``ExecuteReply``)."""
        raise _unsupported("execute")

    async def execute_streamed(self, _request: ExecuteRequest) -> bytes | AsyncIterable[bytes]:
        """The same batch answered as ``ExecuteStreamFrame`` bytes.

        The reply is counted against the session's ``maxStreamedResultBytes``
        / ``maxStreamedResultRows`` instead of the inline caps, so a result
        past them still arrives whole.

        Returns:
            Every frame, concatenated, or the frames as a byte stream.

        Raises:
            PluginError: ``unsupported`` on a host that predates the method.
        """
        raise _unsupported("executeStreamed")

    async def close(self) -> None:
        """Close the grant."""
        return None

    async def limits(self) -> DbCapabilities:
        """Negotiated limits of this session (``DbCapabilities``).

        Returns:
            The adapter's capability advertisement for this session.

        Raises:
            PluginError: ``unsupported`` on a host that predates the method.
        """
        raise _unsupported("limits")


class AdapterDatabaseSession:
    """Host ↔ database adapter session (``capabilities`` + typed ``execute``).

    The restore / identity methods are optional; the base class raises
    ``unsupported`` for each.
    """

    async def capabilities(self) -> Any:
        """Typed SQL-contract advertisement."""
        raise _unsupported("capabilities")

    async def execute(self, _request: ExecuteRequest) -> ExecuteReply:
        """Typed atomic batch (``ExecuteRequest`` → ``ExecuteReply``)."""
        raise _unsupported("execute")

    async def executeStreamed(self, _request: abi.AdapterExecuteRequest) -> Any:
        """The same atomic batch as ``execute``, answered as ``ExecuteStreamFrame`` bytes.

        The frames are counted against the advertised ``maxStreamedResultBytes``
        / ``maxStreamedResultRows``; adapters that advertise ``0`` for both
        keep this default, which answers ``unsupported``. The request carries
        the proven statements plus ``isolation`` and ``receipt``, like the
        adapter-side ``execute`` envelope.

        Return the frames whole as ``bytes``, or a function the SDK calls when
        the host reads the reply (returning ``bytes`` or an async iterable of
        ``bytes``), so a read runs and leaves the isolate while the host
        drains it. Frames past one scalar (``MAX_SCALAR_BYTES``) travel as a
        stream either way. A batch that writes must commit before it answers,
        so no tentative row is ever sent.
        ``db_value.execute_adapter_batch_streamed`` does both: it answers a
        small read-only batch inline, streams a larger one, and commits any
        other batch, with its replay receipt, first.

        Returns:
            The frames, or a function that makes them on the host's read.
        """
        raise _unsupported("executeStreamed")

    async def close(self) -> None:
        """Close the session."""
        return None

    async def bootstrap(self) -> Any:
        """Bootstrap-only diagnostic metadata (``DbBootstrap``)."""
        raise _unsupported("bootstrap")

    async def exportIdentity(self) -> list[Any]:
        """Identity high-water marks for a logical export (``IdentityHighWater`` rows)."""
        raise _unsupported("exportIdentity")

    async def importIdentity(self, _rows: list[Any]) -> None:
        """Restore identity high-water marks after a logical import."""
        raise _unsupported("importIdentity")

    async def listUserRelations(self) -> list[str]:
        """Names of user relations the host may drop before a restore."""
        raise _unsupported("listUserRelations")

    async def prepareUnitRestore(self) -> None:
        """Prepare the engine for a unit restore."""
        raise _unsupported("prepareUnitRestore")

    async def dropUserRelations(self, _names: list[str]) -> None:
        """Drop the named user relations."""
        raise _unsupported("dropUserRelations")

    async def assertRestoreConstraints(self) -> None:
        """Re-check constraints after a unit restore."""
        raise _unsupported("assertRestoreConstraints")

    async def openReadView(self) -> Any:
        """Open one consistent, read-only view of this unit for backup capture.

        Every read through ``executeOnHandle`` and ``exportHandleIdentity``
        must see the same point in time. Adapters that advertise
        ``consistentBackupRead`` implement it their own way.

        Returns:
            A ``DbUnitHandle`` (``id``, ``replacesInPlace`` false).
        """
        raise _unsupported("openReadView")

    async def openStagedUnit(self) -> Any:
        """Open a fresh, empty staging unit beside the live one for restore.

        Writes land only in the staging unit until ``commitStagedUnit``.
        Adapters that advertise ``atomicUnitRestore`` implement it.

        Returns:
            A ``DbUnitHandle`` saying whether committing replaces in place.
        """
        raise _unsupported("openStagedUnit")

    async def executeOnHandle(self, _handle: str, _request: abi.AdapterExecuteRequest) -> Any:
        """Run one atomic batch on a read view (reads only) or a staged unit.

        Args:
            _handle: ``DbUnitHandle.id`` from this session.
            _request: Proven statements plus isolation and receipt.

        Returns:
            The ``ExecuteReply``.
        """
        raise _unsupported("executeOnHandle")

    async def exportHandleIdentity(self, _handle: str) -> list[Any]:
        """Identity high-water marks as the handle sees them.

        Args:
            _handle: ``DbUnitHandle.id`` from this session.

        Returns:
            One ``IdentityHighWater`` row per identity column.
        """
        raise _unsupported("exportHandleIdentity")

    async def importHandleIdentity(self, _handle: str, _rows: list[Any]) -> None:
        """Apply identity high-water marks to a staged unit.

        Args:
            _handle: Staged ``DbUnitHandle.id`` from this session.
            _rows: High-water rows to apply.
        """
        raise _unsupported("importHandleIdentity")

    async def assertHandleConstraints(self, _handle: str) -> None:
        """Fail unless every constraint of the staged unit holds.

        Args:
            _handle: Staged ``DbUnitHandle.id`` from this session.
        """
        raise _unsupported("assertHandleConstraints")

    async def commitStagedUnit(self, _handle: str) -> Any:
        """Atomically make the staged unit the live unit and close the handle.

        Args:
            _handle: Staged ``DbUnitHandle.id`` from this session.

        Returns:
            A ``StagedUnitCommit``; ``unitRef`` is empty for an in-place swap.
        """
        raise _unsupported("commitStagedUnit")

    async def closeHandle(self, _handle: str) -> None:
        """Release a handle: a view, snapshot or transaction, or a staged unit.

        A transaction rolls back and an uncommitted staged unit is
        discarded. Unknown or already-closed handles are success.

        Args:
            _handle: ``DbUnitHandle.id`` from this session.
        """
        return None

    async def subscribe(self, _channels: list[str]) -> Any:
        """Start listening for commit hints on ``channels``; optional.

        Adapters that advertise ``nativeSubscriptions`` implement it. Answer
        only once the subscription is listening, so a commit after it is
        never missed. Channels are 1 to 32 bytes of ``a``-``z``, ``0``-``9``
        and ``_``, starting with a letter, at most
        ``MAX_SUBSCRIPTION_CHANNELS`` of them.

        Args:
            _channels: The channels to hear, as the host names them.

        Returns:
            A ``DbSubscription`` (``id``), already listening.
        """
        raise _unsupported("subscribe")

    async def awaitNotifications(self, _subscription: str, _wait_ms: int) -> Any:
        """Wait up to ``wait_ms`` for commit hints on a subscription.

        Answer at once with what arrived since the last answer, each channel
        once, or with empty ``channels`` when the wait ends (at most
        ``MAX_NOTIFICATION_WAIT_MS``). Set ``resynced`` when hints may have
        been lost (a reconnected listener), so the host re-reads everything.

        Args:
            _subscription: ``DbSubscription.id`` from this session.
            _wait_ms: Longest wait, in milliseconds.

        Returns:
            A ``DbNotifications`` (``channels``, ``resynced``).
        """
        raise _unsupported("awaitNotifications")

    async def unsubscribe(self, _subscription: str) -> None:
        """Stop a subscription. Unknown or already-closed ids are success.

        Args:
            _subscription: ``DbSubscription.id`` from this session.
        """
        return None

    async def openSnapshot(self, _lifetime_millis: int) -> Any:
        """Open a read-only snapshot fixed at one point in time.

        Batches through ``executeOnHandle`` may only ``SELECT``; the adapter
        ends the snapshot when its lifetime passes. Optional: adapters that
        advertise ``maxSnapshotMillis`` override it.

        Args:
            _lifetime_millis: Requested lifetime (``0`` = 30 s), clamped to
                ``maxSnapshotMillis``.

        Returns:
            A ``DbUnitHandle`` with an unguessable id scoped to this session.
        """
        raise _unsupported("openSnapshot")

    async def beginTransaction(self, _lifetime_millis: int, _label: str) -> Any:
        """Begin a serializable read-write transaction on one connection.

        Batches through ``executeOnHandle`` run in order inside it; when the
        lifetime passes before commit is sent, the adapter rolls back and
        refuses further calls. Optional: adapters that advertise
        ``maxTransactionMillis`` override it.

        Args:
            _lifetime_millis: Requested lifetime (``0`` = 2 s), clamped to
                ``maxTransactionMillis``.
            _label: Host operation name, for the adapter's logs only.

        Returns:
            A ``DbUnitHandle`` with an unguessable id scoped to this session.
        """
        raise _unsupported("beginTransaction")

    async def commitTransaction(self, _handle: str) -> None:
        """Commit a transaction and close its handle.

        Returning means committed. Raise ``outcome_unknown`` when commit was
        sent but its result never came back, ``transaction_aborted`` for a
        retryable confirmed rollback, and any other error for a confirmed
        rollback of this commit. A handle the session no longer holds
        answers ``not_found``, which never resolves an earlier
        ``outcome_unknown`` for it: the host reconciles that from its
        receipt.

        Args:
            _handle: Transaction ``DbUnitHandle.id`` from this session.
        """
        raise _unsupported("commitTransaction")

    async def rollbackTransaction(self, _handle: str) -> None:
        """Roll a transaction back and close its handle.

        Unknown, expired or already-closed transactions are success.

        Args:
            _handle: Transaction ``DbUnitHandle.id`` from this session.
        """
        return None


class _GrantedFetcher(Protocol):
    async def fetch(self, url: str, /, **kwargs: Any) -> Any: ...


class _GrantedGuestDatabase(GuestDatabase):
    """Granted-channel ``GuestDatabase`` over ``POST /db/execute``."""

    def __init__(
        self,
        granted: _GrantedFetcher,
        grant_token: str,
        signal: Any | None = None,
    ) -> None:
        self._granted = granted
        self._auth = {"Authorization": f"Bearer {grant_token}"}
        self._signal = signal

    async def execute(self, request: ExecuteRequest) -> ExecuteReply:
        from bookclerk_plugin_sdk.db_value import (
            decode_execute_result_reply,
            encode_execute_request,
        )

        body = encode_execute_request(request)
        kwargs: dict[str, Any] = {
            "method": "POST",
            "headers": {**self._auth, "content-type": "application/octet-stream"},
            "body": body,
        }
        if self._signal is not None:
            kwargs["signal"] = self._signal
        resp = await self._granted.fetch("http://granted/db/execute", **kwargs)
        data = await _granted_database_body(resp, "execute")
        try:
            return decode_execute_result_reply(data)
        except PluginError:
            raise
        except Exception as err:
            raise PluginError.from_wire("internal", str(err)) from err

    async def execute_streamed(self, request: ExecuteRequest) -> bytes | AsyncIterable[bytes]:
        """The same batch over ``POST /db/execute-streamed``.

        Args:
            request: Statements, binds and deadline.

        Returns:
            The response body, chunk by chunk when the channel streams it.
        """
        from bookclerk_plugin_sdk.db_value import encode_execute_request

        body = encode_execute_request(request)
        kwargs: dict[str, Any] = {
            "method": "POST",
            "headers": {**self._auth, "content-type": "application/octet-stream"},
            "body": body,
        }
        if self._signal is not None:
            kwargs["signal"] = self._signal
        resp = await self._granted.fetch("http://granted/db/execute-streamed", **kwargs)
        status = getattr(resp, "status", None)
        if status is not None and int(status) >= 400:
            await _granted_database_body(resp, "executeStreamed")
        return _granted_body_chunks(resp, "executeStreamed")

    async def limits(self) -> DbCapabilities:
        """Negotiated limits of the granted session (``GET /db/limits``).

        Returns:
            The adapter's ``DbCapabilities`` for this binding.
        """
        from bookclerk_plugin_sdk.db_value import decode_db_capabilities_reply

        kwargs: dict[str, Any] = {"method": "GET", "headers": {**self._auth}}
        if self._signal is not None:
            kwargs["signal"] = self._signal
        resp = await self._granted.fetch("http://granted/db/limits", **kwargs)
        data = await _granted_database_body(resp, "limits")
        try:
            return decode_db_capabilities_reply(data)
        except PluginError:
            raise
        except Exception as err:
            raise PluginError.from_wire("internal", str(err)) from err


async def _granted_database_body(resp: Any, method: str) -> bytes:
    """Read a granted ``/db/*`` response body.

    A non-2xx status maps onto the ``PluginError`` the channel implies:
    ``401`` is ``unauthorized``, ``413`` is ``limit_exceeded`` (the request was
    over the grant's ``maxRequestBytes``; the body is the canonical limit
    message, parsed back into ``details``), ``404`` and ``405`` are
    ``unsupported`` (an older host without the route) and anything else
    ``unavailable``.

    Args:
        resp: Granted-channel response.
        method: ``GuestDatabase`` method name for the error text.

    Returns:
        Response body bytes.

    Raises:
        PluginError: When the status is an error or the body is missing.
    """
    status = getattr(resp, "status", None)
    if status is not None and int(status) >= 400:
        text = await resp.text() if hasattr(resp, "text") else str(resp)
        message = f"database grant: {status} {text}".strip()
        if int(status) == 413:
            limit = parse_limit_exceeded(text)
            if limit is None:
                raise PluginError.from_wire("limit_exceeded", message)
            raise PluginError("limit_exceeded", message, limit_exceeded_details(limit))
        if int(status) in (404, 405):
            raise PluginError.from_wire(
                "unsupported",
                f"GuestDatabase.{method} is not served by this host ({message})",
            )
        code = "unauthorized" if int(status) == 401 else "unavailable"
        raise PluginError.from_wire(code, message)
    if hasattr(resp, "arrayBuffer"):
        raw = await resp.arrayBuffer()
        return bytes(raw)
    if hasattr(resp, "body"):
        return bytes(await resp.body)
    raise PluginError.from_wire("internal", f"granted {method} response missing body")


async def _reader_chunks(stream: Any) -> AsyncIterator[bytes]:
    """Read a web ``ReadableStream`` window by window.

    Args:
        stream: Object with a ``getReader()`` whose reader answers ``read()``
            with ``done`` / ``value`` records.

    Yields:
        Each non-empty window as ``bytes``, in order.
    """
    reader = stream.getReader()
    drained = False
    try:
        while True:
            result = await reader.read()
            if bool(getattr(result, "done", False)):
                drained = True
                return
            value = getattr(result, "value", None)
            if value is not None:
                yield _bytes(value)
    finally:
        # A consumer that stops early (an `iterate()` loop that breaks, a
        # decoder that refused a frame) cancels the unread body and releases
        # the reader instead of leaving the transfer parked behind the lock.
        if not drained:
            await _cancel_reader(reader)
        release = getattr(reader, "releaseLock", None)
        if release is not None:
            release()


async def _cancel_reader(reader: Any) -> None:
    """Cancel a web ``ReadableStreamDefaultReader``, ignoring a transport that refuses.

    Args:
        reader: The reader to cancel; one without ``cancel()`` is left as is.
    """
    cancel = getattr(reader, "cancel", None)
    if cancel is None:
        return
    try:
        result = cancel()
        if inspect.isawaitable(result):
            await result
    except Exception:  # noqa: BLE001  (best effort; the body is abandoned either way)
        return


async def _granted_body_chunks(resp: Any, method: str) -> AsyncIterator[bytes]:
    """Read a successful granted response body in chunks.

    A streaming body (``getReader``) is read window by window; anything else
    is read whole.

    Args:
        resp: Granted-channel response with a 2xx status.
        method: ``GuestDatabase`` method name for the error text.

    Yields:
        Body bytes in order.

    Raises:
        PluginError: ``internal`` when the response carries no body.
    """
    stream = getattr(resp, "body", None)
    if stream is not None and hasattr(stream, "getReader"):
        chunks = _reader_chunks(stream)
        try:
            async for chunk in chunks:
                yield chunk
        finally:
            # Closing this iterator closes the reader's too, so the body is
            # cancelled and the lock released before `aclose()` returns
            # rather than whenever the inner generator is finalized.
            await chunks.aclose()
        return
    if hasattr(resp, "arrayBuffer"):
        yield bytes(await resp.arrayBuffer())
        return
    if stream is not None:
        yield bytes(await stream)
        return
    raise PluginError.from_wire("internal", f"granted {method} response missing body")


def granted_databases(
    granted: _GrantedFetcher,
    database_tokens: dict[str, str],
    *,
    signal: Any | None = None,
) -> dict[str, DatabaseBinding]:
    """Build named :class:`DatabaseBinding` objects over ``POST /db/execute``.

    Each entry of ``database_tokens`` (binding name → per-invocation grant
    token) becomes an isolated D1-shaped binding whose terminal methods
    (``first``, ``run``, ``all``, ``batch``) are async and route through the
    granted transport — the same objects the adapter installs on ``env``.

    Args:
        granted: Granted-channel fetcher (``GRANTED`` service binding).
        database_tokens: Binding name → grant token.
        signal: Optional ``AbortSignal`` forwarded to every request.

    Returns:
        Binding name → :class:`DatabaseBinding`.
    """
    from bookclerk_plugin_sdk.db_value import create_database_binding

    databases: dict[str, Any] = {}
    for name, token in (database_tokens or {}).items():
        if not isinstance(token, str) or not token:
            continue
        binding_guest = _GrantedGuestDatabase(granted, token, signal)

        def _bind(g: _GrantedGuestDatabase) -> Any:
            async def bound_execute(request: ExecuteRequest) -> ExecuteReply:
                return await g.execute(request)

            async def bound_limits() -> DbCapabilities:
                return await g.limits()

            async def bound_streamed(request: ExecuteRequest) -> bytes | AsyncIterable[bytes]:
                return await g.execute_streamed(request)

            return create_database_binding(
                bound_execute, limits=bound_limits, execute_streamed=bound_streamed
            )

        databases[name] = _bind(binding_guest)
    return databases


class _TransportGuestDatabase(GuestDatabase):
    """``GuestDatabase`` over the adapter's granted transport stub.

    The trusted adapter isolate hands the author a ``GrantedDatabaseTransport``
    for each named ``[[databases]]`` binding; its ``executeBytes`` carries the
    Cap'n ``ExecuteRequest`` / ``ExecuteResultReply`` bytes, so the author
    encodes and decodes locally and never sees the grant token.

    The transport reports channel failures inside the reply (the ``err`` arm,
    or one ``err`` stream frame), so they decode here as typed
    :class:`PluginError` with their ``details``: an exception thrown across
    Workers RPC would lose both. Anything the stub still raises (the RPC call
    itself failing) becomes ``unavailable``.
    """

    def __init__(self, transport: Any) -> None:
        self._transport = transport

    async def _call(self, method: str, *args: Any) -> Any:
        """Call one transport method, typing whatever it raises.

        Args:
            method: Transport method name (``executeBytes``, ...).
            *args: Its arguments.

        Returns:
            The method's answer.

        Raises:
            PluginError: The stub's own ``PluginError`` unchanged; any other
                exception as ``unavailable``.
        """
        try:
            return await getattr(self._transport, method)(*args)
        except PluginError:
            raise
        except Exception as err:  # noqa: BLE001 - an RPC failure has no type of its own
            raise PluginError.from_wire(
                "unavailable", f"database transport {method}: {err}"
            ) from err

    async def execute(self, request: ExecuteRequest) -> ExecuteReply:
        from bookclerk_plugin_sdk.db_value import (
            decode_execute_result_reply,
            encode_execute_request,
        )

        body = encode_execute_request(request)
        raw = await self._call("executeBytes", js(body))
        data = _bytes(raw)
        if not data:
            raise PluginError.from_wire("internal", "granted execute reply missing body")
        try:
            return decode_execute_result_reply(data)
        except PluginError:
            raise
        except Exception as err:
            raise PluginError.from_wire("internal", str(err)) from err

    async def execute_streamed(self, request: ExecuteRequest) -> bytes | AsyncIterable[bytes]:
        """The same batch through the transport's streamed methods.

        A transport that offers ``openStreamedBytes`` hands the frames over as
        the channel delivers them, so ``iterate()`` decodes them chunk by
        chunk; an older transport's ``executeStreamedBytes`` answers whole.

        Args:
            request: Statements, binds and deadline.

        Returns:
            Every ``ExecuteStreamFrame``, as a byte stream or concatenated.

        Raises:
            PluginError: ``internal`` when the reply carries no body;
                ``unsupported`` when the transport offers no streamed read.
        """
        from bookclerk_plugin_sdk.db_value import encode_execute_request

        body = encode_execute_request(request)
        if hasattr(self._transport, "openStreamedBytes"):
            raw = await self._call("openStreamedBytes", js(body))
            if hasattr(raw, "getReader"):
                return _reader_chunks(raw)
        elif hasattr(self._transport, "executeStreamedBytes"):
            raw = await self._call("executeStreamedBytes", js(body))
        else:
            # A transport that predates the streamed read: the binding falls
            # back to its inline read.
            raise PluginError.from_wire(
                "unsupported", "GuestDatabase.executeStreamed is not offered by this transport"
            )
        data = _bytes(raw)
        if not data:
            raise PluginError.from_wire("internal", "granted executeStreamed reply missing body")
        return data

    async def limits(self) -> DbCapabilities:
        """Negotiated limits through the transport's ``limitsBytes``.

        Returns:
            The adapter's ``DbCapabilities`` for this binding.
        """
        from bookclerk_plugin_sdk.db_value import decode_db_capabilities_reply

        raw = await self._call("limitsBytes")
        data = _bytes(raw)
        if not data:
            raise PluginError.from_wire("internal", "granted limits reply missing body")
        try:
            return decode_db_capabilities_reply(data)
        except PluginError:
            raise
        except Exception as err:
            raise PluginError.from_wire("internal", str(err)) from err


def transport_database(transport: Any) -> DatabaseBinding:
    """Wrap an adapter ``GrantedDatabaseTransport`` stub as a :class:`DatabaseBinding`.

    Args:
        transport: Stub exposing ``executeBytes(bytes) -> bytes``,
            ``executeStreamedBytes(bytes) -> bytes`` and ``limitsBytes() -> bytes``.

    Returns:
        D1-shaped binding whose terminal methods route through the transport.
    """
    from bookclerk_plugin_sdk.db_value import create_database_binding

    guest = _TransportGuestDatabase(transport)

    async def bound_execute(request: ExecuteRequest) -> ExecuteReply:
        return await guest.execute(request)

    async def bound_limits() -> DbCapabilities:
        return await guest.limits()

    async def bound_streamed(request: ExecuteRequest) -> bytes | AsyncIterable[bytes]:
        return await guest.execute_streamed(request)

    return create_database_binding(
        bound_execute, limits=bound_limits, execute_streamed=bound_streamed
    )
