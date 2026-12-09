"""Feed replies and parameters survive the Python wire codecs unchanged."""

from __future__ import annotations

import unittest
from typing import Any

from bookclerk_plugin_sdk import _wire as wire


def _round_trip(codec: Any, value: Any) -> Any:
    return wire._decode_message(codec, wire._encode_message(codec, value))


HIT: dict[str, Any] = {
    "productId": "9780593135204",
    "title": "Project Hail Mary",
    "origin": "",
    "genres": [],
    "abridgement": "unknown",
    "workKind": "unspecified",
    "expressionKind": "unspecified",
    "mediaKind": "print",
    "identifiers": [{"scheme": "isbn", "value": "9780593135204"}],
    "credits": [],
    "seriesEntries": [],
    "explicitness": "unknown",
}

DESCRIPTOR: dict[str, Any] = {
    "feedId": "hardcover-fiction",
    "title": "Hardcover Fiction",
    "subtitle": "Weekly sales",
    "kind": "bestseller",
    "regions": ["us"],
    "languages": ["en"],
    "refreshEveryHours": 168,
    "attribution": {"label": "Data from Example Lists", "url": "https://lists.example/hf"},
    "mediaKinds": ["print"],
}

PAGE: dict[str, Any] = {
    "listDate": "2026-12-06",
    "entries": [
        {"rank": 1, "previousRank": 2, "weeksOnList": 9, "hit": HIT},
        {"rank": 2, "hit": HIT},
    ],
    "nextCursor": "page-2",
}

ERROR: dict[str, Any] = {"code": "not_found", "message": "no such feed", "details": ""}


class FeedWireTests(unittest.TestCase):
    def test_a_catalog_hit_round_trips(self) -> None:
        decoded = _round_trip(wire._catalog_hit_codec, HIT)
        self.assertEqual(decoded["identifiers"], HIT["identifiers"])
        self.assertEqual(decoded["mediaKind"], "print")

    def test_a_feed_list_reply_round_trips(self) -> None:
        ok = {"kind": "ok", "value": {"feeds": [DESCRIPTOR]}}
        decoded = _round_trip(wire._feed_list_reply_codec, ok)
        self.assertEqual(decoded["kind"], "ok")
        feed = decoded["value"]["feeds"][0]
        for key in ("feedId", "title", "subtitle", "kind", "regions", "languages"):
            self.assertEqual(feed[key], DESCRIPTOR[key])
        self.assertEqual(feed["refreshEveryHours"], 168)
        self.assertEqual(feed["attribution"], DESCRIPTOR["attribution"])
        self.assertEqual(feed["mediaKinds"], ["print"])
        err = _round_trip(wire._feed_list_reply_codec, {"kind": "err", "value": ERROR})
        self.assertEqual(err, {"kind": "err", "value": ERROR})

    def test_a_feed_page_reply_round_trips(self) -> None:
        decoded = _round_trip(wire._feed_page_reply_codec, {"kind": "ok", "value": PAGE})
        page = decoded["value"]
        self.assertEqual(page["listDate"], "2026-12-06")
        self.assertEqual(page["nextCursor"], "page-2")
        self.assertEqual([e["rank"] for e in page["entries"]], [1, 2])
        self.assertEqual(page["entries"][0]["previousRank"], 2)
        self.assertEqual(page["entries"][0]["weeksOnList"], 9)
        self.assertNotIn("previousRank", page["entries"][1])
        self.assertEqual(page["entries"][1]["hit"]["title"], "Project Hail Mary")
        err = _round_trip(wire._feed_page_reply_codec, {"kind": "err", "value": ERROR})
        self.assertEqual(err, {"kind": "err", "value": ERROR})

    def test_unknown_reply_members_are_refused(self) -> None:
        for codec in (wire._feed_list_reply_codec, wire._feed_page_reply_codec):
            with self.assertRaises(ValueError):
                wire._encode_message(codec, {"kind": "maybe", "value": {}})

    def test_the_method_parameters_and_results_round_trip(self) -> None:
        params = {"feedId": "hardcover-fiction", "region": "us", "cursor": "", "limit": 15}
        self.assertEqual(_round_trip(wire._read_feed_params_codec, params), params)
        self.assertEqual(
            _round_trip(wire._content_source_read_feed_params_codec, {"params": params}),
            {"params": params},
        )
        self.assertEqual(_round_trip(wire._content_source_list_feeds_params_codec, {}), {})
        listed = {"result": {"kind": "ok", "value": {"feeds": []}}}
        self.assertEqual(
            _round_trip(wire._content_source_list_feeds_results_codec, listed)["result"]["kind"],
            "ok",
        )
        read = {"result": {"kind": "ok", "value": {"entries": []}}}
        self.assertEqual(
            _round_trip(wire._content_source_read_feed_results_codec, read)["result"]["value"][
                "entries"
            ],
            [],
        )


if __name__ == "__main__":
    unittest.main()
