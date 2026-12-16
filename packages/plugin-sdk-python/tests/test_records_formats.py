"""Records batches become Loki, HEC, syslog and GELF payloads as in every SDK."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from bookclerk_plugin_sdk._abi import MAX_OBSERVABILITY_BATCH_BYTES
from bookclerk_plugin_sdk.workerd import (
    gelf_field_name,
    gelf_message,
    hec_body,
    hec_events,
    loki_label_name,
    loki_push,
    parse_records,
    syslog_frame,
    syslog_line,
    syslog_sd_name,
    syslog_severity,
    syslog_timestamp,
    value_text,
)

# Find the repository by a folder its root holds, never by a fixed depth
# (docs/contributing/ci.md#python-sdk).
REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
FIXTURE = json.loads(
    (
        REPO_ROOT / "crates/bookclerk-plugin-abi/fixtures/observability/records-formats.json"
    ).read_text(encoding="utf-8")
)

# The fixture's options use the TypeScript spellings.
_SYSLOG_KEYS = {
    "facility": "facility",
    "hostname": "hostname",
    "appName": "app_name",
    "msgid": "msgid",
    "structuredDataId": "structured_data_id",
    "bom": "bom",
    "maxBytes": "max_bytes",
}


def _encode(value: Any) -> bytes:
    """JSON bytes of ``value``."""
    return json.dumps(value).encode()


@pytest.mark.parametrize("case", FIXTURE["cases"], ids=lambda c: c["name"])
def test_shared_cases(case: dict[str, Any]) -> None:
    """Each SDK formats the shared documents alike."""
    doc = parse_records(_encode(case["document"]))
    options = case["options"]
    loki = options["loki"]
    assert (
        loki_push(
            doc,
            labels=loki.get("labels", ()),
            structured_metadata=loki.get("structuredMetadata", True),
        )
        == case["expected"]["loki"]
    )
    assert hec_events(doc, **options["hec"]) == case["expected"]["hec"]
    syslog = {_SYSLOG_KEYS[k]: v for k, v in options["syslog"].items()}
    assert [syslog_line(r, doc["resource"], **syslog) for r in doc["records"]] == case["expected"][
        "syslog"
    ]
    assert [gelf_message(r, doc["resource"], **options["gelf"]) for r in doc["records"]] == case[
        "expected"
    ]["gelf"]


def test_bad_bodies_are_refused() -> None:
    """A body that is not a records document is refused."""
    record = FIXTURE["cases"][0]["document"]["records"][0]
    bodiless = {k: v for k, v in record.items() if k != "body"}
    for bad in [
        b"not json",
        _encode([]),
        _encode({"resource": [], "records": []}),
        _encode({"resource": {}, "records": {}}),
        _encode({"resource": {}, "records": [{**record, "timeUnixNano": 5}]}),
        _encode({"resource": {}, "records": [{**record, "timeUnixNano": "-1"}]}),
        _encode({"resource": {}, "records": [{**record, "timeUnixNano": "18446744073709551616"}]}),
        _encode({"resource": {}, "records": [{**record, "severityNumber": 1.5}]}),
        _encode({"resource": {}, "records": [{**record, "severityNumber": True}]}),
        _encode({"resource": {}, "records": [{**record, "attributes": []}]}),
        _encode({"resource": {}, "records": [{**record, "traceId": 1}]}),
        _encode({"resource": {}, "records": [{**record, "scope": None}]}),
        _encode({"resource": {}, "records": [bodiless]}),
        bytes(MAX_OBSERVABILITY_BATCH_BYTES + 1),
    ]:
        with pytest.raises(ValueError, match="records:"):
            parse_records(bad)


def test_helpers() -> None:
    """Framing, joining, limits, severities and names."""
    assert syslog_frame("é ok") == "5 é ok".encode()
    assert hec_body([{"a": 1}, {"b": 2}]) == '{"a":1}\n{"b":2}'
    record = parse_records(_encode(FIXTURE["cases"][0]["document"]))["records"][0]
    with pytest.raises(ValueError):
        syslog_line(record, {}, facility=24)
    with pytest.raises(ValueError):
        syslog_line(record, {}, max_bytes=100)
    wide = {**record, "attributes": {f"k{n}": "v" * 20 for n in range(40)}}
    line = syslog_line(wide, {}, max_bytes=480)
    assert line.startswith("<") and " - - - - - " in line
    assert len(line.encode()) <= 480
    assert [syslog_severity(n) for n in (0, 1, 5, 9, 13, 17, 21, 24)] == [6, 7, 7, 6, 4, 3, 2, 2]
    assert loki_label_name("9.x-y") == "_9_x_y"
    assert loki_label_name("") == "_"
    assert gelf_field_name("id") == "_id_"
    assert syslog_sd_name("") == "_"
    assert syslog_timestamp(0) == "1970-01-01T00:00:00.000000Z"
    assert [value_text(v) for v in (None, True, 3, 1.0, 0.5, [1])] == [
        None,
        "true",
        "3",
        "1",
        "0.5",
        "[1]",
    ]
