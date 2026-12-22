#!/usr/bin/env python3
"""Tool pin bumps: releases-listing replay, mutation fuzzing and file rewrites.

``tool-versions-bump.yml`` hands ``scripts/tool_versions.py`` a GitHub releases
listing, a registry digest and install-action's manifest for a tool CI
installs with it, so all three are untrusted-input boundaries. Every corpus
listing and every mutation of one must either be refused with
``ToolVersionsError`` or select the version an independent oracle picks; the
oracle reads the JSON by exact types and compares versions digit by digit.
Corpus files are named ``<tool>__<case>``; digests are under ``digest/`` and
install manifests under ``install_manifest/``.
"""

from __future__ import annotations

import calendar
import importlib.util
import json
import random
import sys
import unittest
from datetime import datetime, timezone
from pathlib import Path
from types import ModuleType

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "tool_versions_corpus"
DIGEST_CORPUS = CORPUS / "digest"
MANIFEST_CORPUS = CORPUS / "install_manifest"


def _load(name: str, path: Path) -> ModuleType:
    """Import a script that is not on the module path."""
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


tv = _load("tool_versions", ROOT / "scripts" / "tool_versions.py")

#: Fixed clock, pins and cooldown for replay.
NOW = datetime(2026, 10, 30, tzinfo=timezone.utc)
CURRENT = {"uv": "0.13.6", "cargo-nextest": "0.9.146", "rust": "1.99.0", "playwright": "1.65.1", "typescript": "7.0.1"}
COOLDOWN_DAYS = 7

#: Tools whose majors move by hand: the bump stays within the pinned major.
MAJORS_BY_HAND = {"typescript"}

#: Fragments mutations splice in: JSON, version and date syntax.
FRAGMENTS = [
    "{", "}", "[", "]", ",", ":", '"', "\\", "\\u0000", "null", "true", "false", "0", "9", ".", "-", "v",
    "T", "Z", "2026", "cargo-nextest-", '"draft"', '"prerelease"', '"published_at"', '"tag_name"', "٣", "é",
]


def run(tool: str, raw: bytes) -> str | None | type:
    """Selects a release, mapping a refusal to the ``ToolVersionsError`` class."""
    try:
        return tv.select_release(tv.TOOLS_BY_NAME[tool], raw, CURRENT[tool], NOW, COOLDOWN_DAYS)
    except tv.ToolVersionsError:
        return tv.ToolVersionsError


def _digits(text: str, lo: int, hi: int) -> bool:
    """Whether ``text`` is ``lo``..``hi`` ASCII digits."""
    return lo <= len(text) <= hi and all(c in "0123456789" for c in text)


def _exact(text: str) -> tuple[int, int, int] | None:
    """Oracle reading of ``<major>.<minor>.<patch>`` without leading zeros."""
    parts = text.split(".")
    if len(parts) != 3:
        return None
    for part in parts:
        if not _digits(part, 1, 9) or (len(part) > 1 and part[0] == "0"):
            return None
    return int(parts[0]), int(parts[1]), int(parts[2])


def _timestamp(text: str) -> int | None:
    """Oracle reading of ``YYYY-MM-DDTHH:MM:SSZ`` as seconds since the epoch."""
    if len(text) != 20 or text[4] != "-" or text[7] != "-" or text[10] != "T" or text[13] != ":" \
            or text[16] != ":" or text[19] != "Z":
        return None
    fields = [text[0:4], text[5:7], text[8:10], text[11:13], text[14:16], text[17:19]]
    if not all(_digits(f, len(f), len(f)) for f in fields):
        return None
    year, month, day, hour, minute, second = (int(f) for f in fields)
    if not (1 <= year and 1 <= month <= 12 and hour <= 23 and minute <= 59 and second <= 59):
        return None
    days_in_month = [31, 29 if calendar.isleap(year) else 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    if not 1 <= day <= days_in_month[month - 1]:
        return None
    return calendar.timegm((year, month, day, hour, minute, second))


def expected(tool: str, raw: bytes) -> str | None | type:
    """Independent oracle: the version to bump to, ``None``, or a refusal."""
    prefix = tv.TOOLS_BY_NAME[tool].tag_prefix
    if len(raw) > tv.MAX_RELEASES_BYTES:
        return tv.ToolVersionsError
    try:
        listing = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return tv.ToolVersionsError
    if type(listing) is not list:
        return tv.ToolVersionsError
    cutoff = calendar.timegm(NOW.timetuple()) - COOLDOWN_DAYS * 86400
    best: tuple[int, int, int] | None = None
    best_text = None
    for release in listing:
        if type(release) is not dict:
            return tv.ToolVersionsError
        tag = release.get("tag_name")
        if type(tag) is not str or tag[: len(prefix)] != prefix:
            continue
        version = _exact(tag[len(prefix):])
        if version is None:
            continue
        if release.get("draft") is not False or release.get("prerelease") is not False:
            continue
        published = release.get("published_at")
        stamp = _timestamp(published) if type(published) is str else None
        if stamp is None:
            return tv.ToolVersionsError
        if stamp > cutoff:
            continue
        if tool in MAJORS_BY_HAND and version[0] != _exact(CURRENT[tool])[0]:
            continue
        if best is None or version > best:
            best, best_text = version, tag[len(prefix):]
    if best is None or best <= _exact(CURRENT[tool]):
        return None
    return best_text


def corpus() -> list[tuple[str, str, bytes]]:
    """Returns ``(name, tool, bytes)`` for each corpus file."""
    return [(p.name, p.name.split("__", 1)[0], p.read_bytes()) for p in sorted(CORPUS.iterdir()) if p.is_file()]


class CorpusTests(unittest.TestCase):
    """Replays the seed corpus."""

    def test_corpus_matches_oracle(self) -> None:
        for name, tool, raw in corpus():
            with self.subTest(case=name):
                self.assertEqual(run(tool, raw), expected(tool, raw))

    def test_expected_outcomes(self) -> None:
        outcomes = {
            "uv__typical": "0.13.7",
            "uv__only_newer_than_cooldown": None,
            "uv__prerelease_and_draft": "0.13.7",
            "uv__unsorted": "0.13.10",
            "uv__odd_tags": None,
            "uv__bad_published_at": tv.ToolVersionsError,
            "uv__impossible_date": tv.ToolVersionsError,
            "uv__not_a_list": tv.ToolVersionsError,
            "uv__item_not_object": tv.ToolVersionsError,
            "uv__invalid_utf8": tv.ToolVersionsError,
            "uv__truncated": tv.ToolVersionsError,
            "uv__missing_flags": None,
            "uv__downgrade_only": None,
            "cargo-nextest__typical": "0.9.147",
            "cargo-nextest__prefix_only": None,
            # 1.100.0 is inside the cooldown, so the newest eligible is 1.99.1.
            "rust__typical": "1.99.1",
            # v1.66.0 is inside the cooldown; the unprefixed 1.65.3 tag and the beta don't count.
            "playwright__typical": "1.65.2",
            # 7.0.3 is inside the cooldown, 8.0.0 is a new major (moved by hand),
            # and the beta and the unprefixed tag don't count.
            "typescript__typical": "7.0.2",
        }
        for name, tool, raw in corpus():
            if name in outcomes:
                with self.subTest(case=name):
                    self.assertEqual(run(tool, raw), outcomes[name])

    def test_majors_by_hand_match_the_script(self) -> None:
        self.assertEqual(MAJORS_BY_HAND, {t.name for t in tv.TOOLS if not t.bump_majors})

    def test_oversized_listing_is_refused(self) -> None:
        self.assertIs(run("uv", b"[" + b" " * tv.MAX_RELEASES_BYTES + b"]"), tv.ToolVersionsError)


class MutationFuzzTests(unittest.TestCase):
    """Seeded mutation fuzzing over the corpus, replayable from the seed."""

    ITERATIONS = 3000

    def mutate(self, rng: random.Random, text: str) -> bytes:
        for _ in range(rng.randint(1, 4)):
            pos = rng.randint(0, len(text))
            op = rng.random()
            if op < 0.5:
                text = text[:pos] + rng.choice(FRAGMENTS) + text[pos:]
            elif op < 0.75:
                text = text[:pos] + text[pos + rng.randint(1, 4):]
            else:
                text = text[:pos] + chr(rng.randint(0, 0x2FF)) + text[pos:]
        raw = text.encode("utf-8", "surrogatepass")
        if rng.random() < 0.05 and raw:
            cut = rng.randint(0, len(raw) - 1)
            raw = raw[:cut] + bytes([rng.randint(0x80, 0xFF)]) + raw[cut + 1:]
        return raw

    def test_mutations_match_oracle(self) -> None:
        seeds = [(tool, raw.decode("utf-8", "replace")) for _, tool, raw in corpus()]
        rng = random.Random(20261030)
        for n in range(self.ITERATIONS):
            tool, text = rng.choice(seeds)
            raw = self.mutate(rng, text)
            got = run(tool, raw)
            self.assertEqual(got, expected(tool, raw), f"iteration {n}: {raw!r}")
            if isinstance(got, str):
                self.assertRegex(got, r"\A[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}\Z")

    def test_generated_listings_match_oracle(self) -> None:
        rng = random.Random(1030)
        tags = ["0.13.7", "0.13.6", "1.0.0", "01.0.0", "0.13", "v0.13.7", "cargo-nextest-0.9.150", "v1.66.0", "v", "",
                None, 7]
        dates = ["2026-10-01T00:00:00Z", "2026-10-29T00:00:00Z", "2026-13-01T00:00:00Z", "2026-02-29T00:00:00Z",
                 "2024-02-29T00:00:00Z", "", None, 0]
        flags = [False, True, None, 0, "false"]
        for n in range(self.ITERATIONS):
            listing = []
            for _ in range(rng.randint(0, 4)):
                release = {}
                for key, values in (("tag_name", tags), ("published_at", dates), ("draft", flags),
                                    ("prerelease", flags)):
                    if rng.random() < 0.9:
                        release[key] = rng.choice(values)
                listing.append(release)
            tool = rng.choice(["uv", "cargo-nextest", "rust", "playwright", "typescript"])
            raw = json.dumps(listing).encode()
            self.assertEqual(run(tool, raw), expected(tool, raw), f"generated {n}: {raw!r}")


HEX = "0123456789abcdef"


def run_digest(raw: bytes) -> str | type:
    """Reads a digest, mapping a refusal to the ``ToolVersionsError`` class."""
    try:
        return tv.parse_digest(raw)
    except tv.ToolVersionsError:
        return tv.ToolVersionsError


def expected_digest(raw: bytes) -> str | type:
    """Independent oracle for ``parse_digest``, byte by byte."""
    if len(raw) > 256:
        return tv.ToolVersionsError
    if raw[-1:] == b"\n":
        raw = raw[:-1]
    if len(raw) != 71 or raw[:7] != b"sha256:":
        return tv.ToolVersionsError
    for byte in raw[7:]:
        if chr(byte) not in HEX:
            return tv.ToolVersionsError
    return raw.decode("ascii")


def digest_corpus() -> list[tuple[str, bytes]]:
    """Returns ``(name, bytes)`` for each digest corpus file."""
    return [(p.name, p.read_bytes()) for p in sorted(DIGEST_CORPUS.iterdir()) if p.is_file()]


class DigestTests(unittest.TestCase):
    """Replays and mutation-fuzzes the image digest reader."""

    def test_corpus_matches_oracle(self) -> None:
        accepted = {"typical_newline", "no_newline"}
        for name, raw in digest_corpus():
            with self.subTest(case=name):
                got = run_digest(raw)
                self.assertEqual(got, expected_digest(raw))
                self.assertEqual(isinstance(got, str), name in accepted)

    def test_oversized_digest_is_refused(self) -> None:
        self.assertIs(run_digest(b"sha256:" + b"a" * 64 + b"\n" * tv.MAX_DIGEST_BYTES), tv.ToolVersionsError)

    def test_mutations_match_oracle(self) -> None:
        seeds = [raw for _, raw in digest_corpus()]
        rng = random.Random(20261031)
        for n in range(MutationFuzzTests.ITERATIONS):
            raw = bytearray(rng.choice(seeds))
            for _ in range(rng.randint(1, 3)):
                pos = rng.randint(0, len(raw))
                op = rng.random()
                if op < 0.4:
                    raw[pos:pos] = bytes([rng.choice(b"0af9AFgz:\n\r \x00\xc3\xa9")])
                elif op < 0.7:
                    del raw[pos:pos + 1]
                else:
                    raw[pos:pos + 1] = bytes([rng.randint(0, 0xFF)])
            got = run_digest(bytes(raw))
            self.assertEqual(got, expected_digest(bytes(raw)), f"iteration {n}: {bytes(raw)!r}")


def run_manifest(raw: bytes) -> frozenset[str] | type:
    """Reads an install manifest, mapping a refusal to the ``ToolVersionsError`` class."""
    try:
        return tv.parse_install_manifest(raw)
    except tv.ToolVersionsError:
        return tv.ToolVersionsError


#: The CI platforms, as the oracle spells them: each needs one of its keys.
ORACLE_PLATFORMS = [["x86_64_linux_gnu"], ["x86_64_windows"], ["x86_64_macos", "aarch64_macos"]]


def expected_manifest(raw: bytes) -> frozenset[str] | type:
    """Independent oracle for ``parse_install_manifest``, by exact JSON types and hash characters."""
    if len(raw) > tv.MAX_MANIFEST_BYTES:
        return tv.ToolVersionsError
    try:
        manifest = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return tv.ToolVersionsError
    if type(manifest) is not dict:
        return tv.ToolVersionsError
    found = set()
    for key, entry in manifest.items():
        if _exact(key) is None:
            continue
        if type(entry) is not dict:
            return tv.ToolVersionsError
        ok = True
        for group in ORACLE_PLATFORMS:
            served = False
            for platform in group:
                if platform not in entry:
                    continue
                download = entry[platform]
                if type(download) is not dict:
                    return tv.ToolVersionsError
                digest = download.get("hash")
                if type(digest) is str and len(digest) == 64 and all(c in HEX for c in digest):
                    served = True
            ok = ok and served
        if ok:
            found.add(key)
    return frozenset(found)


def manifest_corpus() -> list[tuple[str, bytes]]:
    """Returns ``(name, bytes)`` for each install manifest corpus file."""
    return [(p.name, p.read_bytes()) for p in sorted(MANIFEST_CORPUS.iterdir()) if p.is_file()]


class InstallManifestTests(unittest.TestCase):
    """Replays and mutation-fuzzes the install-action manifest reader, and its use in ``select_release``."""

    #: What each seed must read as: the installable versions, or a refusal.
    OUTCOMES = {
        "typical": {"0.9.146", "0.9.147"},
        "missing_windows": {"0.9.146"},
        "macos_arm_only": {"0.9.146", "0.9.147"},
        "musl_only_linux": {"0.9.146"},
        "bad_hash": {"0.9.146"},
        "hash_not_string": {"0.9.146"},
        "entry_not_object": tv.ToolVersionsError,
        "platform_not_object": tv.ToolVersionsError,
        # Found by the generated manifests: a malformed second macOS entry
        # was not read once the first served the group.
        "regression_second_macos_not_object": tv.ToolVersionsError,
        "odd_keys": {"0.9.146"},
        "not_an_object": tv.ToolVersionsError,
        "empty_object": set(),
        "empty": tv.ToolVersionsError,
        "invalid_utf8": tv.ToolVersionsError,
        "truncated": tv.ToolVersionsError,
    }

    def test_corpus_matches_oracle(self) -> None:
        seen = set()
        for name, raw in manifest_corpus():
            with self.subTest(case=name):
                got = run_manifest(raw)
                self.assertEqual(got, expected_manifest(raw))
                want = self.OUTCOMES[name]
                self.assertEqual(got, want if want is tv.ToolVersionsError else frozenset(want))
                seen.add(name)
        self.assertEqual(seen, set(self.OUTCOMES))

    def test_oversized_manifest_is_refused(self) -> None:
        self.assertIs(run_manifest(b" " * (tv.MAX_MANIFEST_BYTES + 1)), tv.ToolVersionsError)

    def test_mutations_match_oracle(self) -> None:
        seeds = [raw.decode("utf-8", "replace") for _, raw in manifest_corpus()]
        rng = random.Random(20261222)
        fuzz = MutationFuzzTests()
        for n in range(MutationFuzzTests.ITERATIONS):
            raw = fuzz.mutate(rng, rng.choice(seeds))
            got = run_manifest(raw)
            self.assertEqual(got, expected_manifest(raw), f"iteration {n}: {raw!r}")

    def test_generated_manifests_match_oracle(self) -> None:
        rng = random.Random(1222)
        keys = ["0.9.147", "0.9.146", "0.9", "latest", "01.9.147", "0.9.147 ", "template"]
        platforms = ["x86_64_linux_gnu", "x86_64_linux_musl", "x86_64_windows", "x86_64_macos", "aarch64_macos", "etag"]
        hashes = ["a" * 64, "A" * 64, "a" * 63, "g" * 64, "", None, 7]
        for n in range(MutationFuzzTests.ITERATIONS):
            manifest: dict[str, object] = {}
            for _ in range(rng.randint(0, 3)):
                entry: dict[str, object] = {}
                for platform in rng.sample(platforms, rng.randint(0, len(platforms))):
                    entry[platform] = {"hash": rng.choice(hashes)} if rng.random() < 0.95 else "x"
                manifest[rng.choice(keys)] = entry if rng.random() < 0.95 else []
            raw = json.dumps(manifest).encode()
            self.assertEqual(run_manifest(raw), expected_manifest(raw), f"generated {n}: {raw!r}")

    def test_select_takes_only_installable_versions(self) -> None:
        nextest = tv.TOOLS_BY_NAME["cargo-nextest"]
        listing = (CORPUS / "cargo-nextest__typical").read_bytes()
        pick = lambda allowed: tv.select_release(nextest, listing, CURRENT["cargo-nextest"], NOW, COOLDOWN_DAYS, allowed)
        self.assertEqual(pick(None), "0.9.147")
        self.assertEqual(pick(frozenset({"0.9.146", "0.9.147"})), "0.9.147")
        self.assertIsNone(pick(frozenset({"0.9.146"})))
        self.assertIsNone(pick(frozenset()))
        installable = tv.parse_install_manifest((MANIFEST_CORPUS / "missing_windows").read_bytes())
        self.assertIsNone(pick(installable))


class InstallActionCommitTests(unittest.TestCase):
    """Finding the install-action commit the workflows pin."""

    SHA = "796b71f44efba433c90f3fb578eeb2fc2e0c364c"

    def test_one_commit(self) -> None:
        texts = [f"      - uses: taiki-e/install-action@{self.SHA} # v2.91.2\n", f"uses: taiki-e/install-action@{self.SHA}\n", "x"]
        self.assertEqual(tv.install_action_commit(texts), self.SHA)

    def test_refusals(self) -> None:
        for texts in ([], ["uses: actions/checkout@" + self.SHA], ["uses: taiki-e/install-action@v2"],
                      ["uses: taiki-e/install-action@" + self.SHA.upper()],
                      ["uses: taiki-e/install-action@" + self.SHA, "uses: taiki-e/install-action@" + "0" * 40]):
            with self.subTest(texts=texts), self.assertRaises(tv.ToolVersionsError):
                tv.install_action_commit(texts)

    def test_repository_pins_one_commit(self) -> None:
        workflows = [p.read_text(encoding="utf-8") for p in sorted((ROOT / ".github" / "workflows").glob("*.yml"))]
        self.assertRegex(tv.install_action_commit(workflows), r"\A[0-9a-f]{40}\Z")

    def test_only_nextest_has_a_manifest(self) -> None:
        self.assertEqual({t.name for t in tv.TOOLS if t.install_manifest}, {"cargo-nextest"})


class CommandTests(unittest.TestCase):
    """Command-line refusals that need no network."""

    def test_apply_refuses_hand_bumped_tools(self) -> None:
        self.assertEqual(tv.main(["apply", "nodejs", "27"]), 1)

    def test_image_ref_refuses_bad_versions(self) -> None:
        for version in ("1.65", "1.65.1-noble", "1.65.1@sha256:x", "../1.65.1"):
            with self.subTest(version=version):
                self.assertEqual(tv.main(["image-ref", "playwright", version]), 1)

    def test_select_requires_the_install_manifest_exactly_where_ci_uses_one(self) -> None:
        listing = str(CORPUS / "cargo-nextest__typical")
        manifest = str(MANIFEST_CORPUS / "typical")
        self.assertEqual(tv.main(["select", "cargo-nextest", "--releases", listing]), 1)
        self.assertEqual(tv.main(["select", "uv", "--releases", str(CORPUS / "uv__typical"), "--installable", manifest]), 1)
        self.assertEqual(tv.main(["select", "cargo-nextest", "--releases", listing, "--installable",
                                  str(MANIFEST_CORPUS / "not_an_object")]), 1)

    def test_install_manifest_paths(self) -> None:
        self.assertEqual(tv.main(["install-manifest", "uv"]), 0)
        self.assertEqual(tv.main(["install-manifest", "cargo-nextest"]), 0)

    def test_image_refs(self) -> None:
        self.assertEqual(tv.TOOLS_BY_NAME["playwright"].image_ref("1.66.0"), "mcr.microsoft.com/playwright:v1.66.0-noble")
        self.assertEqual(tv.TOOLS_BY_NAME["uv"].image_ref("0.13.7"), "ghcr.io/astral-sh/uv:0.13.7")
        self.assertIsNone(tv.TOOLS_BY_NAME["rust"].image_ref("1.100.0"))


class PinFileTests(unittest.TestCase):
    """``.tool-versions`` parsing, rendering and Dockerfile rewrites."""

    def test_round_trip(self) -> None:
        text = "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n"
        self.assertEqual(tv.render_pins(tv.parse_pins(text)), text)

    def test_refusals(self) -> None:
        for text in (
            "uv 0.13.6\nnodejs 26\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n",  # nodejs must come first
            "# pins\nnodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n",
            "nodejs 26\nuv 0.13.6\n",
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\n",  # rust missing
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust stable\nplaywright 1.65.1\ntypescript 7.0.2\n",
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100\nplaywright 1.65.1\ntypescript 7.0.2\n",
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\npython 3.12\n",
            "nodejs 26\nuv  0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n",
            "nodejs 26\nuv 0.13\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n",
            "nodejs 26.1\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n",
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\n",  # playwright missing
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright v1.65.1\n",
            "nodejs 26\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\n",  # typescript missing
            "nodejs 26\nuv 0.13.6\nuv 0.13.6\ncargo-nextest 0.9.146\nrust 1.100.0\nplaywright 1.65.1\ntypescript 7.0.2\n",
        ):
            with self.subTest(text=text), self.assertRaises(tv.ToolVersionsError):
                tv.parse_pins(text)

    def test_rewrite_image(self) -> None:
        old = "sha256:" + "a" * 64
        new = "sha256:" + "b" * 64
        text = (
            f"FROM ghcr.io/astral-sh/uv:0.13.6@{old} AS uv\n"
            f"FROM --platform=$BUILDPLATFORM ghcr.io/astral-sh/uv:0.13.6@{old}\n"
            f"FROM ghcr.io/astral-sh/uvx:0.13.6@{old}\n"
            "# FROM ghcr.io/astral-sh/uv:0.13.6\n"
        )
        self.assertEqual(
            tv.rewrite_image(text, "ghcr.io/astral-sh/uv", "0.13.7", new),
            f"FROM ghcr.io/astral-sh/uv:0.13.7@{new} AS uv\n"
            f"FROM --platform=$BUILDPLATFORM ghcr.io/astral-sh/uv:0.13.7@{new}\n"
            f"FROM ghcr.io/astral-sh/uvx:0.13.6@{old}\n"
            "# FROM ghcr.io/astral-sh/uv:0.13.6\n",
        )

    def test_rewrite_workflow_image(self) -> None:
        old = "sha256:" + "a" * 64
        new = "sha256:" + "b" * 64
        text = (
            "    container:\n"
            f"      image: mcr.microsoft.com/playwright:v1.65.1-noble@{old}\n"
            f"      image: mcr.microsoft.com/playwright-dotnet:v1.65.1-noble@{old}\n"
            "      image: mcr.microsoft.com/playwright:v1.65.1-noble\n"
            f"      # image: mcr.microsoft.com/playwright:v1.65.1-noble@{old}\n"
        )
        self.assertEqual(
            tv.rewrite_workflow_image(text, "mcr.microsoft.com/playwright", "v1.66.0-noble", new),
            "    container:\n"
            f"      image: mcr.microsoft.com/playwright:v1.66.0-noble@{new}\n"
            f"      image: mcr.microsoft.com/playwright-dotnet:v1.65.1-noble@{old}\n"
            "      image: mcr.microsoft.com/playwright:v1.65.1-noble\n"
            f"      # image: mcr.microsoft.com/playwright:v1.65.1-noble@{old}\n",
        )

    def test_rewrite_npm_pins(self) -> None:
        packages = ("@playwright/test", "playwright-core")
        text = (
            '{\n  "devDependencies": {\n    "@axe-core/playwright": "4.14.0",\n    "@playwright/test": "1.65.1"\n  },\n'
            '  "overrides": {\n    "playwright-core": "1.65.1",\n    "my-playwright-core": "1.65.1"\n  }\n}\n'
        )
        self.assertEqual(
            tv.rewrite_npm_pins(text, packages, "1.66.0"),
            '{\n  "devDependencies": {\n    "@axe-core/playwright": "4.14.0",\n    "@playwright/test": "1.66.0"\n  },\n'
            '  "overrides": {\n    "playwright-core": "1.66.0",\n    "my-playwright-core": "1.65.1"\n  }\n}\n',
        )
        for bad in (
            '{"devDependencies": {"@playwright/test": "^1.65.1"}, "overrides": {"playwright-core": "1.65.1"}}',
            '{"devDependencies": {"@playwright/test": "1.65.1"}}',
        ):
            with self.subTest(text=bad), self.assertRaises(tv.ToolVersionsError):
                tv.rewrite_npm_pins(bad, packages, "1.66.0")

    def test_rewrite_toolchain_channel(self) -> None:
        text = '# pinned\n[toolchain]\nchannel = "1.99.1"\ncomponents = ["rustfmt", "clippy"]\n'
        self.assertEqual(tv.toolchain_channel(text), "1.99.1")
        self.assertEqual(
            tv.rewrite_toolchain_channel(text, "1.100.0"),
            '# pinned\n[toolchain]\nchannel = "1.100.0"\ncomponents = ["rustfmt", "clippy"]\n',
        )
        for bad in (
            "[toolchain]\n",
            '[toolchain]\nchannel = "1.99.1"\nchannel = "1.99.0"\n',
            '[toolchain]\n  channel = "1.99.1"\n',
        ):
            with self.subTest(text=bad), self.assertRaises(tv.ToolVersionsError):
                tv.rewrite_toolchain_channel(bad, "1.100.0")

    def test_digest_and_version_refusals(self) -> None:
        for digest in ("sha256:" + "A" * 64, "sha256:" + "a" * 63, "sha512:" + "a" * 64, "sha256:" + "a" * 64 + "\n"):
            with self.subTest(digest=digest):
                self.assertIsNone(tv.DIGEST.fullmatch(digest))
        for version in ("0.13.7\n", "0.13.7 ", "v0.13.7", "0.13.07", "0.13.7;rm"):
            with self.subTest(version=version):
                self.assertIsNone(tv.EXACT_VERSION.fullmatch(version))


if __name__ == "__main__":
    unittest.main()
