"""Metadata provider parameters carry the lookup account through the wire codecs."""

from __future__ import annotations

import unittest
from typing import Any

from bookclerk_plugin_sdk import _wire as wire

CREDENTIAL: dict[str, Any] = {
    "accountId": "hardcover-42",
    "credentials": b'{"access_token":"t"}',
    "refreshKeptElsewhere": True,
}
"""A lookup account's sealed credential as the host hands it over."""

EMPTY: dict[str, Any] = {"accountId": "", "credentials": b"", "refreshKeptElsewhere": False}
"""The credential a provider without a lookup account reads."""

IDS: list[dict[str, Any]] = [{"scheme": "isbn", "value": "9780593135204"}]
"""Identifiers of one edition."""


def _round_trip(codec: Any, value: Any) -> Any:
    return wire._decode_message(codec, wire._encode_message(codec, value))


class MetadataCredentialTest(unittest.TestCase):
    def test_every_metadata_call_carries_the_credential(self) -> None:
        cases: list[tuple[Any, dict[str, Any]]] = [
            (wire._metadata_provider_lookup_params_codec, {"identifiers": IDS}),
            (wire._metadata_provider_search_params_codec, {"title": "Project Hail Mary"}),
            (wire._metadata_provider_chapters_params_codec, {"identifiers": IDS}),
            (
                wire._metadata_provider_editions_params_codec,
                {"identifiers": IDS, "mediaKinds": ["audio"]},
            ),
        ]
        for codec, params in cases:
            with self.subTest(codec=codec):
                out = _round_trip(codec, {"params": {**params, "credential": CREDENTIAL}})
                self.assertEqual(out["params"]["credential"], CREDENTIAL)
                for key, value in params.items():
                    self.assertEqual(out["params"][key], value)
                bare = _round_trip(codec, {"params": params})
                self.assertEqual(bare["params"]["credential"], EMPTY)


if __name__ == "__main__":
    unittest.main()
