"""OTLP/HTTP answers become the right observability outcome."""

from __future__ import annotations

import asyncio
import gzip
import json
import random
from datetime import UTC, datetime
from email.utils import format_datetime

from bookclerk_plugin_sdk._abi import (
    MAX_OBSERVABILITY_MESSAGE_BYTES,
    MAX_OBSERVABILITY_RETRY_AFTER_MS,
)
from bookclerk_plugin_sdk.workerd import (
    ObservabilityDestinationEntrypoint,
    gzip_body,
    otlp_outcome,
    outcome_from_network_error,
    outcome_from_otlp_response,
    parse_partial_success,
    parse_retry_after,
)

NOW = datetime(2026, 12, 8, tzinfo=UTC).timestamp()


def _varint(n: int) -> bytes:
    out = bytearray()
    while True:
        byte = n & 0x7F
        n >>= 7
        if n:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def _protobuf_response(rejected: int, message: str) -> bytes:
    text = message.encode()
    inner = b"\x08" + _varint(rejected) + b"\x12" + _varint(len(text)) + text
    return b"\x0a" + _varint(len(inner)) + inner


def test_success_and_partial_success() -> None:
    assert otlp_outcome(200, None, "application/x-protobuf", b"") == {"kind": "ok"}
    assert otlp_outcome(200, None, "application/json", b"{}") == {"kind": "ok"}
    warning = json.dumps({"partialSuccess": {"errorMessage": "slow"}}).encode()
    assert otlp_outcome(200, None, "application/json", warning) == {"kind": "ok"}
    for key in ("rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"):
        body = json.dumps({"partialSuccess": {key: "3", "errorMessage": "bad"}}).encode()
        assert otlp_outcome(200, None, "application/json; charset=utf-8", body) == {
            "kind": "partial",
            "value": {"rejectedRecords": 3, "message": "bad"},
        }
    assert otlp_outcome(200, None, "application/x-protobuf", _protobuf_response(7, "too old")) == {
        "kind": "partial",
        "value": {"rejectedRecords": 7, "message": "too old"},
    }
    assert otlp_outcome(200, None, "application/x-protobuf", b"\x0a\x7f") == {"kind": "ok"}
    assert parse_partial_success("application/x-protobuf", b"\xff") is None


def test_retry_and_failure() -> None:
    for status in (408, 429, 502, 503, 504):
        assert otlp_outcome(status, "2", None, b"", NOW) == {
            "kind": "retry",
            "value": {"retryAfterMs": 2000, "message": f"HTTP {status}"},
        }
    assert otlp_outcome(503, None, None, b"", NOW) == {
        "kind": "retry",
        "value": {"message": "HTTP 503"},
    }
    body = json.dumps({"code": 3, "message": "bad payload"}).encode()
    assert otlp_outcome(400, None, "application/json", body) == {
        "kind": "failed",
        "value": "HTTP 400: bad payload",
    }
    assert otlp_outcome(401, None, "text/plain", b"no key\n") == {
        "kind": "failed",
        "value": "HTTP 401: no key",
    }
    status = b"\x08\x10\x12\x04nope"
    assert otlp_outcome(403, None, "application/x-protobuf", status) == {
        "kind": "failed",
        "value": "HTTP 403: nope",
    }
    long = otlp_outcome(400, None, "text/plain", ("é" * 2000).encode())
    assert len(long["value"].encode()) <= MAX_OBSERVABILITY_MESSAGE_BYTES  # type: ignore[typeddict-item]


def test_retry_after_forms() -> None:
    assert parse_retry_after(None, NOW) is None
    assert parse_retry_after("", NOW) is None
    assert parse_retry_after("soon", NOW) is None
    assert parse_retry_after("0", NOW) == 0
    later = format_datetime(datetime.fromtimestamp(NOW + 30, UTC), usegmt=True)
    assert parse_retry_after(later, NOW) == 30000
    assert parse_retry_after("Mon, 07 Dec 2026 00:00:00 GMT", NOW) == 0
    assert parse_retry_after("99999", NOW) == MAX_OBSERVABILITY_RETRY_AFTER_MS
    assert parse_retry_after("9" * 400, NOW) == MAX_OBSERVABILITY_RETRY_AFTER_MS


def test_response_wrapper_network_error_and_gzip() -> None:
    class Headers:
        def get(self, name: str) -> str | None:
            return {"retry-after": "5"}.get(name)

    class Response:
        status = 429
        headers = Headers()

        async def arrayBuffer(self) -> bytes:  # noqa: N802 (JS name)
            return b""

    assert asyncio.run(outcome_from_otlp_response(Response())) == {
        "kind": "retry",
        "value": {"retryAfterMs": 5000, "message": "HTTP 429"},
    }
    assert outcome_from_network_error(OSError("refused")) == {
        "kind": "retry",
        "value": {"message": "network: refused"},
    }
    payload = b"resourceLogs" * 100
    assert gzip.decompress(gzip_body(payload)) == payload


def test_entrypoint_methods() -> None:
    assert ObservabilityDestinationEntrypoint.bookclerk_methods == (
        "health",
        "logs",
        "traces",
        "metrics",
    )


def test_random_bodies_never_raise() -> None:
    rng = random.Random(7)
    for _ in range(2000):
        body = bytes(rng.randrange(256) for _ in range(rng.randrange(64)))
        for kind in ("application/x-protobuf", "application/json", "text/plain"):
            assert otlp_outcome(200, None, kind, body)["kind"] in ("ok", "partial")
            assert otlp_outcome(400, None, kind, body)["kind"] == "failed"
