"""Personal-state replies and parameters survive the Python wire codecs."""

from __future__ import annotations

import unittest
from typing import Any

from bookclerk_plugin_sdk import _wire as wire


def _round_trip(codec: Any, value: Any) -> Any:
    return wire._decode_message(codec, wire._encode_message(codec, value))


ENTRY: dict[str, Any] = {
    "productId": "B0EXAMPLE1",
    "positionMs": 61000,
    "positionChangedAtUnixMs": 1765000000000,
    "runtimeMs": 36000000,
    "finished": "finished",
    "finishedChangedAtUnixMs": 1765000000000,
    "ratingOverall": 4,
    "ratingPerformance": 5,
    "ratingStory": 3,
    "ratingsChangedAtUnixMs": 1765000000000,
    "reviewTitle": "A quiet masterpiece",
    "reviewText": "The narration carries every chapter.",
    "reviewChangedAtUnixMs": 1765000000000,
    "readingStatus": "read",
    "readingStatusChangedAtUnixMs": 1765000000000,
    "startedOn": "2026-02-01",
    "finishedOn": "2026-02-28",
    "readingDatesChangedAtUnixMs": 1765000000000,
}

TRACKED: dict[str, Any] = {
    "productId": "work-1",
    "finished": "unknown",
    "ratingSteps": 7,
    "ratingsChangedAtUnixMs": 1765000000000,
    "readingStatus": "wantToRead",
    "storeRef": "428191",
}


class PersonalStateWireTests(unittest.TestCase):
    def test_an_entry_round_trips(self) -> None:
        self.assertEqual(_round_trip(wire._personal_state_entry_codec, ENTRY), ENTRY)

    def test_a_tracker_entry_round_trips(self) -> None:
        self.assertEqual(_round_trip(wire._personal_state_entry_codec, TRACKED), TRACKED)

    def test_a_read_reply_round_trips(self) -> None:
        reply = {
            "kind": "ok",
            "value": {"entries": [ENTRY], "nextCursor": "p2", "syncToken": "t2"},
        }
        self.assertEqual(_round_trip(wire._read_personal_state_reply_codec, reply), reply)

    def test_read_params_carry_titles_by_identifier(self) -> None:
        params = {
            "accountId": "a1",
            "productIds": ["work-1"],
            "syncToken": "",
            "cursor": "",
            "fields": {
                "position": False,
                "finished": False,
                "ratings": True,
                "review": True,
                "readingStatus": True,
                "readingDates": True,
            },
            "titles": [
                {
                    "productId": "work-1",
                    "identifiers": [
                        {"scheme": "hardcoverBook", "value": "428191"},
                        {"scheme": "isbn", "value": "9780000000002"},
                    ],
                    "storeRef": "428191",
                }
            ],
        }
        decoded = _round_trip(wire._read_personal_state_params_codec, params)
        self.assertEqual(decoded["titles"], params["titles"])
        self.assertTrue(decoded["fields"]["readingDates"])

    def test_a_wanted_titles_page_round_trips(self) -> None:
        reply = {
            "kind": "ok",
            "value": {
                "titles": [
                    {
                        "storeRef": "428191",
                        "title": "Worth the Wait",
                        "authors": ["Jess Marlow", "Alex Reed"],
                        "identifiers": [{"scheme": "hardcoverBook", "value": "428191"}],
                        "otherIdentifiers": [{"scheme": "isbn", "value": "9780306406157"}],
                        "coverUrl": "https://covers.example.com/1.jpg",
                    }
                ],
                "nextCursor": "72",
            },
        }
        self.assertEqual(_round_trip(wire._wanted_titles_reply_codec, reply), reply)

    def test_an_episode_page_round_trips(self) -> None:
        listed = {
            "accountId": "",
            "workKind": "podcast",
            "expressionKind": "narration",
            "mediaKind": "audio",
            "identifiers": [],
            "credits": [],
            "seriesEntries": [],
            "abridgement": "unabridged",
            "genres": [],
            "explicitness": "unknown",
            "entitlement": "free",
            "access": "available",
        }
        reply = {
            "kind": "ok",
            "value": {
                "show": {**listed, "productId": "show", "title": "The Example Hour"},
                "episodes": [
                    {
                        "record": {
                            **listed,
                            "productId": "e7",
                            "title": "Seven",
                            "parentProductId": "show",
                        },
                        "kind": "bonus",
                        "season": 2,
                        "number": 7,
                        "durationMs": 61_000,
                        "url": "https://example.org/7",
                    }
                ],
                "nextCursor": "200",
                "token": "t2",
                "nextCheckMs": 3_600_000,
                "ended": False,
                "unchanged": False,
                "personal": False,
                "movedTo": "https://example.org/new",
            },
        }
        decoded = _round_trip(wire._episode_page_reply_codec, reply)["value"]
        self.assertEqual(decoded["show"]["workKind"], "podcast")
        episode = decoded["episodes"][0]
        self.assertEqual(episode["record"]["parentProductId"], "show")
        self.assertEqual((episode["kind"], episode["season"], episode["number"]), ("bonus", 2, 7))
        self.assertEqual(decoded["nextCheckMs"], 3_600_000)
        self.assertEqual(decoded["movedTo"], "https://example.org/new")

    def test_a_write_round_trips(self) -> None:
        params = {
            "accountId": "a1",
            "changes": [
                {
                    "fields": {
                        "position": False,
                        "finished": False,
                        "ratings": True,
                        "review": False,
                        "readingStatus": False,
                        "readingDates": False,
                    },
                    "entry": {
                        "productId": "B0EXAMPLE1",
                        "finished": "unknown",
                        "ratingOverall": 4,
                        "readingStatus": "unknown",
                    },
                }
            ],
        }
        decoded = _round_trip(wire._write_personal_state_params_codec, params)
        self.assertEqual(decoded["changes"][0]["entry"]["productId"], "B0EXAMPLE1")
        self.assertTrue(decoded["changes"][0]["fields"]["ratings"])
        reply = {
            "kind": "ok",
            "value": {"outcomes": [{"productId": "B0EXAMPLE1", "status": "refused"}]},
        }
        self.assertEqual(
            _round_trip(wire._write_personal_state_reply_codec, reply)["value"]["outcomes"][0][
                "status"
            ],
            "refused",
        )


if __name__ == "__main__":
    unittest.main()
