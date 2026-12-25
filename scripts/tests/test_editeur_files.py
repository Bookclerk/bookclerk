#!/usr/bin/env python3
"""EDItEUR file check: seed corpus replay, mutation fuzzing and the bundle.

``editeur_files.py`` reads links from a web page and downloads what they name,
so the page is an untrusted-input boundary. Every corpus page and every
mutation of one must either be refused with ``EditeurError`` or yield the two
links the oracle picks; the oracle takes names apart by hand instead of using
the script's expressions.
"""

from __future__ import annotations

import hashlib
import http.client
import importlib.util
import io
import json
import random
import re
import sys
import tempfile
import unittest
import urllib.response
from email.message import Message
from html import unescape
from pathlib import Path
from unittest import mock
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "editeur_files_corpus"
PAGE = "https://www.editeur.org/151/Thema/"


def _load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


ef = _load("editeur_files", ROOT / "scripts" / "editeur_files.py")

#: Hrefs the generated pages mix, good and bad.
HREFS = [
    "/files/Thema/1.7/en/20261020_Thema_v1.7_en.json",
    "/files/Thema/1.10/en/20271020_Thema_v1.10_en.json",
    "/files/Thema/1.9/en/20281020_Thema_v1.9_en.json",
    "/files/Thema/1.9/fr/20281020_Thema_v1.9_fr.json",
    "/files/Thema/1.7/en/2026102_Thema_v1.7_en.json",
    "/files/Thema/1.7/en/20261020_Thema_v1.7_en.xlsx",
    "/files/Thema/x/en/20261020_Thema_v1.7_en.json",
    "/files/Thema/٣.7/en/20261020_Thema_v1.7_en.json",
    "/files/Thema/BISAC 2025 to Thema 1.6 Mapping_Public.xlsx",
    "/files/Thema/1.6/20260105_BISAC 2025 to Thema 1.6 Mapping.xlsx",
    "/files/Thema/20251101_Public_BISAC 2025 to Thema 1.6 Mapping.xlsx",
    "/files/Thema/BISAC%202025%20to%20Thema%201.6%20Mapping.xlsx",
    "/files/Thema/1.10/20270401_BISAC 2026 to Thema 1.10 Mapping.xlsx",
    "/files/Thema/20220706_Public_BISAC 2021 to Thema 1.5 Mapping.xlsx",
    "/files/Thema/1.6/20250623_BISAC 2024 to Thema 1.6 Mapping Instructions.pdf",
    "/files/Thema/BISAC 2025 to Thema 1.6 Mapping`.xlsx",
    "/files/Thema/1.6/../BISAC 2030 to Thema 1.6 Mapping.xlsx",
    "http://www.editeur.org/files/Thema/2.0/en/20300101_Thema_v2.0_en.json",
    "https://www.editeur.org.example/files/Thema/2.0/en/20300101_Thema_v2.0_en.json",
    "#Mappings",
    "",
]


def number(text: str, longest: int) -> int | None:
    """Reads one to ``longest`` ASCII digits."""
    if 1 <= len(text) <= longest and all(c in "0123456789" for c in text):
        return int(text)
    return None


def dotted(text: str) -> tuple[int, int] | None:
    """Reads a ``major.minor`` version."""
    parts = [number(part, 3) for part in text.split(".")]
    if len(parts) != 2 or parts[0] is None or parts[1] is None:
        return None
    return parts[0], parts[1]


def dated(text: str) -> bool:
    """Tells whether text is eight digits."""
    return len(text) == 8 and number(text, 8) is not None


def oracle_rank(path: str) -> tuple[str, tuple[object, ...]] | None:
    """Independent reading of one path: its kind and how new it is."""
    parts = path.split("/")
    if parts[:3] != ["", "files", "Thema"]:
        return None
    rest = parts[3:]
    if len(rest) == 3 and rest[1] == "en":
        version = dotted(rest[0])
        date, _, name = rest[2].partition("_")
        middle = name.removeprefix("Thema_v").removesuffix("_en.json")
        numbers = [number(part, 3) for part in middle.split(".")]
        shaped = name == f"Thema_v{middle}_en.json" and 2 <= len(numbers) <= 3 and None not in numbers
        if version and dated(date) and shaped:
            return "scheme", (version, date)
        return None
    if len(rest) == 2 and dotted(rest[0]) is None or not 1 <= len(rest) <= 2:
        return None
    name = rest[-1]
    words, date = name, 0
    if words[8:9] == "_" and dated(words[:8]):
        words, date = words[9:], 1 + int(words[:8])
    split = words.removeprefix("Public_").split(" ")
    if len(split) != 6 or [split[0], split[2], split[3]] != ["BISAC", "to", "Thema"]:
        return None
    year = number(split[1], 4) if len(split[1]) == 4 else None
    version = dotted(split[4])
    if year is None or version is None or split[5] not in ("Mapping.xlsx", "Mapping_Public.xlsx"):
        return None
    return "mapping", (year, version, date, name)


def expected(hrefs: list[str]) -> list[str] | None:
    """Independent oracle: the names of the two newest files, or ``None``."""
    best: dict[str, tuple[tuple[object, ...], str]] = {}
    for href in hrefs:
        if href.startswith("https://www.editeur.org/"):
            href = href.removeprefix("https://www.editeur.org")
        if not href.startswith("/") or href.startswith("//") or ".." in href:
            continue
        path = unquote(href)
        found = oracle_rank(path)
        if found and (found[0] not in best or found[1] > best[found[0]][0]):
            best[found[0]] = (found[1], path.rsplit("/", 1)[1])
    if len(best) != 2:
        return None
    return [best["scheme"][1], best["mapping"][1]]


def run(raw: bytes) -> list | None:
    """Reads a page, mapping a refusal to ``None``."""
    try:
        return list(ef.newest_links(raw, PAGE))
    except ef.EditeurError:
        return None


def assert_safe(case: unittest.TestCase, raw: bytes, label: str) -> list | None:
    """Checks that whatever is returned can be fetched, written and reported."""
    links = run(raw)
    for link in links or []:
        case.assertRegex(link.url, r"\Ahttps://www\.editeur\.org/files/Thema/[A-Za-z0-9._/%-]+\Z", label)
        case.assertRegex(link.name, r"\A[A-Za-z0-9._ ]+\.(json|xlsx)\Z", label)
        case.assertNotIn("..", unquote(link.url), label)
        case.assertTrue(unquote(link.url).endswith("/" + link.name), label)
    return links


class CorpusTests(unittest.TestCase):
    """Replays the seed corpus."""

    def names(self, file: str) -> list[str] | None:
        links = assert_safe(self, (CORPUS / file).read_bytes(), file)
        return None if links is None else [link.name for link in links]

    def test_corpus_matches_oracle(self) -> None:
        for path in sorted(CORPUS.glob("*.html")):
            if path.name in ("commented_out.html", "invalid_utf8.html"):
                continue
            hrefs = [unescape(h) for h in re.findall(r'href="([^"]*)"', path.read_text(encoding="utf-8"))]
            self.assertEqual(self.names(path.name), expected(hrefs), path.name)

    def test_expected_outcomes(self) -> None:
        scheme = "20261020_Thema_v1.7_en.json"
        mapping = "BISAC 2025 to Thema 1.6 Mapping_Public.xlsx"
        for page in ("current_page.html", "other_host.html", "plain_http.html", "path_tricks.html", "unclosed.html"):
            self.assertEqual(self.names(page), [scheme, mapping], page)
        self.assertEqual(self.names("newer_version.html"), ["20271020_Thema_v1.10_en.json", mapping])
        self.assertEqual(
            self.names("newer_mapping.html"), [scheme, "20270401_BISAC 2026 to Thema 1.7 Mapping.xlsx"]
        )
        self.assertEqual(
            self.names("reissued_mapping.html"), [scheme, "20260105_BISAC 2025 to Thema 1.6 Mapping.xlsx"]
        )
        for page in ("no_mapping.html", "no_scheme.html", "empty", "invalid_utf8.html", "commented_out.html"):
            self.assertIsNone(self.names(page), page)

    def test_oversized_page_is_refused(self) -> None:
        page = (CORPUS / "current_page.html").read_bytes()
        self.assertIsNone(run(page + b" " * ef.MAX_PAGE_BYTES))


class FuzzTests(unittest.TestCase):
    """Seeded fuzzing, replayable from the seed."""

    def test_generated_pages_match_oracle(self) -> None:
        rng = random.Random(2092)
        for n in range(4000):
            hrefs = rng.choices(HREFS, k=rng.randint(0, 8))
            if hrefs and rng.random() < 0.5:
                at = rng.randrange(len(hrefs))
                cut = rng.randint(0, len(hrefs[at]))
                hrefs[at] = hrefs[at][:cut] + rng.choice(["0", "9", "x", ".", "_", "/", "é"]) + hrefs[at][cut:]
            page = "".join(f'<a class="x" href="{href}">file</a>' for href in hrefs).encode()
            links = assert_safe(self, page, f"generated {n}: {hrefs!r}")
            names = None if links is None else [link.name for link in links]
            self.assertEqual(names, expected(hrefs), f"generated {n}: {hrefs!r}")

    def test_mutated_pages_are_safe(self) -> None:
        rng = random.Random(20261224)
        seeds = [path.read_bytes() for path in sorted(CORPUS.iterdir())]
        for n in range(2000):
            raw = bytearray(rng.choice(seeds))
            for _ in range(rng.randint(1, 6)):
                at = rng.randint(0, len(raw))
                if rng.random() < 0.6:
                    raw[at:at] = rng.choice([b"<", b">", b'"', b"&#x2f;", b"%2f", b"..", b"\x00", b"\xff", b"<!--", b"//"])
                else:
                    del raw[at : at + rng.randint(1, 8)]
            assert_safe(self, bytes(raw), f"mutation {n}")


class CompareTests(unittest.TestCase):
    """What the check reports, and the command around it."""

    LINKS = (
        ef.Link("a_en.json", "https://www.editeur.org/files/Thema/a_en.json"),
        ef.Link("b.xlsx", "https://www.editeur.org/files/Thema/b.xlsx"),
    )

    def bundled(self) -> list[dict[str, str]]:
        digest = hashlib.sha256(b"body").hexdigest()
        return [{"name": link.name, "url": link.url, "sha256": digest} for link in self.LINKS]

    def test_differences(self) -> None:
        published = [(link, b"body") for link in self.LINKS]
        self.assertEqual(ef.compare(self.bundled(), published), [])
        changed = ef.compare(self.bundled(), [(self.LINKS[0], b"other"), published[1]])
        self.assertEqual(len(changed), 1)
        self.assertIn("has changed under the same name", changed[0])
        old = self.bundled()
        old[1]["url"] += "x"
        self.assertIn("is replaced by", ef.compare(old, published)[0])

    def test_exit_codes_and_update(self) -> None:
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(ef, "BUNDLE", Path(folder)):
            bundle, report = Path(folder), Path(folder) / "out" / "report.md"
            sources = {"page": PAGE, "files": self.bundled()}
            (bundle / "sources.json").write_text(json.dumps(sources), encoding="utf-8")
            (bundle / "a_en.json").write_bytes(b"body")
            bodies = {PAGE: b"", self.LINKS[0].url: b"new", self.LINKS[1].url: b"body"}
            with (
                mock.patch.object(ef, "fetch", lambda url, _limit: bodies[url]),
                mock.patch.object(ef, "newest_links", lambda _raw, _base: self.LINKS),
                mock.patch("builtins.print"),
            ):
                self.assertEqual(ef.main(["--report", str(report)]), 2)
                self.assertIn("a_en.json", report.read_text(encoding="utf-8"))
                self.assertEqual(ef.main(["--update"]), 0)
                self.assertEqual((bundle / "a_en.json").read_bytes(), b"new")
                self.assertEqual(ef.main([]), 0)
            with mock.patch.object(ef, "fetch", side_effect=OSError("down")), mock.patch("builtins.print"):
                self.assertEqual(ef.main([]), 1)

    def test_a_failed_update_keeps_the_old_files(self) -> None:
        old = {"old_en.json": b"scheme", "old.xlsx": b"mapping", "sources.json": b"{}"}

        def files(bundle: Path) -> dict[str, bytes]:
            return {path.name: path.read_bytes() for path in bundle.iterdir()}

        with tempfile.TemporaryDirectory() as folder:
            bundle = Path(folder) / "editeur"
            bundle.mkdir()
            for name, body in old.items():
                (bundle / name).write_bytes(body)
            published = [(link, b"new") for link in self.LINKS]
            write = Path.write_bytes

            def full_disk(path: Path, body: bytes) -> int:
                if path.name == "b.xlsx":
                    raise OSError("disk full")
                return write(path, body)

            with mock.patch.object(ef, "BUNDLE", bundle):
                with mock.patch.object(Path, "write_bytes", full_disk), self.assertRaises(OSError):
                    ef.update({}, published)
                self.assertEqual(files(bundle), old)
                ef.update({}, published)
            self.assertEqual(set(files(bundle)), {"a_en.json", "b.xlsx", "sources.json"})
            self.assertEqual([path.name for path in Path(folder).iterdir()], ["editeur"])


class FetchTests(unittest.TestCase):
    """What a download may answer."""

    def fetch(self, body: bytes, length: str | None) -> bytes:
        """Fetches a file whose server sends ``body`` and announces ``length``."""
        headers = Message()
        if length is not None:
            headers["Content-Length"] = length
        response = urllib.response.addinfourl(io.BytesIO(body), headers, PAGE, 200)
        opener = mock.Mock(open=lambda _request, timeout: response)
        with mock.patch.object(ef.urllib.request, "build_opener", lambda _handler: opener):
            return ef.fetch(PAGE, 8)

    def test_only_whole_answers_within_the_limit(self) -> None:
        self.assertEqual(self.fetch(b"12345678", "8"), b"12345678")
        self.assertEqual(self.fetch(b"1234", None), b"1234")
        for body, length in ((b"1234", "8"), (b"", "0"), (b"123456789", "9"), (b"1234", "x")):
            with self.assertRaises(ef.EditeurError, msg=f"{body!r} {length}"):
                self.fetch(body, length)

    def test_redirects_stay_on_the_host(self) -> None:
        request = ef.urllib.request.Request(PAGE)

        def follow(url: str) -> object:
            return ef._SameHost().redirect_request(request, io.BytesIO(), 302, "Found", Message(), url)

        self.assertEqual(follow("https://www.editeur.org/new").full_url, "https://www.editeur.org/new")
        for url in (
            "http://www.editeur.org/new",
            "https://www.editeur.org.example/",
            "https://www.editeur.org@example.org/",
            "file:///etc/passwd",
        ):
            with self.assertRaises(ef.EditeurError, msg=url):
                follow(url)


class RedirectBodyTests(unittest.TestCase):
    """The body of a redirect, which the standard library would read whole."""

    def test_a_redirects_body_is_not_read(self) -> None:
        raw = b"HTTP/1.1 302 Found\r\nLocation: /new\r\nContent-Length: 1000000\r\n\r\n" + b"x" * 1_000_000
        sent = io.BytesIO(raw)
        kept = mock.Mock(makefile=lambda _mode: io.BufferedReader(sent, 1024))
        response = http.client.HTTPResponse(kept)
        response.begin()
        handler = ef._SameHost()
        handler.parent = mock.Mock()
        request = ef.urllib.request.Request(PAGE)
        request.timeout = 1
        with mock.patch.object(response, "_safe_read", side_effect=AssertionError("body read")):
            handler.http_error_302(request, response, 302, "Found", response.headers)
        self.assertEqual(handler.parent.open.call_args.args[0].full_url, "https://www.editeur.org/new")


class BundleTests(unittest.TestCase):
    """The files in the repository."""

    def test_bundled_files_are_unmodified_and_compiled_in(self) -> None:
        sources = json.loads((ef.BUNDLE / "sources.json").read_text(encoding="utf-8"))
        code = (ROOT / "crates/bookclerk-genres/src/editeur.rs").read_text(encoding="utf-8")
        self.assertEqual(len(sources["files"]), 2)
        for file in sources["files"]:
            body = (ef.BUNDLE / file["name"]).read_bytes()
            self.assertEqual(hashlib.sha256(body).hexdigest(), file["sha256"], file["name"])
            self.assertIn(f'include_bytes!("../vocab/editeur/{file["name"]}")', code)


if __name__ == "__main__":
    unittest.main()
