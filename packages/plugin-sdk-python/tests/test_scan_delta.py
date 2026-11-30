"""``ScanDelta``: full and delta passes, removals, stale tokens and the shared
token vectors, against a served database under every testkit profile.

Needs the ``bookclerk-db-testkit`` binary (see ``test_testkit.py``); the
database cases skip without it.
"""

from __future__ import annotations

import asyncio
import json
import os
import shutil
import unittest
from pathlib import Path
from typing import Any

from bookclerk_plugin_sdk.scan_page import (
    SCAN_STATE_BINDING,
    ScanDelta,
    parse_scan_delta_token,
    scan_book_fingerprint,
    scan_delta_generation,
    scan_delta_key,
    scan_delta_migrations,
    scan_delta_migrations_for,
)
from bookclerk_plugin_sdk.testkit import TEST_DATABASE_PROFILES, create_test_database
from bookclerk_plugin_sdk.workerd import PluginError

REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
VECTORS = REPO_ROOT / "packages" / "plugin-sdk" / "scripts" / "fixtures" / "scan-delta-vectors.json"


def _binary() -> str | None:
    """The kit binary when one is configured, on ``PATH`` or already built."""
    if os.environ.get("BOOKCLERK_DB_TESTKIT"):
        return os.environ["BOOKCLERK_DB_TESTKIT"]
    built = REPO_ROOT / "target" / "debug" / "bookclerk-db-testkit"
    return shutil.which("bookclerk-db-testkit") or (str(built) if built.is_file() else None)


def _params(account: str, token: str = "", cursor: str = "") -> dict[str, Any]:
    """A scan request for ``account`` starting from ``token``."""
    return {"accountId": account, "cursor": cursor, "syncToken": token, "pageSize": 0}


async def _pass(db: Any, account: str, token: str, pages: list[list[dict[str, Any]]]) -> list[Any]:
    """Run one whole pass over ``pages`` and return every reply."""
    delta = await ScanDelta.open(db, _params(account, token))
    replies = []
    for i, books in enumerate(pages):
        cursor = "" if i == 0 else str(i + 1)
        replies.append(await delta.page(cursor, books, i == len(pages) - 1))
    return replies


class TokenTests(unittest.TestCase):
    """Tokens and keys match Rust and TypeScript; only one token shape parses."""

    def test_shared_vectors(self) -> None:
        vectors = json.loads(VECTORS.read_text(encoding="utf-8"))
        for v in vectors["generations"]:
            self.assertEqual(scan_delta_generation(v["account"], v["syncToken"]), v["generation"])
        for v in vectors["keys"]:
            self.assertEqual(scan_delta_key(v["raw"].encode()), v["key"])

    def test_token_shape(self) -> None:
        generation = scan_delta_generation("a1", "")
        self.assertEqual(parse_scan_delta_token(f"hd1.{generation}"), generation)
        for token in [
            "page:2",
            "hd1.",
            "hd1.xyz",
            "hd2.00000000000000000000000000000000",
            "hd1.0000000000000000000000000000000A",
            "hd1.000000000000000000000000000000000",
        ]:
            with self.assertRaises(PluginError) as caught:
                parse_scan_delta_token(token)
            self.assertEqual(caught.exception.code, "invalid_cursor")

    def test_fingerprints_and_migrations(self) -> None:
        self.assertNotEqual(
            scan_book_fingerprint({"productId": "1", "title": "A"}),
            scan_book_fingerprint({"productId": "1", "title": "B"}),
        )
        self.assertEqual(len(scan_delta_key(b"account@example.com")), 16)
        self.assertEqual(len(scan_delta_migrations_for(SCAN_STATE_BINDING)), 1)
        self.assertEqual(scan_delta_migrations_for("OTHER"), [])

    def test_without_the_binding(self) -> None:
        async def run() -> None:
            books = [{"productId": "1", "title": "One"}]
            delta = await ScanDelta.open(None, _params("a1"))
            page = await delta.page("", books, True)
            self.assertEqual(
                page, {"books": books, "removed": [], "syncToken": "", "complete": True}
            )
            token = f"hd1.{scan_delta_generation('a1', '')}"
            with self.assertRaises(PluginError) as caught:
                await ScanDelta.open(None, _params("a1", token))
            self.assertEqual(caught.exception.code, "invalid_cursor")

        asyncio.run(run())


@unittest.skipIf(_binary() is None, "bookclerk-db-testkit not built")
class DatabaseTests(unittest.TestCase):
    """Whole passes against a served database, under every profile."""

    def setUp(self) -> None:
        os.environ.setdefault("BOOKCLERK_DB_TESTKIT", _binary() or "")

    def test_full_and_delta_passes(self) -> None:
        for profile in TEST_DATABASE_PROFILES:
            with self.subTest(profile=profile):
                asyncio.run(self._passes(profile))

    async def _passes(self, profile: str) -> None:
        kit = await create_test_database(profile=profile, migrations=scan_delta_migrations())
        db = kit.binding
        try:
            one = {"productId": "1", "title": "One"}
            two = {"productId": "2", "title": "Two"}
            three = {"productId": "3", "title": "Three"}

            full = await _pass(db, "acct", "", [[one, two], [three]])
            self.assertEqual(full[0]["books"], [one, two])
            self.assertTrue(full[1]["complete"])
            self.assertRegex(full[1]["syncToken"], r"^hd1\.[0-9a-f]{32}$")

            two_renamed = {**two, "title": "Two, revised"}
            four = {"productId": "4", "title": "Four"}
            delta = await _pass(db, "acct", full[1]["syncToken"], [[one, two_renamed], [four]])
            self.assertEqual(delta[0]["books"], [two_renamed])
            self.assertEqual(delta[1]["books"], [four])
            self.assertEqual(delta[1]["removed"], ["3"])
            self.assertFalse(delta[1]["complete"])

            again = await _pass(db, "acct", delta[1]["syncToken"], [[one, two_renamed, four]])
            self.assertEqual(again[0]["books"], [])
            self.assertEqual(again[0]["removed"], [])
            with self.assertRaises(PluginError):
                await ScanDelta.open(db, _params("acct", full[1]["syncToken"]))

            unfinished = await ScanDelta.open(db, _params("other"))
            await unfinished.page("", [one], False)
            with self.assertRaises(PluginError):
                await ScanDelta.open(
                    db, _params("other", f"hd1.{scan_delta_generation('other', '')}")
                )

            base = await _pass(db, "race", "", [[one]])
            first = await ScanDelta.open(db, _params("race", base[0]["syncToken"]))
            await first.page("", [one], False)
            await _pass(db, "race", "", [[one]])
            with self.assertRaises(PluginError) as caught:
                await first.page("2", [two], True)
            self.assertEqual(caught.exception.code, "invalid_cursor")
        finally:
            await kit.close()


if __name__ == "__main__":
    unittest.main()
