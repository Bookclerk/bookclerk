"""Fetches the introductions of the title test from Wikipedia.

The text is under a share-alike licence, so it is fetched for measuring only:
it is not in this repository and no model trains on it.
"""

from __future__ import annotations

import json
import time
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Sequence
from typing import Any

from .files import read_lines, write_lines
from .settings import Environment, SettingsError
from .testsets import LISTS

#: Most characters of an introduction kept.
INTRODUCTION_CHARS = 2000

#: Articles asked about in one request; the API gives no more extracts.
TOGETHER = 20

#: Most bytes read of one reply.
MOST_BYTES = 8 << 20


def introductions(reply: bytes, asked: Sequence[str]) -> dict[str, str]:
    """Reads one reply of the API.

    Args:
        reply: The body of the reply.
        asked: The titles asked about.

    Returns:
        Introductions by the title that was asked, following the renames and
        redirects the reply names.

    Raises:
        ValueError: The reply is not what the API documents.
    """
    try:
        query = json.loads(reply).get("query", {})
        moved = {
            n["from"]: n["to"] for key in ("normalized", "redirects") for n in query.get(key, [])
        }
        texts = {
            p["title"]: p["extract"] for p in query.get("pages", {}).values() if p.get("extract")
        }
        found = {}
        for title in asked:
            page = title
            for _ in range(3):
                page = moved.get(page, page)
            if isinstance(text := texts.get(page), str):
                found[title] = text[:INTRODUCTION_CHARS]
    except (AttributeError, KeyError, TypeError, RecursionError) as error:
        raise ValueError("not a reply of the MediaWiki API") from error
    return found


def fetch(address: str, user_agent: str) -> bytes:
    """Gets one address, waiting as long as the server asks.

    Args:
        address: What to get.
        user_agent: Who asks.

    Returns:
        The body of the reply.

    Raises:
        OSError: Eight tries failed.
    """
    request = urllib.request.Request(address, headers={"User-Agent": user_agent})
    for attempt in range(1, 9):
        wait = 15 * attempt
        try:
            with urllib.request.urlopen(request, timeout=60) as reply:
                body: bytes = reply.read(MOST_BYTES)
                return body
        except urllib.error.HTTPError as error:
            asked = error.headers.get("Retry-After") or ""
            if error.code == 429 and asked.isdigit():
                wait = max(wait, min(int(asked), 3600))
        except OSError as error:
            print(f"trying again: {error}", flush=True)
        time.sleep(wait)
    raise OSError(f"gave up on {urllib.parse.urlsplit(address).hostname}")


def wikipedia(environment: Environment) -> str:
    """Writes ``wikipedia.jsonl``: the novels with their introductions.

    Args:
        environment: Who asks, and where the work folder is.

    Returns:
        A summary with the counts.

    Raises:
        SettingsError: The environment does not say who asks.
    """
    if not environment.wikipedia.user_agent:
        raise SettingsError("set wikipedia.user_agent: Wikimedia asks scripts to name a contact")
    novels: list[dict[str, Any]] = [
        novel | {"intros": {}} for novel in read_lines(LISTS / "translated-titles.jsonl")
    ]
    summary = []
    for language in ("en", "es", "fr", "de"):
        named = [novel for novel in novels if language in novel["titles"]]
        count = 0
        for start in range(0, len(named), TOGETHER):
            block = named[start : start + TOGETHER]
            titles = [novel["titles"][language] for novel in block]
            query = urllib.parse.urlencode(
                {
                    "action": "query",
                    "prop": "extracts",
                    "exintro": 1,
                    "explaintext": 1,
                    "exlimit": TOGETHER,
                    "redirects": 1,
                    "format": "json",
                    "titles": "|".join(titles),
                }
            )
            address = f"https://{language}.wikipedia.org/w/api.php?{query}"
            found = introductions(fetch(address, environment.wikipedia.user_agent), titles)
            for novel, title in zip(block, titles, strict=True):
                if title in found:
                    novel["intros"][language] = found[title]
                    count += 1
            time.sleep(3)
        summary.append(f"{language} {count} of {len(named)}")
    write_lines(environment.file("data", "wikipedia.jsonl"), novels)
    return "introductions: " + ", ".join(summary)
