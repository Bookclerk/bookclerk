"""A store's dataPoints calls survive the Python wire codecs."""

from __future__ import annotations

import asyncio
import unittest
from typing import Any

from bookclerk_plugin_sdk import _abi as abi
from bookclerk_plugin_sdk import _wire as wire
from bookclerk_plugin_sdk.workerd import ObservabilityDestinationEntrypoint


def _round_trip(codec: Any, value: Any) -> Any:
    return wire._decode_message(codec, wire._encode_message(codec, value))


class DataPointsWireTests(unittest.TestCase):
    def test_a_data_points_batch_round_trips(self) -> None:
        params = {
            "batch": {
                "signal": "dataPoints",
                "encoding": "otlpProtobuf",
                "body": b"\x0a\x00",
                "recordCount": 3,
                "attempt": 1,
                "droppedRecords": 0,
                "temporality": "cumulative",
                "firstTimeUnixNano": 1,
                "lastTimeUnixNano": 2,
            }
        }
        decoded = _round_trip(wire._observability_destination_data_points_params_codec, params)[
            "batch"
        ]
        self.assertEqual(decoded["signal"], "dataPoints")
        self.assertEqual(bytes(decoded["body"]), b"\x0a\x00")
        self.assertEqual(decoded["recordCount"], 3)

    def test_a_data_points_reply_round_trips(self) -> None:
        reply = {"result": {"kind": "ok", "value": {"kind": "ok"}}}
        decoded = _round_trip(wire._observability_destination_data_points_results_codec, reply)
        self.assertEqual(decoded["result"]["kind"], "ok")

    def test_the_event_name_is_the_abi_constant(self) -> None:
        self.assertEqual(abi.OBSERVABILITY_DATA_POINT_EVENT, "bookclerk.data_point")
        self.assertIn("dataPoints", abi.OBSERVABILITY_SIGNALS)

    def test_data_points_is_unsupported_unless_a_store_overrides_it(self) -> None:
        entrypoint = ObservabilityDestinationEntrypoint.__new__(ObservabilityDestinationEntrypoint)
        with self.assertRaises(Exception) as caught:
            asyncio.run(entrypoint.dataPoints({}))  # type: ignore[arg-type]
        self.assertEqual(getattr(caught.exception, "code", None), "unsupported")


if __name__ == "__main__":
    unittest.main()
