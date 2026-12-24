#!/usr/bin/env python3
"""Checks that the bundled EDItEUR files are the ones EDItEUR publishes now.

EDItEUR's licence asks people who pass its standards on to make reasonable
efforts to keep their copies current. ``bookclerk-genres`` bundles two files,
named in ``crates/bookclerk-genres/vocab/editeur/sources.json``: the English
Thema scheme and the BISAC-to-Thema mapping. This script reads EDItEUR's Thema
page, picks the newest link for each, and downloads it to compare its SHA-256.

Usage::

    python3 scripts/editeur_files.py --report report.md   # check
    python3 scripts/editeur_files.py --update             # replace the files

Exit codes: 0 when both files are current (or were updated), 2 when EDItEUR
publishes others, 1 when the page or a file could not be read.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tempfile
import urllib.error
import urllib.request
from dataclasses import dataclass
from email.message import Message
from html.parser import HTMLParser
from pathlib import Path
from typing import IO
from urllib.parse import quote, unquote, urljoin, urlsplit

ROOT = Path(__file__).resolve().parents[1]
#: The folder that holds the bundled files and the list of them.
BUNDLE = ROOT / "crates" / "bookclerk-genres" / "vocab" / "editeur"
#: The only host links are followed to.
HOST = "www.editeur.org"
#: Largest page and largest file read, in bytes.
MAX_PAGE_BYTES = 4 * 1024 * 1024
MAX_FILE_BYTES = 32 * 1024 * 1024

#: The English Thema scheme: version folder, date and file name.
THEMA = re.compile(
    r"/files/Thema/([0-9]{1,3}\.[0-9]{1,3})/en/(([0-9]{8})_Thema_v[0-9]{1,3}(?:\.[0-9]{1,3}){1,2}_en\.json)",
    re.ASCII,
)
#: The BISAC-to-Thema mapping. The page writes the date, the version folder
#: and a ``_Public`` suffix only on some of them.
MAPPING = re.compile(
    r"/files/Thema/(?:[0-9]{1,3}\.[0-9]{1,3}/)?"
    r"((?:([0-9]{8})_)?(?:Public_)?BISAC ([0-9]{4}) to Thema ([0-9]{1,3}\.[0-9]{1,3}) Mapping(?:_Public)?\.xlsx)",
    re.ASCII,
)


class EditeurError(ValueError):
    """The page does not hold the links this script looks for."""


@dataclass(frozen=True)
class Link:
    """A file EDItEUR publishes."""

    #: The file's name, decoded.
    name: str
    #: Its absolute, percent-encoded address.
    url: str


class _Links(HTMLParser):
    """Collects the ``href`` of every link on a page."""

    def __init__(self) -> None:
        super().__init__()
        self.hrefs: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        """Keeps the first ``href`` of an ``a`` element."""
        if tag == "a":
            href = next((value for name, value in attrs if name == "href"), None)
            if href:
                self.hrefs.append(href)


def _version(text: str) -> tuple[int, ...]:
    """Reads ``1.10`` as ``(1, 10)``, so it sorts after ``1.9``."""
    return tuple(int(part) for part in text.split("."))


def newest_links(raw: bytes, base: str) -> tuple[Link, Link]:
    """Finds the newest Thema scheme and BISAC mapping a page links to.

    # Arguments
    * ``raw``: the page's HTML.
    * ``base``: the page's address, which relative links are resolved against.

    # Returns
    The English Thema JSON file and the BISAC-to-Thema workbook. Both
    addresses are ``https`` on EDItEUR's own host.

    # Errors
    ``EditeurError`` when the page is too long, not UTF-8, or lacks either.
    """
    if len(raw) > MAX_PAGE_BYTES:
        raise EditeurError("the page is too long")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as err:
        raise EditeurError("the page is not UTF-8") from err
    parser = _Links()
    parser.feed(text)
    parser.close()
    schemes: list[tuple[tuple[object, ...], Link]] = []
    mappings: list[tuple[tuple[object, ...], Link]] = []
    for href in parser.hrefs:
        if ".." in unquote(href):
            continue
        try:
            parts = urlsplit(urljoin(base, href.strip()))
        except ValueError:
            continue
        if parts.scheme != "https" or parts.netloc != HOST or parts.query:
            continue
        path = unquote(parts.path)
        url = f"https://{HOST}{quote(path)}"
        if match := THEMA.fullmatch(path):
            schemes.append(((_version(match[1]), match[3]), Link(match[2], url)))
        elif match := MAPPING.fullmatch(path):
            # For one pair of versions the latest date wins, and a dated name
            # beats an undated one: a wrong guess then reports a file that is
            # not newer, which a person sees, instead of hiding one that is.
            rank = (int(match[3]), _version(match[4]), match[2] or "", match[1])
            mappings.append((rank, Link(match[1], url)))
    if not schemes:
        raise EditeurError("the page links to no English Thema JSON file")
    if not mappings:
        raise EditeurError("the page links to no BISAC-to-Thema workbook")
    newest = [max(found, key=lambda entry: entry[0])[1] for found in (schemes, mappings)]
    return newest[0], newest[1]


class _SameHost(urllib.request.HTTPRedirectHandler):
    """Follows redirects only to ``https`` addresses on EDItEUR's host."""

    def redirect_request(
        self,
        req: urllib.request.Request,
        fp: IO[bytes],
        code: int,
        msg: str,
        headers: Message,
        newurl: str,
    ) -> urllib.request.Request | None:
        """Refuses any other target with ``EditeurError``."""
        parts = urlsplit(newurl)
        if parts.scheme != "https" or parts.netloc != HOST:
            raise EditeurError(f"{req.full_url} redirects away from {HOST}")
        # The caller reads the redirect's own body next, whatever its length.
        # A closed answer has none.
        fp.close()
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url: str, limit: int) -> bytes:
    """Downloads ``url``, refusing more than ``limit`` bytes.

    # Errors
    ``EditeurError`` when the answer is empty, too long, shorter than the
    server announced or redirected to another host, and ``OSError`` when the
    request fails.
    """
    request = urllib.request.Request(url, headers={"User-Agent": "bookclerk-editeur-check"})
    with urllib.request.build_opener(_SameHost).open(request, timeout=60) as response:
        body: bytes = response.read(limit + 1)
        announced = response.headers.get("Content-Length")
    if not body or len(body) > limit:
        raise EditeurError(f"{url} answered {len(body)} bytes")
    if announced is not None and announced != str(len(body)):
        raise EditeurError(f"{url} answered {len(body)} of {announced} bytes")
    return body


def compare(bundled: list[dict[str, str]], published: list[tuple[Link, bytes]]) -> list[str]:
    """Describes, in Markdown, each bundled file EDItEUR has replaced.

    # Arguments
    * ``bundled``: the ``files`` of ``sources.json``.
    * ``published``: the newest files, in the same order.

    # Returns
    One line per difference; none when both files are current.
    """
    lines = []
    for old, (link, body) in zip(bundled, published, strict=True):
        if old["url"] != link.url:
            lines.append(f"- `{old['name']}` is replaced by [`{link.name}`]({link.url}).")
        elif old["sha256"] != hashlib.sha256(body).hexdigest():
            lines.append(f"- [`{link.name}`]({link.url}) has changed under the same name.")
    return lines


def update(sources: dict[str, object], published: list[tuple[Link, bytes]]) -> None:
    """Replaces the bundled files and rewrites ``sources.json``.

    Everything is written beside the bundle first, so a write that fails
    leaves the old files as they were.
    """
    files = [
        {"name": link.name, "url": link.url, "sha256": hashlib.sha256(body).hexdigest()}
        for link, body in published
    ]
    text = json.dumps({**sources, "files": files}, indent=2) + "\n"
    new = {link.name: body for link, body in published} | {"sources.json": text.encode()}
    with tempfile.TemporaryDirectory(dir=BUNDLE.parent) as staging:
        for name, body in new.items():
            (Path(staging) / name).write_bytes(body)
        for name in new:
            (Path(staging) / name).replace(BUNDLE / name)
    for old in BUNDLE.iterdir():
        if old.name not in new and (old.suffix == ".xlsx" or old.name.endswith("_en.json")):
            old.unlink()


def main(argv: list[str]) -> int:
    """Runs the check, or the update with ``--update``."""
    options = argparse.ArgumentParser(description="Check the bundled EDItEUR files.")
    options.add_argument("--report", type=Path, help="write what changed to this Markdown file")
    options.add_argument("--update", action="store_true", help="replace the bundled files")
    args = options.parse_args(argv)
    sources = json.loads((BUNDLE / "sources.json").read_text(encoding="utf-8"))
    try:
        links = newest_links(fetch(sources["page"], MAX_PAGE_BYTES), sources["page"])
        published = [(link, fetch(link.url, MAX_FILE_BYTES)) for link in links]
    except (EditeurError, OSError, urllib.error.URLError) as err:
        lines, code = [f"EDItEUR's files could not be checked: {err}"], 1
    else:
        lines = compare(sources["files"], published)
        code = 2 if lines else 0
        if args.update and lines:
            update(sources, published)
            print("Updated. Change the file names in crates/bookclerk-genres/src/editeur.rs to match.")
            code = 0
    text = "\n".join(lines) if lines else "The bundled EDItEUR files are current."
    print(text)
    if args.report is not None:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(text + "\n", encoding="utf-8")
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
