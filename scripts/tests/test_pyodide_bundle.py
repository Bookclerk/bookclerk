#!/usr/bin/env python3
"""Pyodide bundle reader: seed corpus replay and mutation fuzzing.

The workerd pin bump reads which Pyodide bundle a release wants, and its
digest, from the release's source tree (``pyodide_bundle.py``), so that file
is an untrusted-input boundary. Generated lists carry their answer by
construction: the test knows the fields it wrote and derives the pin with
its own digit and base64 checks. Mutated lists must be refused, or yield a
pin whose backport and digest a plain text search finds in the list.
"""

from __future__ import annotations

import importlib.util
import random
import sys
import unittest
import urllib.request
from contextlib import AbstractContextManager
from pathlib import Path
from types import ModuleType
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "pyodide_bundle_corpus"
CURRENT = "pyodide_0.28.2_2025-01-16_20.capnp.bin"
B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"


def _load(name: str, path: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


pb = _load("pyodide_bundle", ROOT / "scripts" / "pyodide_bundle.py")
bump = _load("bump_workerd_pin", ROOT / "scripts" / "bump-workerd-pin.py")


def run(raw: bytes, current: str = CURRENT) -> dict[str, str] | None:
    """Reads ``raw``, mapping a refusal to ``None``."""
    try:
        return pb.pyodide_bundle(raw, current)
    except pb.PyodideBundleError:
        return None


def to_integrity(digest: str) -> str:
    """Encodes a hex digest as ``sha256-<base64>``, six bits at a time."""
    bits = "".join(f"{int(c, 16):04b}" for c in digest)
    bits += "0" * (-len(bits) % 6)
    text = "".join(B64[int(bits[i:i + 6], 2)] for i in range(0, len(bits), 6))
    return "sha256-" + text + "=" * (-len(text) % 4)


def digits(text: str) -> bool:
    """Whether ``text`` is one to six ASCII digits."""
    return 1 <= len(text) <= 6 and all(c in "0123456789" for c in text)


class CorpusTests(unittest.TestCase):
    """Replays the seed corpus."""

    def test_expected_outcomes(self) -> None:
        accepted = {
            "release_20261113": ("20", "330d40e5bb3762cd54890d09122e173fca689ec420a98a1dd475215724e3df7d"),
            "release_20261214": ("22", "ad0dafa91dd0e98f845ccd6298d92b969e6cc208b9648170b596fab7bbe9c8da"),
        }
        for path in sorted(CORPUS.iterdir()):
            got = run(path.read_bytes())
            if path.name in accepted:
                backport, digest = accepted.pop(path.name)
                want = {"file": f"pyodide_0.28.2_2025-01-16_{backport}.capnp.bin", "sha256_hex": digest}
                self.assertEqual(got, want, path.name)
            else:
                self.assertIsNone(got, path.name)
        self.assertEqual(accepted, {})

    def test_the_pinned_bundle_has_a_known_name(self) -> None:
        pinned = bump._load_sync().load_pin(bump.PIN_JSON)["pyodide_bundle"]["file"]
        self.assertIsNotNone(pb.BUNDLE_FILE.fullmatch(pinned))

    def test_oversized_and_deeply_nested_lists_are_refused(self) -> None:
        good = (CORPUS / "release_20261214").read_bytes()
        self.assertIsNone(run(good + b"#" * pb.MAX_METADATA_BYTES))
        self.assertIsNone(run(b"[" * 100_000))
        self.assertIsNone(run(b"X = " + b"-" * 200_000 + b"1"))

    def test_an_unknown_current_file_is_refused(self) -> None:
        good = (CORPUS / "release_20261214").read_bytes()
        for name in ("", "bundle.bin", "../" + CURRENT, CURRENT + "\n", "pyodide_0.28.2_20.capnp.bin"):
            self.assertIsNone(run(good, name), name)


class FuzzTests(unittest.TestCase):
    """Seeded fuzzing, replayable from the seed."""

    def test_generated_lists_match_their_construction(self) -> None:
        rng = random.Random(1923)
        backports = ["0", "22", "999999", "1000000", "", "x", "2 2", "٣", "22\n", "../1"]
        outcomes = {True: 0, False: 0}
        for n in range(3000):
            entries, wanted = [], []
            for _ in range(rng.randint(0, 4)):
                version = rng.choice(["0.28.2", "0.28.2", "314.0.6", "0.28.20"])
                date = rng.choice(["2025-01-16", "2025-01-16", "2026-08-17"])
                backport = rng.choice(backports)
                digest = "".join(rng.choice("0123456789abcdef") for _ in range(rng.choice([64, 64, 64, 62, 40])))
                fields = [
                    ("pyodide_version", version), ("pyodide_date", date), ("backport", backport),
                    ("integrity", to_integrity(digest)), ("released", True), ("extra", [{"name": "scipy"}]),
                ]
                rng.shuffle(fields)
                entries.append("{" + ", ".join(f"{k!r}: {v!r}" for k, v in fields) + "}")
                if version == "0.28.2" and date == "2025-01-16":
                    wanted.append((backport, digest))
            want = None
            if len(wanted) == 1 and digits(wanted[0][0]) and len(wanted[0][1]) == 64:
                want = {
                    "file": f"pyodide_0.28.2_2025-01-16_{wanted[0][0]}.capnp.bin",
                    "sha256_hex": wanted[0][1],
                }
            raw = f"INFO = _make([{', '.join(entries)}])\n".encode()
            self.assertEqual(run(raw), want, f"iteration {n}: {raw!r}")
            outcomes[want is not None] += 1
        self.assertGreater(min(outcomes.values()), 100)

    def test_mutations_are_refused_or_stay_in_the_list(self) -> None:
        rng = random.Random(20261222)
        seeds = [path.read_bytes() for path in sorted(CORPUS.iterdir())]
        fragments = [
            b'"', b"'", b"\\", b"{", b"}", b"[", b"(", b",", b":", b"\n", b"\x00", b"\xff", b"#", b"/", b"..",
            b"0", b"9", b"=", b"sha256-", b'"backport": "7",', b"\xd9\xa3",
        ]
        accepted = 0
        for n in range(4000):
            raw = rng.choice(seeds)
            for _ in range(rng.randint(1, 3)):
                pos = rng.randint(0, len(raw))
                cut = rng.choice([0, 0, 1, 3, 20])
                raw = raw[:pos] + rng.choice([b"", *fragments]) + raw[pos + cut:]
            got = run(raw)
            if got is None:
                continue
            accepted += 1
            label = f"iteration {n}: {raw!r}"
            head, _, backport = got["file"].removesuffix(".capnp.bin").rpartition("_")
            self.assertEqual(head, "pyodide_0.28.2_2025-01-16", label)
            self.assertTrue(digits(backport), label)
            self.assertIn(backport.encode(), raw, label)
            self.assertIn(to_integrity(got["sha256_hex"]).encode(), raw, label)
        self.assertGreater(accepted, 100)


class BumpTests(unittest.TestCase):
    """The pin bump asks the release's own source tree for the bundle."""

    def answer(self, body: bytes) -> AbstractContextManager[mock.MagicMock]:
        response = mock.MagicMock()
        response.__enter__.return_value.read.side_effect = lambda limit=-1: body[:limit] if limit >= 0 else body
        return mock.patch.object(urllib.request, "urlopen", return_value=response)

    def test_the_bundle_is_read_at_the_release_tag(self) -> None:
        with self.answer((CORPUS / "release_20261214").read_bytes()) as opened:
            got = bump.release_pyodide_bundle("v1.20261214.1", {"file": CURRENT})
        self.assertEqual(got["file"], "pyodide_0.28.2_2025-01-16_22.capnp.bin")
        self.assertEqual(
            opened.call_args.args[0].full_url,
            "https://api.github.com/repos/cloudflare/workerd/contents/build/python_metadata.bzl?ref=v1.20261214.1",
        )

    def test_an_unreadable_list_stops_the_bump(self) -> None:
        with self.answer(b"INFO = []"), self.assertRaisesRegex(SystemExit, "the-pyodide-bundle"):
            bump.release_pyodide_bundle("v1.20261214.1", {"file": CURRENT})


if __name__ == "__main__":
    unittest.main()
