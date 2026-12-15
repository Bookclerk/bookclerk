"""OTLP/HTTP answers become the right observability outcome."""

from __future__ import annotations

import asyncio
import gzip
import json
import random
from datetime import UTC, datetime
from email.utils import format_datetime
from pathlib import Path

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
        "query",
        "hotRows",
        "dataPoints",
        "tail",
    )


def test_query_is_unsupported_unless_a_store_overrides_it() -> None:
    import asyncio

    entrypoint = ObservabilityDestinationEntrypoint.__new__(ObservabilityDestinationEntrypoint)
    request = {"sql": "SELECT 1", "startTimeUnixNano": 0, "endTimeUnixNano": 1, "maxRows": 1}
    try:
        asyncio.run(entrypoint.query(request))
    except Exception as err:  # noqa: BLE001 - the SDK's PluginError
        assert getattr(err, "code", None) == "unsupported"
    else:
        raise AssertionError("query answered without a store")


def test_random_bodies_never_raise() -> None:
    rng = random.Random(7)
    for _ in range(2000):
        body = bytes(rng.randrange(256) for _ in range(rng.randrange(64)))
        for kind in ("application/x-protobuf", "application/json", "text/plain"):
            assert otlp_outcome(200, None, kind, body)["kind"] in ("ok", "partial")
            assert otlp_outcome(400, None, kind, body)["kind"] == "failed"


# --- Shared vectors: the ``otlp_response`` fuzz corpus ----------------------
# ``otlp-response-vectors.json`` holds every seed of the Rust fuzz target with
# the Rust SDK's outcome (``otlp_response_vectors_are_current`` in
# bookclerk-plugin-sdk writes it). This reader gives the same outcome.

# The repository root, found by a folder it holds rather than a fixed depth,
# so the mutation run's copy under ``mutants/`` finds it too.
_REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
_VECTORS_PATH = (
    _REPO_ROOT / "packages" / "plugin-sdk" / "scripts" / "fixtures" / "otlp-response-vectors.json"
)
_RETRYABLE = {408, 429, 502, 503, 504}


def _vectors() -> list[dict]:
    vectors = json.loads(_VECTORS_PATH.read_text(encoding="utf-8"))
    assert len(vectors) >= 30, "otlp-response-vectors.json is incomplete"
    return vectors


def _outcome(v: dict, body: bytes) -> dict:
    return otlp_outcome(v["status"], v["retryAfter"], v["contentType"], body, v["nowMs"] / 1000)


def test_the_shared_vectors_read_as_in_rust() -> None:
    for v in _vectors():
        assert _outcome(v, bytes.fromhex(v["bodyHex"])) == v["outcome"], v["seed"]


def _mutate(body: bytes, rand: random.Random) -> bytes:
    data = bytearray(body)
    at = rand.randrange(len(data) + 1)
    kind = rand.randrange(4)
    if kind == 0 and data:
        data[at % len(data)] ^= 1 << rand.randrange(8)
    elif kind == 1:
        del data[at:]
    elif kind == 2:
        data.insert(at, rand.randrange(256))
    else:
        data[at:at] = data[at : at + 1 + rand.randrange(8)]
    return bytes(data)


def test_mutants_of_the_vectors_keep_the_outcome_bounds() -> None:
    # The fuzzer runs against the Rust reader; this sweep derives mutants of
    # every seed with a seeded generator and holds the outcome's bounds.
    rand = random.Random(0x07E1)
    partials = 0
    for v in _vectors():
        status = v["status"]
        ok_2xx = 200 <= status < 300
        for _ in range(32):
            got = _outcome(v, _mutate(bytes.fromhex(v["bodyHex"]), rand))
            value = got.get("value")
            message = value if got["kind"] == "failed" else (value or {}).get("message")
            if message is not None:
                assert len(message.encode("utf-8")) <= MAX_OBSERVABILITY_MESSAGE_BYTES
            if got["kind"] == "ok":
                assert ok_2xx, v["seed"]
            elif got["kind"] == "partial":
                partials += 1
                assert ok_2xx, v["seed"]
                assert 0 < value["rejectedRecords"] <= (1 << 53) - 1
            elif got["kind"] == "retry":
                assert status in _RETRYABLE, v["seed"]
                assert message.startswith(f"HTTP {status}")
                wait = value.get("retryAfterMs")
                assert wait is None or 0 <= wait <= MAX_OBSERVABILITY_RETRY_AFTER_MS
            else:
                assert got["kind"] == "failed"
                assert not ok_2xx and status not in _RETRYABLE, v["seed"]
                assert message.startswith(f"HTTP {status}")
    assert partials > 0, "some mutants still read as partial (the sweep is not all noise)"


def test_a_lone_surrogate_in_a_message_is_replaced() -> None:
    body = b'{"partialSuccess":{"rejectedSpans":"2","errorMessage":"a\\ud800b"}}'
    assert otlp_outcome(200, None, "application/json", body, NOW) == {
        "kind": "partial",
        "value": {"rejectedRecords": 2, "message": "a�b"},
    }
