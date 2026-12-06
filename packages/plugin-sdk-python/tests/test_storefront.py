"""Storefront record helpers: the shared text vectors (the same expected values
the Rust storefront crate and the TypeScript SDK check), plus record shapes."""

from __future__ import annotations

import json
import unittest
from pathlib import Path

from bookclerk_plugin_sdk.storefront import (
    MAX_ENTITY_PAGE,
    abridgement_from_flag,
    credits_from_display,
    decode_html_entities,
    entity_page_window,
    identifier,
    language_rank,
    normalize_identifier,
    normalize_language,
    sample_url,
    series_entries,
    split_display_names,
)

REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
VECTORS = (
    REPO_ROOT / "packages" / "plugin-sdk" / "scripts" / "fixtures" / "storefront-text-vectors.json"
)


class SharedVectorTests(unittest.TestCase):
    """Every helper matches the expected values Rust wrote."""

    def setUp(self) -> None:
        self.vectors = json.loads(VECTORS.read_text(encoding="utf-8"))

    def test_decode(self) -> None:
        for v in self.vectors["decode"]:
            self.assertEqual(decode_html_entities(v["input"]), v["expected"], v["input"])

    def test_split(self) -> None:
        for v in self.vectors["split"]:
            self.assertEqual(split_display_names(v["input"]), v["expected"], v["input"])

    def test_identifiers(self) -> None:
        for v in self.vectors["identifiers"]:
            got = normalize_identifier(v["scheme"], v["input"])
            self.assertEqual(got, v["expected"], v["input"])

    def test_languages(self) -> None:
        for v in self.vectors["languages"]:
            self.assertEqual(normalize_language(v["input"]), v["expected"], v["input"])

    def test_sample_urls(self) -> None:
        for v in self.vectors["sampleUrls"]:
            self.assertEqual(sample_url(v["input"]), v["expected"], v["input"])


class ShapeTests(unittest.TestCase):
    """Credits, identifiers, series and ranks come out in the wire shapes."""

    def test_shapes(self) -> None:
        self.assertEqual(
            credits_from_display("Dick Hill &amp; Peter Giles", "narrator"),
            [
                {"name": "Dick Hill", "role": "narrator", "level": "roleDefault"},
                {"name": "Peter Giles", "role": "narrator", "level": "roleDefault"},
            ],
        )
        self.assertEqual(credits_from_display(None, "author"), [])
        self.assertEqual(
            identifier("asin", " B00X ", " us "),
            {"scheme": "asin", "value": "B00X", "marketplace": "us"},
        )
        self.assertEqual(identifier("isbn", "978", " "), {"scheme": "isbn", "value": "978"})
        self.assertIsNone(identifier("isbn", "  "))
        self.assertEqual(series_entries(" Saga ", " 3 "), [{"name": "Saga", "position": "3"}])
        self.assertEqual(
            series_entries("Saga", None, " saga "), [{"name": "Saga", "storeSeriesId": "saga"}]
        )

    def test_entity_page_window(self) -> None:
        self.assertEqual(entity_page_window(45, 1, 20), (0, 20, 2))
        self.assertEqual(entity_page_window(45, 3, 20), (40, 45, None))
        self.assertEqual(entity_page_window(45, 0, 0), (0, 20, 2))
        self.assertEqual(entity_page_window(45, 9, 20), (45, 45, None))
        self.assertEqual(entity_page_window(500, 1, 10_000)[1], MAX_ENTITY_PAGE)
        self.assertEqual(series_entries("Saga", " "), [{"name": "Saga"}])
        self.assertEqual(series_entries(None, "1"), [])
        self.assertEqual(language_rank("english", "en"), 0)
        self.assertEqual(language_rank(None, "en"), 1)
        self.assertEqual(language_rank("spanish", "en"), 2)
        self.assertEqual(abridgement_from_flag(None), "unknown")
        self.assertEqual(abridgement_from_flag(True), "abridged")
        self.assertEqual(abridgement_from_flag(False), "unabridged")


if __name__ == "__main__":
    unittest.main()
