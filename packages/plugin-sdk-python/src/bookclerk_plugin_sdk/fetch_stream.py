"""Streamed ``fetchTitle`` files for Python storefronts.

A storefront returns each file with a ``body``, the way a Worker returns a
``Response``; the host drains the bodies into its own cache one file at a
time, in list order. A ``body`` is ``bytes``, or a function (sync or async)
returning ``bytes`` or a JavaScript ``Response`` or ``ReadableStream`` (from
``js.fetch``). The function is called only when the host reads that file,
inside the request that reads it; an already-made ``Response`` is refused,
because workerd does not let one request read I/O another request opened.

The bodies stay in the storefront's isolate: :func:`prepare_fetch_reply`
registers them and hands the adapter plain markers, and the adapter opens
one through the entrypoint's ``openFetchStream`` on the host's first read.
This matches the TypeScript SDK's ``fetch-stream`` module and the Rust SDK's
``FetchBody``: the same keys, offsets and checks.
"""

from __future__ import annotations

import inspect
import re
import time
import uuid
from collections.abc import Awaitable, Callable
from typing import Any

from ._abi import MAX_FETCH_KEY_BYTES, MAX_FETCH_VALIDATOR_BYTES, MAX_FETCHED_FILES
from .workerd import PluginError

FETCH_STREAM_TTL_SECONDS = 60 * 60
"""How long a registered body waits for the host before it is dropped."""

FETCH_STREAM_READING_TTL_SECONDS = 24 * 60 * 60
"""How long the rest of a reply waits once the host has started reading it.

A day, like the Rust SDK's scratch sweep, so a slow transfer of one large
file does not outlive its siblings.
"""

MAX_PENDING_FETCH_STREAMS = 4 * MAX_FETCHED_FILES
"""Most bodies one isolate holds waiting for the host."""

_KEY = re.compile(r"^[a-z0-9-]+$")
_CONTENT_RANGE = re.compile(r"^bytes (\d{1,15})-(\d{1,15})/(\d{1,15}|\*)$")
_UNSATISFIED_RANGE = re.compile(r"^bytes \*/(\d{1,15})$")

Opener = Callable[[], Any]
"""Makes one body (may return an awaitable)."""

_pending: dict[str, tuple[Opener, float]] = {}


def _sweep(now: float) -> None:
    """Drop expired registry entries.

    Args:
        now: Current monotonic time in seconds.
    """
    for key in [k for k, (_, expires) in _pending.items() if expires <= now]:
        del _pending[key]


def register_fetch_stream(open_body: Opener) -> str:
    """Register one body and return its id.

    Args:
        open_body: Makes the body on the host's first read.

    Returns:
        The registry id.

    Raises:
        PluginError: ``unavailable`` when too many bodies are pending.
    """
    now = time.monotonic()
    _sweep(now)
    if len(_pending) >= MAX_PENDING_FETCH_STREAMS:
        raise PluginError(
            "unavailable",
            f"more than {MAX_PENDING_FETCH_STREAMS} fetched files are waiting for the host",
        )
    stream_id = str(uuid.uuid4())
    _pending[stream_id] = (open_body, now + FETCH_STREAM_TTL_SECONDS)
    return stream_id


async def open_fetch_stream(stream_id: str) -> Any:
    """Open a registered body; each id opens once.

    Args:
        stream_id: The marker id.

    Returns:
        The body value (``bytes``, a JS ``Response`` or ``ReadableStream``).

    Raises:
        PluginError: ``not_found`` for an unknown or expired id.
    """
    _sweep(time.monotonic())
    entry = _pending.pop(str(stream_id), None)
    if entry is None:
        raise PluginError("not_found", "no such fetched file stream")
    # Once the host has started reading, the rest of the reply waits a day,
    # however long one file takes to transfer.
    expires = time.monotonic() + FETCH_STREAM_READING_TTL_SECONDS
    for key, (opener, _) in list(_pending.items()):
        _pending[key] = (opener, expires)
    value = entry[0]()
    if inspect.isawaitable(value):
        value = await value
    return value


def clear_fetch_streams() -> None:
    """Drop every pending body (tests)."""
    _pending.clear()


def is_valid_fetch_key(key: str) -> bool:
    """Whether ``key`` is 1 to ``MAX_FETCH_KEY_BYTES`` of ``[a-z0-9-]``.

    Args:
        key: Candidate key.

    Returns:
        ``True`` when the host accepts it.
    """
    return isinstance(key, str) and 1 <= len(key) <= MAX_FETCH_KEY_BYTES and bool(_KEY.match(key))


def _parse_content_range(value: str | None) -> tuple[int, int | None] | None:
    """Parse ``bytes start-end/total``.

    Args:
        value: Header value.

    Returns:
        ``(start, total)`` or ``None`` when malformed.
    """
    if not value:
        return None
    m = _CONTENT_RANGE.match(value.strip())
    if not m:
        return None
    start, end = int(m.group(1)), int(m.group(2))
    total = None if m.group(3) == "*" else int(m.group(3))
    if end < start or (total is not None and end >= total):
        return None
    return start, total


def _header(response: Any, name: str) -> str | None:
    """One header of a response-like object.

    Args:
        response: The response.
        name: Header name.

    Returns:
        The value or ``None``.
    """
    value = response.headers.get(name)
    return None if value is None else str(value)


def response_start(response: Any) -> int | None:
    """Where a response body begins: 0 for 200, the range start for 206.

    Args:
        response: The store's answer.

    Returns:
        The offset, or ``None`` when the answer is not a body.
    """
    status = int(response.status)
    if status == 200:
        return 0
    if status == 206:
        parsed = _parse_content_range(_header(response, "content-range"))
        return parsed[0] if parsed else None
    return None


def _response_ends_at(response: Any, start_offset: int) -> bool:
    """Whether a 416 says the file ends exactly where the host's copy does.

    A resumed request from a file's end is unsatisfiable, so the store
    answers ``416`` with ``Content-Range: bytes */<length>``. When that
    length is the promised offset the host already holds the whole file,
    and the body is empty rather than a failure.

    Args:
        response: The store's answer.
        start_offset: Offset the reply promised.

    Returns:
        ``True`` when nothing is left to read.
    """
    if int(response.status) != 416 or start_offset <= 0:
        return False
    m = _UNSATISFIED_RANGE.match((_header(response, "content-range") or "").strip())
    return bool(m) and int(m.group(1)) == start_offset


def response_validator(response: Any) -> str | None:
    """A strong ``ETag``, else ``Last-Modified``, if it fits the limit.

    Args:
        response: The store's answer.

    Returns:
        The validator or ``None``.
    """
    etag = _header(response, "etag")
    candidate = etag if etag and not etag.startswith("W/") else _header(response, "last-modified")
    if not candidate or len(candidate.encode("utf-8")) > MAX_FETCH_VALIDATOR_BYTES:
        return None
    return candidate


def fetch_resume(params: dict[str, Any], key: str) -> dict[str, Any] | None:
    """The resume entry the host sent for ``key``.

    Args:
        params: The ``fetchTitle`` params.
        key: File key.

    Returns:
        ``{"key", "offset", "validator"?}`` or ``None``.
    """
    for entry in params.get("resume") or []:
        if entry.get("key") == key:
            return entry
    return None


def resumable_body(
    params: dict[str, Any],
    key: str,
    url: str,
    headers: dict[str, str] | None = None,
    validator: str | None = None,
    fetch: Callable[..., Awaitable[Any]] | None = None,
) -> dict[str, Any]:
    """A lazy body that downloads ``url`` from where the host left off.

    When the host holds part of ``key`` and the echoed validator equals
    ``validator`` (or neither has one), the request asks for
    ``Range: bytes=<offset>-`` (with ``If-Range`` when there is a validator)
    and ``startOffset`` is that offset; otherwise it starts at 0.

    Args:
        params: The ``fetchTitle`` params.
        key: File key.
        url: Where the file is.
        headers: Extra request headers.
        validator: The store's current validator, when known.
        fetch: ``fetch(url, headers=...)`` override (tests); defaults to
            ``js.fetch``.

    Returns:
        ``{"startOffset": ..., "body": <async callable>}`` to merge into a file.
    """
    held = fetch_resume(params, key)
    same = (held or {}).get("validator") == validator
    start = int(held["offset"]) if held and int(held.get("offset", 0)) > 0 and same else 0

    async def body() -> Any:
        request_headers = dict(headers or {})
        if start > 0:
            request_headers["range"] = f"bytes={start}-"
            if validator:
                request_headers["if-range"] = validator
        if fetch is not None:
            return await fetch(url, headers=request_headers)
        from js import fetch as js_fetch  # pragma: no cover - isolate only

        from .workerd import js

        return await js_fetch(url, js({"headers": request_headers}))  # pragma: no cover

    return {"startOffset": start, "body": body}


def prepare_fetch_reply(fetched: dict[str, Any]) -> dict[str, Any]:
    """Check a streamed fetch, register each body and replace it with a marker.

    Args:
        fetched: What ``fetchTitle`` returned.

    Returns:
        The reply with ``{"fetchStream": id}`` bodies.

    Raises:
        PluginError: ``invalid_params`` for a bad or repeated key, too many
            files, or a body that is neither bytes nor a function.
    """
    files = list(fetched.get("files") or [])
    if len(files) > MAX_FETCHED_FILES:
        raise PluginError(
            "invalid_params", f"fetch returned {len(files)} files, more than {MAX_FETCHED_FILES}"
        )
    seen: set[str] = set()
    marked = []
    for file in files:
        key = file.get("key")
        if not is_valid_fetch_key(key) or key in seen:
            raise PluginError("invalid_params", f"bad or repeated fetched file key {key}")
        seen.add(key)
        out = {k: v for k, v in file.items() if k != "body" and v is not None}
        body = file.get("body")
        start = file.get("startOffset")
        if not callable(body) and not isinstance(body, (bytes, bytearray)):
            raise PluginError(
                "invalid_params",
                f"fetched file {key}: return a function that makes the body, "
                "so it is opened when the host reads the file",
            )
        out["startOffset"] = int(start or 0)
        opener: Opener = body if callable(body) else (lambda value=body: value)
        out["body"] = {"fetchStream": register_fetch_stream(opener)}
        marked.append(out)
    return {**fetched, "files": marked}
