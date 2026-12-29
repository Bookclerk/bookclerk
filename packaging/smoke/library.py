#!/usr/bin/env python3
"""Uses a freshly installed Bookclerk the way its first owner does.

    library.py first --url http://127.0.0.1:8787 --state <file>
    library.py again --url http://127.0.0.1:8787 --state <file>

``first`` needs a new library. It checks that the web app is served and that
a wrong operator token is refused, signs in with the right one, creates the
Owner, signs in as them, adds an audiobook it makes itself, and waits until
the book is stored and listed. It writes what it made to ``--state``.

``again`` runs after a restart or an upgrade. The same Owner must be able to
sign in with the same password and find the same book, stored as it was.

The operator token is read from ``BOOKCLERK_SMOKE_TOKEN``; only ``first``
needs it. With ``--books <folder>`` the stored audio file must hold the bytes
that were sent, in both runs. A caller that reads the folder itself finds
their digest as ``sha256`` in ``--state``. It needs nothing but Python, so it runs on every system a package is
tested on. Use it on throwaway installs only.
"""

from __future__ import annotations

import argparse
import hashlib
import http.cookiejar
import json
import os
import secrets
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

#: The title and author the book's tags name.
TITLE = "The Smoke Test"
AUTHOR = "Bookclerk"

#: Seconds to wait for the book to be stored.
STORE_TIMEOUT = 180

#: Seconds to wait for a stored book to appear in the library's list.
LIST_TIMEOUT = 60

#: Seconds to follow the server's "your sign-in could not be checked yet, try
#: again" (its database stalled, as on a busy CI computer). It answers so before it
#: acts on a request, so any request can be sent again.
BUSY_TIMEOUT = 30


class SmokeError(Exception):
    """The install did not do what a person expects of it."""


def text_frame(name: bytes, text: str) -> bytes:
    """Returns one ID3v2.3 text frame.

    # Arguments
    * ``name``: the frame's four-letter id.
    * ``text``: its text, in Latin-1.
    """
    body = b"\x00" + text.encode("latin-1")
    return name + len(body).to_bytes(4, "big") + b"\x00\x00" + body


def audiobook(title: str = TITLE, author: str = AUTHOR, frames: int = 400) -> bytes:
    """Returns a tagged MP3 file of silence.

    # Arguments
    * ``title``, ``author``: what its tags name.
    * ``frames``: its length, in MPEG frames of 26 ms.
    """
    tags = text_frame(b"TIT2", title) + text_frame(b"TALB", title) + text_frame(b"TPE1", author)
    size = len(tags)
    # An ID3 tag's size has seven bits in each byte.
    header = b"ID3\x03\x00\x00" + bytes((size >> shift) & 0x7F for shift in (21, 14, 7, 0))
    # MPEG-1 layer III, 128 kbit/s, 44.1 kHz, joint stereo: 417 bytes a frame,
    # and all zeros after the header is silence.
    frame = b"\xff\xfb\x90\x64" + bytes(413)
    return header + tags + frame * frames


class Client:
    """One signed-in or anonymous session with the server."""

    def __init__(self, url: str) -> None:
        self.url = url.rstrip("/")
        self.opener = urllib.request.build_opener(
            urllib.request.ProxyHandler({}),
            urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
        )

    def send(self, method: str, path: str, body: bytes | None = None, **headers: str) -> tuple[int, bytes]:
        """Sends a request and returns the answer's status and body, whatever the status is.

        Sends it again, for up to ``BUSY_TIMEOUT`` seconds, while the server
        asks for that because it could not check the sign-in yet. Any other
        answer, another 503 included, is returned at once.
        """
        deadline = time.monotonic() + BUSY_TIMEOUT
        while True:
            status, answer, wait = self.send_once(method, path, body, headers)
            busy = status == 503 and wait and b'"session_check_unavailable"' in answer
            if not busy or time.monotonic() + int(wait) > deadline:
                return status, answer
            time.sleep(int(wait))

    def send_once(
        self, method: str, path: str, body: bytes | None, headers: dict[str, str]
    ) -> tuple[int, bytes, str]:
        """Sends a request once; the last item is the answer's ``Retry-After``, or empty."""
        request = urllib.request.Request(self.url + path, data=body, method=method)
        # The server refuses a change from a page of another origin.
        request.add_header("Origin", self.url)
        for name, value in headers.items():
            request.add_header(name.replace("_", "-"), value)
        try:
            with self.opener.open(request, timeout=60) as answer:
                return answer.status, answer.read(), ""
        except urllib.error.HTTPError as err:
            wait = err.headers.get("Retry-After", "")
            return err.code, err.read(), wait if wait.isdigit() else ""

    def json(self, method: str, path: str, body: Any = None) -> Any:
        """Sends ``body`` as JSON and returns the answer's JSON.

        # Errors
        ``SmokeError`` when the server refuses.
        """
        data = None if body is None else json.dumps(body).encode()
        status, answer = self.send(method, path, data, Content_Type="application/json")
        if status >= 300:
            raise SmokeError(f"{method} {path} answered {status}: {answer[:500].decode(errors='replace')}")
        return json.loads(answer)


def check_web(client: Client) -> None:
    """Checks that the server is up and serves the web app."""
    if client.json("GET", "/health").get("status") != "ok":
        raise SmokeError("/health is not ok")
    status, page = client.send("GET", "/")
    if status != 200 or b"<!doctype html>" not in page[:200].lower():
        raise SmokeError(f"the web app is not served ({status})")


def sign_in(client: Client, state: dict[str, str]) -> None:
    """Signs in as the Owner with their password."""
    client.json("POST", "/api/auth/password", {"login": state["login"], "password": state["password"]})
    role = client.json("GET", "/api/auth/me").get("role")
    if role != "owner":
        raise SmokeError(f"signed in as {role}, not as the owner")


def create_owner(url: str, token: str, state: dict[str, str]) -> None:
    """Unlocks the new library with the operator token and creates its Owner."""
    status, _ = Client(url).send(
        "POST", "/api/auth/login", json.dumps({"token": "0" * 64}).encode(), Content_Type="application/json"
    )
    if status != 401:
        raise SmokeError(f"a wrong operator token was answered with {status}, not 401")
    operator = Client(url)
    operator.json("POST", "/api/auth/login", {"token": token})
    owner = {"display_name": "Smoke Test", "login_name": state["login"], "password": state["password"]}
    operator.json("POST", "/api/auth/bootstrap", owner)


def add_book(client: Client) -> str:
    """Uploads the audiobook, waits until it is stored and returns its SHA-256."""
    book = audiobook()
    digest = hashlib.sha256(book).hexdigest()
    files = [{"path": f"{TITLE}/{TITLE}.mp3", "size": len(book), "sha256": digest}]
    upload = client.json("POST", "/api/uploads", {"files": files})["id"]
    status, answer = client.send(
        "PATCH",
        f"/api/uploads/{upload}/files/0",
        book,
        Content_Type="application/offset+octet-stream",
        Upload_Offset="0",
    )
    if status != 200:
        raise SmokeError(f"sending the book answered {status}: {answer[:500].decode(errors='replace')}")
    client.json("POST", f"/api/uploads/{upload}/commit", {})
    deadline = time.monotonic() + STORE_TIMEOUT
    while True:
        batch = client.json("GET", f"/api/uploads/{upload}")
        if batch["state"] in ("done", "failed", "cancelled"):
            break
        if time.monotonic() > deadline:
            raise SmokeError(f"the book was not stored in {STORE_TIMEOUT} s: {batch}")
        time.sleep(1)
    outcomes = [(file["outcome"], file.get("reason")) for file in batch["files"]]
    # Nothing names this book's edition, so it is stored for review.
    if batch["state"] != "done" or outcomes != [("needs_review", None)]:
        raise SmokeError(f"the book was not stored: {batch}")
    return digest


def check_book(client: Client) -> str:
    """Checks that the library lists the book, once, and returns its id.

    The list is kept by the library in the background, so a book that was only
    just stored may take a moment to appear.
    """
    deadline = time.monotonic() + LIST_TIMEOUT
    while True:
        works = client.json("GET", "/api/library/works?limit=50")["works"]
        found = [work for work in works if work["title"] == TITLE]
        if found or time.monotonic() > deadline:
            break
        time.sleep(1)
    if len(found) != 1:
        raise SmokeError(f"the library lists {len(found)} books named {TITLE!r}: {works}")
    return str(found[0]["id"])


def stored_audio(books: Path, sent: str) -> str:
    """Returns the path in ``books`` of the one audio file there.

    # Arguments
    * ``books``: the folder the library stores books in.
    * ``sent``: SHA-256 of the file that was uploaded.

    # Errors
    ``SmokeError`` when there is not exactly one, or it holds other bytes.
    """
    files = sorted(path for path in books.rglob("*") if path.suffix in (".mp3", ".m4b", ".m4a"))
    if len(files) != 1:
        raise SmokeError(f"{books} holds {len(files)} audio files: {files}")
    digest = hashlib.sha256(files[0].read_bytes()).hexdigest()
    if digest != sent:
        raise SmokeError(f"{files[0]} does not hold the bytes that were sent")
    return files[0].relative_to(books).as_posix()


def run(args: argparse.Namespace) -> None:
    """Does what ``first`` or ``again`` checks."""
    client = Client(args.url)
    check_web(client)
    if args.step == "first":
        state = {"login": "smoke", "password": f"smoke {secrets.token_hex(12)}"}
        create_owner(args.url, os.environ["BOOKCLERK_SMOKE_TOKEN"].strip(), state)
        sign_in(client, state)
        state["sha256"] = add_book(client)
        state["work"] = check_book(client)
        if args.books:
            state["audio"] = stored_audio(args.books, state["sha256"])
        # Only this user may read the password.
        with open(os.open(args.state, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w", encoding="utf-8") as file:
            json.dump(state, file)
        return
    state = json.loads(args.state.read_text(encoding="utf-8"))
    sign_in(client, state)
    if check_book(client) != state["work"]:
        raise SmokeError("the book has another id than before")
    if args.books and stored_audio(args.books, state["sha256"]) != state["audio"]:
        raise SmokeError("the stored audio file is not where it was before")


def main() -> int:
    """Reads the command line and returns the exit status."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n", 1)[0])
    parser.add_argument("step", choices=("first", "again"))
    parser.add_argument("--url", required=True)
    parser.add_argument("--state", type=Path, required=True)
    parser.add_argument("--books", type=Path)
    args = parser.parse_args()
    try:
        run(args)
    except (SmokeError, OSError, KeyError, ValueError) as err:
        print(f"::error::{args.step} use of the library: {err!r}", file=sys.stderr)
        return 1
    print(f"{args.step} use of the library works")
    return 0


if __name__ == "__main__":
    sys.exit(main())
