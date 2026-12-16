#!/usr/bin/env python3
"""Sealed CI report client: answer parsers, collector origin and transfers.

``scripts/sealed_report.py`` reads GitHub's identity token answer and the
diagnostics collector's upload answer, both untrusted. These tests replay the
seed corpus under ``sealed_report_corpus/`` and mutate it against oracles
written without the module, check that packing keeps only regular files and
unpacking refuses unsafe members, and run an upload and read-back against a
local stand-in for GitHub's token endpoint and the collector.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import os
import random
import sys
import tarfile
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from types import ModuleType
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "sealed_report_corpus"
ORIGIN = "https://diagnostics.example.test"
HEX = "0123456789abcdef"
B64URL = set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")


def _load() -> ModuleType:
    spec = importlib.util.spec_from_file_location("sealed_report", ROOT / "scripts" / "sealed_report.py")
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules["sealed_report"] = module
    spec.loader.exec_module(module)
    return module


sr = _load()


def seeds(target: str) -> list[tuple[str, bytes]]:
    """Seed files of one target, sorted by name."""
    return [(p.name, p.read_bytes()) for p in sorted((CORPUS / target).iterdir())]


def mutate(rand: random.Random, data: bytes, fragments: list[bytes]) -> bytes:
    """Apply one to six random inserts, deletions or byte flips."""
    for _ in range(rand.randint(1, 6)):
        pos = rand.randint(0, len(data))
        op = rand.random()
        if op < 0.5:
            data = data[:pos] + rand.choice(fragments) + data[pos:]
        elif op < 0.75:
            data = data[:pos] + data[pos + rand.randint(1, 8) :]
        else:
            data = data[:pos] + bytes([rand.randrange(256)]) + data[pos:]
    return data


def as_object(raw: bytes) -> dict | None:
    """Oracle: a JSON object of at most 64 KiB of UTF-8."""
    if len(raw) > 64 * 1024:
        return None
    try:
        doc = json.loads(str(raw, "utf-8"))
    except (UnicodeDecodeError, ValueError, RecursionError):
        return None
    return doc if isinstance(doc, dict) else None


def token_oracle(raw: bytes) -> str | None:
    """Oracle for parse_token_answer."""
    doc = as_object(raw)
    value = None if doc is None else doc.get("value")
    if not isinstance(value, str) or len(value) > 8192:
        return None
    parts = value.split(".")
    if len(parts) != 3 or any(not p or not set(p) <= B64URL for p in parts):
        return None
    return value


def is_uuid4(s: object) -> bool:
    """Oracle: a lowercase version-4 UUID."""
    if not isinstance(s, str) or len(s) != 36:
        return False
    groups = s.split("-")
    if [len(g) for g in groups] != [8, 4, 4, 4, 12]:
        return False
    if not all(c in HEX for g in groups for c in g):
        return False
    return groups[2][0] == "4" and groups[3][0] in "89ab"


def upload_oracle(raw: bytes, kind: str) -> tuple[str, str] | None:
    """Oracle for parse_upload_answer."""
    doc = as_object(raw)
    if doc is None:
        return None
    ident = doc.get("id")
    exp = doc.get("expires_at")
    if not is_uuid4(ident) or doc.get("kind") != kind:
        return None
    if isinstance(exp, bool) or not isinstance(exp, int) or exp < 1:
        return None
    url = ORIGIN + "/sealed/" + str(ident)
    return (str(ident), url) if doc.get("url") == url else None


def unkept_oracle(raw: bytes, kind: str) -> bool:
    """Oracle for parse_unkept_answer."""
    doc = as_object(raw)
    if doc is None or sorted(doc) != ["kept", "kind"]:
        return False
    return doc["kept"] is False and doc["kind"] == kind


#: Characters a collector refusal field may carry into the public log.
LOG_SAFE = set("abcdefghijklmnopqrstuvwxyz0123456789 .-")


def refusal_oracle(raw: bytes) -> str:
    """Oracle for refusal_text: only digits or plain lowercase words reach the log."""
    bare = raw.strip(b" \t\n\r\x0b\x0c")
    prefix = b"error code: "
    code = bare[len(prefix) :]
    if bare.startswith(prefix) and 3 <= len(code) <= 5 and all(0x30 <= c <= 0x39 for c in code):
        return "edge refusal, error code " + code.decode("ascii")
    doc = as_object(raw) or {}
    parts = []
    for key in ("error", "reason"):
        v = doc.get(key)
        if isinstance(v, str) and 1 <= len(v) <= 80 and set(v) <= LOG_SAFE:
            parts.append(v)
    return ": ".join(parts) if parts else "no readable reason"


class TokenAnswerTests(unittest.TestCase):
    """GitHub's identity token answer."""

    def test_corpus(self) -> None:
        for name, raw in seeds("token"):
            self.assertEqual(sr.parse_token_answer(raw), token_oracle(raw), name)
        self.assertIsNotNone(sr.parse_token_answer((CORPUS / "token" / "github.json").read_bytes()))
        self.assertIsNone(sr.parse_token_answer(b'{"value": "' + b"a." * 5000 + b'a"}'))

    def test_mutation(self) -> None:
        rand = random.Random(20261203)
        corpus = [raw for _, raw in seeds("token")]
        frags = [b".", b"-", b"_", b"=", b" ", b'"', b"{", b"}", b'"value":', b"null", b"\xc3\xa9", b"\xff"]
        for i in range(3000):
            raw = mutate(rand, rand.choice(corpus), frags)
            self.assertEqual(sr.parse_token_answer(raw), token_oracle(raw), f"iteration {i}: {raw[:200]!r}")


class UploadAnswerTests(unittest.TestCase):
    """The collector's answer to an upload."""

    def test_corpus(self) -> None:
        for name, raw in seeds("upload"):
            for kind in sr.KINDS:
                self.assertEqual(sr.parse_upload_answer(raw, ORIGIN, kind), upload_oracle(raw, kind), name)
        ok = (CORPUS / "upload" / "ok.json").read_bytes()
        self.assertEqual(
            sr.parse_upload_answer(ok, ORIGIN, "fuzz-crashes"),
            (
                "7c1e4a90-2b6f-4d0e-9a51-3f8e2d61b0c4",
                ORIGIN + "/sealed/7c1e4a90-2b6f-4d0e-9a51-3f8e2d61b0c4",
            ),
        )

    def test_mutation(self) -> None:
        rand = random.Random(20261204)
        corpus = [raw for _, raw in seeds("upload")]
        frags = [b"-", b"4", b"8", b"a", b"A", b"0", b'"', b",", b"true", b"1.0", b"-1", b"/sealed/", b"fuzz-triage"]
        for i in range(3000):
            raw = mutate(rand, rand.choice(corpus), frags)
            kind = rand.choice(sr.KINDS)
            self.assertEqual(
                sr.parse_upload_answer(raw, ORIGIN, kind), upload_oracle(raw, kind), f"iteration {i}: {raw[:200]!r}"
            )

    def test_refusal_text(self) -> None:
        self.assertEqual(sr.refusal_text(b'{"error":"unauthorized","reason":"audience"}'), "unauthorized: audience")
        self.assertEqual(sr.refusal_text(b'{"error":"<script>"}'), "no readable reason")
        self.assertEqual(sr.refusal_text(b"not json"), "no readable reason")
        self.assertEqual(sr.refusal_text(b"error code: 1010"), "edge refusal, error code 1010")
        self.assertEqual(sr.refusal_text(b"error code: <b>"), "no readable reason")


class UnkeptAnswerTests(unittest.TestCase):
    """The collector's answer to an upload it did not keep."""

    def test_corpus(self) -> None:
        for name, raw in seeds("unkept"):
            for kind in sr.KINDS:
                self.assertEqual(sr.parse_unkept_answer(raw, kind), unkept_oracle(raw, kind), name)
        ok = (CORPUS / "unkept" / "ok.json").read_bytes()
        self.assertTrue(sr.parse_unkept_answer(ok, "osv-advisories-report"))

    def test_mutation(self) -> None:
        rand = random.Random(20261216)
        corpus = [raw for _, raw in seeds("unkept")]
        frags = [b"false", b"true", b"0", b'"', b",", b":", b"{", b"}", b'"kind"', b'"kept"', b"fuzz-triage", b"null"]
        for i in range(3000):
            raw = mutate(rand, rand.choice(corpus), frags)
            kind = rand.choice(sr.KINDS)
            self.assertEqual(
                sr.parse_unkept_answer(raw, kind), unkept_oracle(raw, kind), f"iteration {i}: {raw[:200]!r}"
            )


class MetaFileTests(unittest.TestCase):
    """The meta file a job writes for its report."""

    def test_reads_and_refuses(self) -> None:
        sig = "a" * 64
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp, "meta.json")
            cases = {
                '{"actionable": true}': '{"actionable":true}',
                f'{{"actionable": false, "signatures": ["{sig}"]}}': f'{{"actionable":false,"signatures":["{sig}"]}}',
                '{"actionable": true, "signatures": []}': '{"actionable":true}',
                '{"actionable": true, "retires": true}': '{"actionable":true}',
                '{"actionable": true, "retires": false}': '{"actionable":true,"retires":false}',
            }
            for text, want in cases.items():
                path.write_text(text)
                self.assertEqual(sr.read_meta(path), want, text)
            for bad in (
                "[]",
                "{}",
                '{"actionable": 1}',
                '{"actionable": true, "x": 1}',
                '{"actionable": true, "retires": 0}',
                f'{{"actionable": true, "signatures": ["{sig}", "{sig}"]}}',
                '{"actionable": true, "signatures": ["ABC"]}',
                '{"actionable": true, "signatures": "x"}',
                "not json",
            ):
                path.write_text(bad)
                with self.assertRaises(sr.ReportError, msg=bad):
                    sr.read_meta(path)
            many = [f"{i:064x}" for i in range(sr.MAX_SIGNATURES + 1)]
            path.write_text(json.dumps({"actionable": True, "signatures": many}))
            with self.assertRaises(sr.ReportError):
                sr.read_meta(path)
            with self.assertRaises(sr.ReportError):
                sr.read_meta(Path(tmp, "missing.json"))


class RefusalTextTests(unittest.TestCase):
    """A refusal body, from the collector or Cloudflare's edge, summarized for the public job log."""

    def test_corpus(self) -> None:
        for name, raw in seeds("refusal"):
            self.assertEqual(sr.refusal_text(raw), refusal_oracle(raw), name)
        edge = (CORPUS / "refusal" / "edge_1010.txt").read_bytes()
        self.assertEqual(sr.refusal_text(edge), "edge refusal, error code 1010")

    def test_mutation(self) -> None:
        rand = random.Random(20261208)
        corpus = [raw for _, raw in seeds("refusal")]
        frags = [b"0", b"9", b"a", b"A", b" ", b"\n", b"\t", b"\x0b", b":", b'"', b"<", b"error code: ", b"\xc3\xa9", b"\xff"]
        for i in range(5000):
            raw = mutate(rand, rand.choice(corpus), frags)
            got = sr.refusal_text(raw)
            self.assertEqual(got, refusal_oracle(raw), f"iteration {i}: {raw[:200]!r}")
            # Whatever the body, the summary is plain lowercase text.
            self.assertLessEqual(set(got), LOG_SAFE | {",", ":"}, f"iteration {i}")


class OriginTests(unittest.TestCase):
    """The collector origin from the repository variables."""

    def test_corpus(self) -> None:
        want = {
            "domain.json": "https://diagnostics.bookclerk.app",
            "stored.json": ORIGIN,
            "stored_slash.json": ORIGIN,
            "stored_port.json": ORIGIN + ":8443",
        }
        for name, raw in seeds("origin"):
            case = json.loads(raw)
            if name in want:
                self.assertEqual(sr.collector_origin(case["domain"], case["stored"]), want[name], name)
            else:
                with self.assertRaises(sr.ReportError, msg=name):
                    sr.collector_origin(case["domain"], case["stored"])


class ArchiveTests(unittest.TestCase):
    """Packing and unpacking report directories."""

    def test_round_trip_keeps_regular_files_only(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, "src")
            (src / "artifacts").mkdir(parents=True)
            (src / "artifacts" / "crash-1").write_bytes(b"\x00crash")
            (src / "batch.log").write_text("log")
            os.symlink("/etc/passwd", src / "link")
            data = sr.pack(src)
            with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
                names = sorted(m.name for m in tar.getmembers())
                self.assertTrue(all(m.uid == 0 and m.uname == "" for m in tar.getmembers()))
            self.assertEqual(names, ["artifacts", "artifacts/crash-1", "batch.log"])
            out = Path(tmp, "out")
            sr.unpack(data, out)
            self.assertEqual((out / "artifacts" / "crash-1").read_bytes(), b"\x00crash")
            self.assertFalse((out / "link").exists())

    def test_refusals(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(sr.ReportError):
                sr.pack(Path(tmp, "missing"))
            Path(tmp, "empty").mkdir()
            with self.assertRaises(sr.ReportError):
                sr.pack(Path(tmp, "empty"))
            with self.assertRaises(sr.ReportError):
                sr.unpack(b"not a tar", Path(tmp, "x"))
            buf = io.BytesIO()
            with tarfile.open(fileobj=buf, mode="w:gz") as tar:
                info = tarfile.TarInfo("../escape")
                info.size = 1
                tar.addfile(info, io.BytesIO(b"x"))
            with self.assertRaises(sr.ReportError):
                sr.unpack(buf.getvalue(), Path(tmp, "y"))
            self.assertFalse(Path(tmp, "escape").exists())
            big = Path(tmp, "big")
            big.mkdir()
            (big / "noise").write_bytes(os.urandom(sr.MAX_REPORT_BYTES + 1))
            with self.assertRaises(sr.ReportError):
                sr.pack(big)

    def test_matches_the_collector_index_limits(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            many = Path(tmp, "many")
            many.mkdir()
            for i in range(sr.MAX_MEMBERS):
                (many / f"f{i}").write_bytes(b"")
            sr.pack(many)  # Exactly the limit.
            (many / "one-more").write_bytes(b"")
            with self.assertRaisesRegex(sr.ReportError, "1001 files"):
                sr.pack(many)
            wide = Path(tmp, "wide")
            wide.mkdir()
            # Zeros compress far under MAX_REPORT_BYTES but unpack past the limit.
            (wide / "zeros").write_bytes(bytes(sr.MAX_UNPACKED_BYTES))
            with self.assertRaisesRegex(sr.ReportError, "unpacks to"):
                sr.pack(wide)


class _Stand(BaseHTTPRequestHandler):
    """GitHub's token endpoint and the collector, in one local server."""

    stored: dict[str, bytes] = {}
    seen: list[tuple[str, str, str]] = []
    agents: list[str] = []
    metas: list[str | None] = []

    def log_message(self, *args: object) -> None:  # noqa: D401 - silence
        return

    def _send(self, status: int, body: bytes, ctype: str = "application/json") -> None:
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:  # noqa: N802 - http.server naming
        auth = self.headers.get("Authorization", "")
        self.seen.append(("GET", self.path, auth))
        self.agents.append(self.headers.get("User-Agent", ""))
        if self.path.startswith("/token?"):
            self._send(200, json.dumps({"value": "aaa.bbb.ccc"}).encode())
        elif self.path.startswith("/ci/sealed/") and auth == "Bearer aaa.bbb.ccc":
            ident = self.path.rsplit("/", 1)[1]
            if ident in self.stored:
                self._send(200, self.stored[ident], "application/octet-stream")
            else:
                self._send(404, b'{"error":"not found"}')
        else:
            self._send(401, b'{"error":"unauthorized"}')

    def do_POST(self) -> None:  # noqa: N802 - http.server naming
        auth = self.headers.get("Authorization", "")
        self.seen.append(("POST", self.path, auth))
        self.agents.append(self.headers.get("User-Agent", ""))
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        kind = self.path.rsplit("/", 1)[1]
        meta = self.headers.get("X-Sealed-Meta")
        self.metas.append(meta)
        if meta is not None and not json.loads(meta)["actionable"]:
            self._send(200, json.dumps({"kept": False, "kind": kind}).encode())
            return
        if meta == '{"actionable":true,"garbled":1}':
            self._send(200, b'{"kept": true}')
            return
        if kind == "osv-advisories-report":
            self._send(403, b'{"error":"workflow may not send this kind"}')
            return
        ident = "5e4d3c2b-1a09-4f8e-9d7c-6b5a4f3e2d1c"
        self.stored[ident] = body
        origin = f"http://127.0.0.1:{self.server.server_address[1]}"
        answer = {"id": ident, "kind": kind, "expires_at": 1, "url": f"{origin}/sealed/{ident}"}
        self._send(201, json.dumps(answer).encode())


class TransferTests(unittest.TestCase):
    """Upload and read-back against the local stand-in."""

    def setUp(self) -> None:
        _Stand.stored = {}
        _Stand.seen = []
        _Stand.agents = []
        _Stand.metas = []
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _Stand)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.origin = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.env = mock.patch.dict(
            os.environ,
            {"ACTIONS_ID_TOKEN_REQUEST_URL": f"{self.origin}/token?api-version=2.0", "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "rt"},
        )
        self.env.start()

    def tearDown(self) -> None:
        self.env.stop()
        self.server.shutdown()
        self.server.server_close()

    def test_upload_then_read_back(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, "src")
            src.mkdir()
            (src / "report.md").write_text("verdicts")
            ident, url = sr.upload(self.origin, "fuzz-crashes", src)
            self.assertEqual(url, f"{self.origin}/sealed/{ident}")
            sr.download(self.origin, ident, Path(tmp, "back"))
            self.assertEqual(Path(tmp, "back", "report.md").read_text(), "verdicts")
        token_call = _Stand.seen[0]
        self.assertEqual(token_call[2], "bearer rt")
        self.assertIn("audience=http%3A%2F%2F127.0.0.1%3A", token_call[1])
        # Cloudflare's browser integrity check refuses urllib's default
        # agent, so every request names the script instead.
        self.assertEqual(set(_Stand.agents), {sr.USER_AGENT})

    def test_refusals_are_reported_plainly(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, "src")
            src.mkdir()
            (src / "f").write_text("x")
            with self.assertRaisesRegex(sr.ReportError, "HTTP 403: workflow may not send this kind"):
                sr.upload(self.origin, "osv-advisories-report", src)
            with self.assertRaisesRegex(sr.ReportError, "unknown kind"):
                sr.upload(self.origin, "other", src)
            with self.assertRaisesRegex(sr.ReportError, "HTTP 404"):
                sr.download(self.origin, "7c1e4a90-2b6f-4d0e-9a51-3f8e2d61b0c4", Path(tmp, "o"))
            with self.assertRaisesRegex(sr.ReportError, "malformed"):
                sr.download(self.origin, "../x", Path(tmp, "o"))
        with mock.patch.dict(os.environ, {"ACTIONS_ID_TOKEN_REQUEST_URL": ""}):
            with self.assertRaisesRegex(sr.ReportError, "id-token: write"):
                sr.identity_token(self.origin)

    def test_main_writes_outputs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, "src")
            src.mkdir()
            (src / "f").write_text("x")
            out = Path(tmp, "out.txt")
            with (
                mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(out), "DOMAIN": "example.test"}),
                mock.patch.object(sr, "collector_origin", return_value=self.origin),
            ):
                self.assertEqual(sr.main(["upload", "--kind", "fuzz-triage", "--dir", str(src)]), 0)
                ident = out.read_text().splitlines()[0].removeprefix("id=")
                self.assertEqual(sr.main(["download", "--id", ident, "--out", str(Path(tmp, "b"))]), 0)
            self.assertIn(f"url={self.origin}/sealed/{ident}", out.read_text())
            with mock.patch.dict(os.environ, {"DOMAIN": "", "DIAGNOSTICS_COLLECTOR_BASE_URL": ""}):
                self.assertEqual(sr.main(["download", "--id", ident, "--out", tmp]), 1)

    def test_unkept_reports_print_the_same_line(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, "src")
            src.mkdir()
            (src / "f").write_text("x")
            out = Path(tmp, "out.txt")
            lines = []
            for actionable in (True, False):
                meta = Path(tmp, f"meta-{actionable}.json")
                meta.write_text(json.dumps({"actionable": actionable}))
                out.write_text("")
                stdout = io.StringIO()
                with (
                    mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(out)}),
                    mock.patch.object(sr, "collector_origin", return_value=self.origin),
                    contextlib.redirect_stdout(stdout),
                ):
                    args = ["upload", "--kind", "fuzz-triage", "--dir", str(src), "--meta", str(meta)]
                    self.assertEqual(sr.main(args), 0)
                lines.append(stdout.getvalue())
                if not actionable:
                    self.assertEqual(out.read_text(), "id=\nurl=\n")
            # --private-out keeps them out of $GITHUB_OUTPUT.
            private = Path(tmp, "private.txt")
            out.write_text("")
            with (
                mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(out)}),
                mock.patch.object(sr, "collector_origin", return_value=self.origin),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                args = ["upload", "--kind", "fuzz-triage", "--dir", str(src), "--private-out", str(private)]
                self.assertEqual(sr.main(args), 0)
            self.assertEqual(out.read_text(), "")
            self.assertIn(f"url={self.origin}/sealed/", private.read_text())
            self.assertEqual(lines[0], lines[1])
            self.assertNotIn("5e4d3c2b", lines[0])
            self.assertEqual(_Stand.metas, ['{"actionable":true}', '{"actionable":false}', None])
            with self.assertRaisesRegex(sr.ReportError, "unreadable"):
                sr.upload(self.origin, "fuzz-triage", src, '{"actionable":true,"garbled":1}')


if __name__ == "__main__":
    unittest.main()
