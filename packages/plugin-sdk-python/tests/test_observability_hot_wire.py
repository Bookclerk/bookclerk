"""A store's hotRows calls and query extras survive the Python wire codecs."""

from __future__ import annotations

import asyncio
import unittest
from typing import Any

from bookclerk_plugin_sdk import _wire as wire
from bookclerk_plugin_sdk.workerd import ObservabilityDestinationEntrypoint

#: A nanosecond time past 2^53, whose last digits a double would lose.
EXACT_NS = 1_796_810_400_000_000_001

PARQUET = b"PAR1" + bytes(range(8)) + b"PAR1"


def _round_trip(codec: Any, value: Any) -> Any:
    return wire._decode_message(codec, wire._encode_message(codec, value))


class HotRowsWireTests(unittest.TestCase):
    def test_the_hot_rows_ask_round_trips(self) -> None:
        params = {
            "request": {
                "tables": ["logs", "spans"],
                "startTimeUnixNano": EXACT_NS,
                "endTimeUnixNano": (1 << 64) - 1,
                "maxBytes": 40960,
            }
        }
        self.assertEqual(
            _round_trip(wire._observability_destination_hot_rows_params_codec, params), params
        )

    def test_every_hot_rows_answer_round_trips(self) -> None:
        answers: list[dict[str, Any]] = [
            {
                "kind": "rows",
                "value": {
                    "tables": [{"table": "logs", "parquet": PARQUET}],
                    "skipKeys": ["after:0000000000000002-7"],
                },
            },
            {"kind": "pagedOut"},
            {"kind": "pagedOutFiles", "value": {"keys": ["after:0000000000000002-7"]}},
            {
                "kind": "err",
                "value": {"code": "unavailable", "message": "bucket down", "details": ""},
            },
        ]
        for answer in answers:
            decoded = _round_trip(
                wire._observability_destination_hot_rows_results_codec, {"result": answer}
            )["result"]
            self.assertEqual(decoded["kind"], answer["kind"])
            if answer["kind"] == "rows":
                self.assertEqual(bytes(decoded["value"]["tables"][0]["parquet"]), PARQUET)
                self.assertEqual(decoded["value"]["skipKeys"], answer["value"]["skipKeys"])
            if answer["kind"] == "pagedOutFiles":
                self.assertEqual(decoded["value"], answer["value"])
            if answer["kind"] == "err":
                self.assertEqual(decoded["value"]["message"], "bucket down")
        with self.assertRaises(ValueError):
            wire._encode_message(wire._observability_hot_reply_codec, {"kind": "nope"})

    def test_a_query_carries_other_replicas_rows(self) -> None:
        params = {
            "request": {
                "sql": "SELECT 1",
                "startTimeUnixNano": EXACT_NS,
                "endTimeUnixNano": EXACT_NS + 2,
                "maxRows": 10,
                "extraRows": [{"table": "spans", "parquet": PARQUET}],
                "skipKeys": ["logs/2026/12/09/10/1-2-0000000000000001-1.parquet"],
                "pagedOutKeys": ["after:0000000000000003-1"],
            }
        }
        decoded = _round_trip(wire._observability_destination_query_params_codec, params)["request"]
        self.assertEqual(decoded["extraRows"][0]["table"], "spans")
        self.assertEqual(bytes(decoded["extraRows"][0]["parquet"]), PARQUET)
        for name in ("skipKeys", "pagedOutKeys", "startTimeUnixNano", "endTimeUnixNano"):
            self.assertEqual(decoded[name], params["request"][name], name)

    def test_a_query_answer_names_what_it_left_out(self) -> None:
        rows = {
            "columns": ["n"],
            "rows": b"[[1]]",
            "truncated": False,
            "omittedKeys": ["after:0000000000000003-1"],
        }
        reply = {"result": {"kind": "ok", "value": rows}}
        decoded = _round_trip(wire._observability_destination_query_results_codec, reply)["result"]
        self.assertEqual(decoded["value"]["omittedKeys"], rows["omittedKeys"])

    def test_hot_rows_is_unsupported_unless_a_store_overrides_it(self) -> None:
        entrypoint = ObservabilityDestinationEntrypoint.__new__(ObservabilityDestinationEntrypoint)
        request = {"tables": ["logs"], "startTimeUnixNano": 0, "endTimeUnixNano": 1, "maxBytes": 1}
        with self.assertRaises(Exception) as caught:
            asyncio.run(entrypoint.hotRows(request))  # type: ignore[arg-type]
        self.assertEqual(getattr(caught.exception, "code", None), "unsupported")


if __name__ == "__main__":
    unittest.main()
