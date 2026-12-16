#!/usr/bin/env python3
"""Upload and read back sealed CI reports through the diagnostics collector.

The scheduled security workflows (``cflite-batch.yml`` and
``osv-advisories.yml``) produce output that must not be public: fuzz crash
inputs, their stacks and minimized reproducers, and OSV advisory verdicts.
This script packs such a directory into a gzip tar and sends it to the
collector's ``POST /ci/sealed/<kind>``, authenticated by the job's GitHub
Actions identity token (the job needs ``permissions: id-token: write``). The
collector encrypts it at rest and lists it for repository maintainers on its
dashboard (docs/adr/sealed-ci-reports.md).

Usage::

    sealed_report.py upload --kind fuzz-crashes --dir <dir> [--meta <file>] [--private-out <file>]
    sealed_report.py download --id <report id> --out <dir>

``--meta`` names a JSON file the job wrote about the report: whether a
maintainer has to act on it (``actionable``) and, for fuzz triage, the crash
signatures it holds. It travels in the ``X-Sealed-Meta`` header, and the
collector keeps only actionable reports (docs/adr/sealed-report-lifetimes.md).
The job log is public, so ``upload`` prints the same line whether or not the
report was kept, and never its ID. It writes ``id=`` and ``url=`` (the
maintainers' download page) to ``$GITHUB_OUTPUT``, both empty when the
report was not kept. Whether they are empty says whether the report was
kept, so a job that would pass them on to a later step (where a step
``env:`` shows them in the public log) writes them with ``--private-out``
to a file under ``$RUNNER_TEMP`` instead. ``download`` works only for a report the same workflow
run uploaded. The collector's address comes from ``DOMAIN``
(``https://diagnostics.<DOMAIN>``) or else ``DIAGNOSTICS_COLLECTOR_BASE_URL``.

The parsers for the collector's and GitHub's answers are sans-IO so the
tests (``scripts/tests/test_sealed_report.py``) replay and mutate them
against an oracle.
"""

from __future__ import annotations

import argparse
import gzip
import io
import json
import os
import re
import sys
import tarfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

#: Largest report the collector accepts, bytes (``MAX_SEALED_BYTES``).
MAX_REPORT_BYTES = 32 * 1024 * 1024

#: Most bytes the tar stream may hold before compression, padding included
#: (the collector's ``MAX_INDEXED_BYTES``): larger archives are refused at
#: upload, because the MCP tools could not read them.
MAX_UNPACKED_BYTES = 32 * 1024 * 1024

#: Most members (files and directories) one archive may list (the
#: collector's ``MAX_TAR_MEMBERS``).
MAX_MEMBERS = 1000

#: Longest identity token accepted from GitHub, characters (the collector's
#: ``MAX_TOKEN_CHARS``).
MAX_TOKEN_CHARS = 8192

#: Longest answer read from the identity token endpoint or an upload, bytes.
MAX_ANSWER_BYTES = 64 * 1024

#: Most crash signatures one report may name (the collector's ``MAX_SIGNATURES``).
MAX_SIGNATURES = 64

#: A fuzz crash signature.
SIGNATURE = re.compile(r"[0-9a-f]{64}")

#: Report kinds the collector knows (``SEALED_KINDS``).
KINDS = ("fuzz-crashes", "fuzz-triage", "osv-advisories-report")

#: A lowercase hostname, as ``vars.DOMAIN`` must be.
HOSTNAME = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")

#: A report ID: a lowercase version-4 UUID.
REPORT_ID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")

#: A compact JWS: three unpadded base64url segments.
COMPACT_JWS = re.compile(r"[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+")

#: Statuses worth one more try: the collector or its storage was briefly away.
RETRY_STATUSES = frozenset({502, 503, 504})

#: User-Agent sent with every request. The collector sits behind Cloudflare,
#: whose browser integrity check answers urllib's default
#: ``Python-urllib/3.x`` with HTTP 403 "error code: 1010" before the request
#: reaches the Worker, so no sealed report was ever stored.
USER_AGENT = "bookclerk-sealed-report/1 (+https://bookclerk.app)"

#: Cloudflare's plain-text refusal, such as ``error code: 1010``.
EDGE_REFUSAL = re.compile(rb"\s*error code: ([0-9]{3,5})\s*")


class ReportError(Exception):
    """A step failed; the message is safe to print in a public log."""


def collector_origin(domain: str, stored: str) -> str:
    """Resolve the collector's origin, which is also the token audience.

    Args:
        domain: ``vars.DOMAIN``; when set it wins and must be a lowercase
            hostname.
        stored: ``vars.DIAGNOSTICS_COLLECTOR_BASE_URL``, used when ``domain``
            is empty: an ``https`` URL with a host, no credentials, query or
            fragment, and no path beyond ``/``.

    Returns:
        ``https://<host>[:<port>]`` with no trailing slash.

    Raises:
        ReportError: When neither value is usable.
    """
    if domain:
        if not HOSTNAME.fullmatch(domain):
            raise ReportError(f"DOMAIN is not a lowercase hostname: {domain!r}")
        return f"https://diagnostics.{domain}"
    if not stored:
        raise ReportError("set DOMAIN, or run diagnostics-collector-deploy to store DIAGNOSTICS_COLLECTOR_BASE_URL")
    try:
        url = urllib.parse.urlsplit(stored.strip())
        port = url.port
    except ValueError as err:
        raise ReportError("DIAGNOSTICS_COLLECTOR_BASE_URL is not a URL") from err
    host = url.hostname or ""
    if (
        url.scheme != "https"
        or not HOSTNAME.fullmatch(host)
        or url.username is not None
        or url.password is not None
        or url.path not in ("", "/")
        or url.query
        or url.fragment
    ):
        raise ReportError("DIAGNOSTICS_COLLECTOR_BASE_URL must be an https origin")
    return f"https://{host}" if port is None else f"https://{host}:{port}"


def _json_object(raw: bytes) -> dict | None:
    """Decode a bounded UTF-8 JSON object.

    Args:
        raw: Response body.

    Returns:
        The object, or None for anything longer than ``MAX_ANSWER_BYTES``,
        not UTF-8, not JSON or not an object.
    """
    if len(raw) > MAX_ANSWER_BYTES:
        return None
    try:
        doc = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError, RecursionError):
        return None
    return doc if type(doc) is dict else None


def parse_token_answer(raw: bytes) -> str | None:
    """Read the identity token from GitHub's token endpoint answer.

    Args:
        raw: Body of ``GET $ACTIONS_ID_TOKEN_REQUEST_URL``.

    Returns:
        The ``value`` field when it is a compact JWS of at most
        ``MAX_TOKEN_CHARS`` characters, else None.
    """
    doc = _json_object(raw)
    value = doc.get("value") if doc is not None else None
    if type(value) is not str or len(value) > MAX_TOKEN_CHARS or not COMPACT_JWS.fullmatch(value):
        return None
    return value


def parse_upload_answer(raw: bytes, origin: str, kind: str) -> tuple[str, str] | None:
    """Read the collector's answer to an upload.

    Args:
        raw: Body of the 201 answer.
        origin: The collector origin the report was sent to.
        kind: The kind it was sent as.

    Returns:
        ``(id, url)`` when the body names a report ID, the same kind, a
        positive integer ``expires_at`` and exactly
        ``<origin>/sealed/<id>`` as its URL; else None.
    """
    doc = _json_object(raw)
    if doc is None:
        return None
    ident = doc.get("id")
    expires = doc.get("expires_at")
    if type(ident) is not str or not REPORT_ID.fullmatch(ident):
        return None
    if doc.get("kind") != kind or type(expires) is not int or expires <= 0:
        return None
    url = f"{origin}/sealed/{ident}"
    return (ident, url) if doc.get("url") == url else None


def parse_unkept_answer(raw: bytes, kind: str) -> bool:
    """Read the collector's answer to an upload it did not keep.

    Args:
        raw: Body of the 200 answer.
        kind: The kind it was sent as.

    Returns:
        True when the body is exactly ``{"kept": false, "kind": <kind>}``.
    """
    doc = _json_object(raw)
    return doc is not None and set(doc) == {"kept", "kind"} and doc["kept"] is False and doc["kind"] == kind


def read_meta(path: Path) -> str:
    """Read and check the meta file a job wrote for its report.

    Args:
        path: JSON file with a boolean ``actionable``, an optional boolean
            ``retires`` (false keeps the reports the job consumed) and an
            optional list of crash ``signatures``.

    Returns:
        The compact JSON to send as ``X-Sealed-Meta``.

    Raises:
        ReportError: When the file is unreadable or not in that shape.
    """
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as err:
        raise ReportError(f"meta file unreadable: {err}") from err
    if not isinstance(doc, dict) or not set(doc) <= {"actionable", "retires", "signatures"}:
        raise ReportError("meta file must hold only actionable, retires and signatures")
    if type(doc.get("actionable")) is not bool:
        raise ReportError("meta file needs a boolean actionable")
    if type(doc.get("retires", True)) is not bool:
        raise ReportError("meta file retires must be a boolean")
    sigs = doc.get("signatures", [])
    if (
        not isinstance(sigs, list)
        or len(sigs) > MAX_SIGNATURES
        or len(set(map(str, sigs))) != len(sigs)
        or not all(isinstance(x, str) and SIGNATURE.fullmatch(x) for x in sigs)
    ):
        raise ReportError(f"meta signatures must be at most {MAX_SIGNATURES} distinct signatures")
    out: dict[str, object] = {"actionable": doc["actionable"]}
    if doc.get("retires", True) is False:
        out["retires"] = False
    if sigs:
        out["signatures"] = sigs
    return json.dumps(out, separators=(",", ":"))


def refusal_text(raw: bytes) -> str:
    """Summarize a refusal from the collector for the job log.

    Args:
        raw: Body of a non-2xx answer.

    Returns:
        The Cloudflare error code of an edge refusal; else the ``error``
        and ``reason`` fields when they are short plain strings; otherwise
        a fixed placeholder, so nothing else from the body
        reaches the public log.
    """
    edge = EDGE_REFUSAL.fullmatch(raw)
    if edge is not None:
        return f"edge refusal, error code {edge.group(1).decode()}"
    doc = _json_object(raw) or {}
    parts = [
        v
        for v in (doc.get("error"), doc.get("reason"))
        if type(v) is str and 0 < len(v) <= 80 and re.fullmatch(r"[a-z0-9 .-]+", v)
    ]
    return ": ".join(parts) if parts else "no readable reason"


def _safe_member(info: tarfile.TarInfo) -> tarfile.TarInfo | None:
    """Keep regular files and directories, without owner names or ids."""
    if not (info.isfile() or info.isdir()):
        return None
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    return info


def pack(directory: Path) -> bytes:
    """Pack a directory's regular files into a gzip tar.

    Args:
        directory: Report directory; its contents are stored relative to it.

    Returns:
        The archive bytes.

    Raises:
        ReportError: When the directory is missing, or the archive is empty,
            lists more than ``MAX_MEMBERS`` members, unpacks past
            ``MAX_UNPACKED_BYTES`` or compresses past ``MAX_REPORT_BYTES``.
    """
    if not directory.is_dir():
        raise ReportError(f"no report directory at {directory}")
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:") as tar:
        for child in sorted(directory.iterdir()):
            tar.add(child, arcname=child.name, filter=_safe_member)
        members = len(tar.getmembers())
    raw = buf.getvalue()
    if members > MAX_MEMBERS:
        raise ReportError(f"report lists {members} files, over the {MAX_MEMBERS} file limit")
    if len(raw) > MAX_UNPACKED_BYTES:
        raise ReportError(f"report unpacks to {len(raw)} bytes, over the {MAX_UNPACKED_BYTES} byte limit")
    data = gzip.compress(raw, compresslevel=9, mtime=0)
    if len(data) > MAX_REPORT_BYTES:
        raise ReportError(f"report is {len(data)} bytes, over the {MAX_REPORT_BYTES} byte limit")
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        if not any(m.isfile() for m in tar.getmembers()):
            raise ReportError("report directory holds no files")
    return data


def unpack(data: bytes, out: Path) -> None:
    """Extract a report archive with the ``data`` filter.

    Args:
        data: Archive bytes from the collector.
        out: Directory to extract into (created when missing).

    Raises:
        ReportError: When the bytes are not a gzip tar or a member is refused.
    """
    out.mkdir(parents=True, exist_ok=True)
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
            tar.extractall(out, filter="data")
    except (tarfile.TarError, OSError, EOFError) as err:
        raise ReportError(f"report archive unreadable: {type(err).__name__}") from err


def _request(req: urllib.request.Request, limit: int) -> tuple[int, bytes]:
    """Send a request, retrying a brief outage twice.

    Args:
        req: The request.
        limit: Most body bytes read.

    Returns:
        Status and body (an error status is returned, not raised).

    Raises:
        ReportError: When the collector cannot be reached.
    """
    req.add_header("User-Agent", USER_AGENT)
    for attempt in range(3):
        try:
            with urllib.request.urlopen(req, timeout=120) as res:
                return res.status, res.read(limit + 1)
        except urllib.error.HTTPError as err:
            body = err.read(limit + 1)
            if err.code not in RETRY_STATUSES or attempt == 2:
                return err.code, body
        except (urllib.error.URLError, TimeoutError) as err:
            if attempt == 2:
                raise ReportError(f"{req.get_method()} {req.full_url} failed: {type(err).__name__}") from err
        time.sleep(5 * (attempt + 1))
    raise ReportError("unreachable")  # pragma: no cover


def identity_token(audience: str) -> str:
    """Request this job's GitHub Actions identity token.

    Args:
        audience: The collector origin.

    Returns:
        The token.

    Raises:
        ReportError: When the job lacks ``id-token: write`` or GitHub's
            answer is unreadable.
    """
    url = os.environ.get("ACTIONS_ID_TOKEN_REQUEST_URL", "")
    bearer = os.environ.get("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "")
    if not url or not bearer:
        raise ReportError("no identity token: the job needs `permissions: id-token: write`")
    sep = "&" if "?" in url else "?"
    req = urllib.request.Request(
        f"{url}{sep}audience={urllib.parse.quote(audience, safe='')}",
        headers={"Authorization": f"bearer {bearer}", "Accept": "application/json"},
    )
    status, body = _request(req, MAX_ANSWER_BYTES)
    token = parse_token_answer(body) if status == 200 else None
    if token is None:
        raise ReportError(f"identity token request failed: HTTP {status}")
    return token


def upload(origin: str, kind: str, directory: Path, meta: str | None = None) -> tuple[str, str]:
    """Pack and upload one report.

    Args:
        origin: Collector origin.
        kind: Report kind, one of ``KINDS``.
        directory: Report directory.
        meta: ``X-Sealed-Meta`` value from ``read_meta``, or None to send
            none (the collector then keeps the report).

    Returns:
        The report ID and its dashboard URL, or two empty strings when the
        collector did not keep it (nothing in it needs a maintainer).

    Raises:
        ReportError: When packing, authentication or the upload fails.
    """
    if kind not in KINDS:
        raise ReportError(f"unknown kind {kind!r}")
    data = pack(directory)
    headers = {
        "Authorization": f"Bearer {identity_token(origin)}",
        "Content-Type": "application/gzip",
    }
    if meta is not None:
        headers["X-Sealed-Meta"] = meta
    req = urllib.request.Request(f"{origin}/ci/sealed/{kind}", data=data, method="POST", headers=headers)
    status, body = _request(req, MAX_ANSWER_BYTES)
    if status == 200:
        if not parse_unkept_answer(body, kind):
            raise ReportError("upload answer unreadable")
        return "", ""
    if status != 201:
        raise ReportError(f"upload refused: HTTP {status}: {refusal_text(body)}")
    parsed = parse_upload_answer(body, origin, kind)
    if parsed is None:
        raise ReportError("upload answer unreadable")
    return parsed


def download(origin: str, ident: str, out: Path) -> None:
    """Read back a report this workflow run uploaded and extract it.

    Args:
        origin: Collector origin.
        ident: Report ID.
        out: Directory to extract into.

    Raises:
        ReportError: When the ID is malformed or the read fails.
    """
    if not REPORT_ID.fullmatch(ident):
        raise ReportError("malformed report ID")
    req = urllib.request.Request(
        f"{origin}/ci/sealed/{ident}",
        headers={"Authorization": f"Bearer {identity_token(origin)}"},
    )
    status, body = _request(req, MAX_REPORT_BYTES)
    if status != 200:
        raise ReportError(f"read back refused: HTTP {status}: {refusal_text(body)}")
    if len(body) > MAX_REPORT_BYTES:
        raise ReportError("report larger than the upload limit")
    unpack(body, out)


def main(argv: list[str] | None = None) -> int:
    """Run the command line.

    Args:
        argv: Arguments without the program name (``sys.argv[1:]`` when
            None).

    Returns:
        The exit status: 0 on success, 1 on a failure it explained.
    """
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    up = sub.add_parser("upload", help="pack and upload a report directory")
    up.add_argument("--kind", required=True, choices=KINDS)
    up.add_argument("--dir", required=True, type=Path)
    up.add_argument("--meta", type=Path, help="JSON file: actionable, retires, and crash signatures")
    up.add_argument(
        "--private-out",
        type=Path,
        help="write id= and url= to this file instead of $GITHUB_OUTPUT (they say whether it was kept)",
    )
    down = sub.add_parser("download", help="read back a report from this run")
    down.add_argument("--id", required=True)
    down.add_argument("--out", required=True, type=Path)
    args = parser.parse_args(argv)
    try:
        origin = collector_origin(
            os.environ.get("DOMAIN", ""), os.environ.get("DIAGNOSTICS_COLLECTOR_BASE_URL", "")
        )
        if args.command == "upload":
            meta = read_meta(args.meta) if args.meta else None
            ident, url = upload(origin, args.kind, args.dir, meta)
            # The same line whether or not it was kept: the log is public.
            print(f"{args.kind} report sent")
            output = args.private_out or os.environ.get("GITHUB_OUTPUT")
            if output:
                with open(output, "a", encoding="utf-8") as fh:
                    fh.write(f"id={ident}\nurl={url}\n")
        else:
            download(origin, args.id, args.out)
            print("report read back")
    except ReportError as err:
        print(f"::error::{err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
