"""Tail batch bodies parse alike in every SDK."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from bookclerk_plugin_sdk._abi import MAX_OBSERVABILITY_BATCH_BYTES
from bookclerk_plugin_sdk.workerd import TAIL_HOST_SCRIPT_NAME, parse_tail_items

# Find the repository by a folder its root holds, never by a fixed depth
# (docs/contributing/ci.md#python-sdk).
REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
FIXTURE = json.loads(
    (REPO_ROOT / "crates/bookclerk-plugin-abi/fixtures/observability/tail-items.json").read_text(
        encoding="utf-8"
    )
)


def _bytes(value: Any) -> bytes:
    """Encode ``value`` as compact JSON, as the host sends it."""
    return json.dumps(value).encode()


@pytest.mark.parametrize("case", FIXTURE["valid"], ids=lambda c: c["name"])
def test_valid_bodies_parse_to_the_shared_items(case: dict[str, Any]) -> None:
    """Every SDK fills in defaults and drops unknown fields alike."""
    assert parse_tail_items(_bytes(case["body"])) == case["items"]


@pytest.mark.parametrize("case", FIXTURE["invalid"], ids=lambda c: c["name"])
def test_invalid_bodies_are_refused(case: dict[str, Any]) -> None:
    """A wrong shape is refused with a ``tail:`` message."""
    with pytest.raises(ValueError, match="^tail: "):
        parse_tail_items(_bytes(case["body"]))


def test_bodies_that_are_not_json_or_too_large_are_refused() -> None:
    """Broken and oversized bodies never reach the handler's logic."""
    with pytest.raises(ValueError, match="not JSON"):
        parse_tail_items(b"[")
    with pytest.raises(ValueError, match="larger than a batch"):
        parse_tail_items(b" " * (MAX_OBSERVABILITY_BATCH_BYTES + 1))
    with pytest.raises(ValueError, match="bad `scriptName`"):
        parse_tail_items(_bytes([{**FIXTURE["valid"][1]["body"][0], "scriptName": 5}]))
    with pytest.raises(ValueError, match="bad `event.route`"):
        parse_tail_items(
            _bytes([{**FIXTURE["valid"][1]["body"][0], "event": {"kind": "request", "route": 1}}])
        )
    assert TAIL_HOST_SCRIPT_NAME == "bookclerkd"
