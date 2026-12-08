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
import math
import re
import time
import uuid
from collections.abc import Awaitable, Callable
from dataclasses import dataclass, field
from typing import Any

from ._abi import MAX_FETCH_KEY_BYTES, MAX_FETCH_VALIDATOR_BYTES, MAX_FETCHED_FILES
from .workerd import PluginError

FETCH_STREAM_TTL_SECONDS = 60 * 60
"""How long a registered body waits for the host's first read of its reply.

Once the host has opened one of a reply's bodies, the rest wait until the
host opens them or lets them go (``releaseFetchStreams``), however long one
file takes.
"""

MAX_PENDING_FETCH_STREAMS = 4 * MAX_FETCHED_FILES
"""Most bodies one isolate holds waiting for the host."""

_KEY = re.compile(r"[a-z0-9-]+")
_WINDOWS_DEVICE = re.compile(r"con|prn|aux|nul|com[0-9]|lpt[0-9]")
_CONTENT_RANGE = re.compile(
    r"bytes ([0-9]{1,15})-([0-9]{1,15})/([0-9]{1,15}|\*)", re.IGNORECASE | re.ASCII
)
_UNSATISFIED_RANGE = re.compile(r"bytes \*/([0-9]{1,15})", re.IGNORECASE | re.ASCII)

Opener = Callable[[], Any]
"""Makes one body (may return an awaitable)."""


@dataclass
class _Reply:
    """One registered reply: its bodies are renewed and evicted together."""

    reading: bool = False
    """Whether the host has opened one of its bodies."""
    ids: set[str] = field(default_factory=set)
    """Ids of its bodies not opened yet."""


@dataclass
class _Pending:
    """One registered body."""

    opener: Opener
    """Makes the body."""
    reply: _Reply
    """The reply it belongs to."""
    expires: float
    """When it expires (monotonic seconds)."""


_pending: dict[str, _Pending] = {}
_replies: dict[int, _Reply] = {}
"""Replies with bodies still pending, oldest first (by ``id()``)."""


def _forget(stream_id: str, entry: _Pending) -> None:
    """Forget one pending body.

    Args:
        stream_id: Its id.
        entry: Its entry.
    """
    _pending.pop(stream_id, None)
    entry.reply.ids.discard(stream_id)
    if not entry.reply.ids:
        _replies.pop(id(entry.reply), None)


def _forget_reply(reply: _Reply) -> None:
    """Forget every pending body of a reply.

    Args:
        reply: The reply.
    """
    for stream_id in list(reply.ids):
        entry = _pending.get(stream_id)
        if entry is not None:
            _forget(stream_id, entry)
    _replies.pop(id(reply), None)


def _sweep(now: float) -> None:
    """Drop expired registry entries.

    Args:
        now: Current monotonic time in seconds.
    """
    for key, entry in [(k, e) for k, e in _pending.items() if e.expires <= now]:
        _forget(key, entry)


def register_fetch_reply(openers: list[Opener], *, pinned: bool = False) -> list[str]:
    """Register one reply's bodies together and return their ids, in order.

    Either every body registers or none does. When the registry is full, the
    oldest replies the host never started reading are dropped to make room
    (a host that gave up on a reply never opens the rest of it), but only
    when that makes enough room: a refused reply drops nothing.

    Args:
        openers: The reply's bodies.
        pinned: The reply answers work that already committed (a database
            write's frames): it is registered even past
            :data:`MAX_PENDING_FETCH_STREAMS` and never dropped to make room,
            so the host is not told a committed batch failed. It still
            expires unread after :data:`FETCH_STREAM_TTL_SECONDS`.

    Returns:
        One id per opener.

    Raises:
        PluginError: ``unavailable`` when replies the host is reading leave
            too little room (never for a pinned reply).
    """
    now = time.monotonic()
    _sweep(now)
    if not pinned and len(_pending) + len(openers) > MAX_PENDING_FETCH_STREAMS:
        droppable = sum(len(old.ids) for old in _replies.values() if not old.reading)
        if len(_pending) - droppable + len(openers) > MAX_PENDING_FETCH_STREAMS:
            raise PluginError(
                "unavailable",
                f"more than {MAX_PENDING_FETCH_STREAMS} fetched files are waiting for the host",
            )
        for old in list(_replies.values()):
            if len(_pending) + len(openers) <= MAX_PENDING_FETCH_STREAMS:
                break
            if not old.reading:
                _forget_reply(old)
    # A pinned reply counts as one the host is reading: never dropped for room.
    reply = _Reply(reading=pinned)
    ids = []
    for opener in openers:
        stream_id = str(uuid.uuid4())
        _pending[stream_id] = _Pending(opener, reply, now + FETCH_STREAM_TTL_SECONDS)
        reply.ids.add(stream_id)
        ids.append(stream_id)
    if reply.ids:
        _replies[id(reply)] = reply
    return ids


def register_fetch_stream(open_body: Opener) -> str:
    """Register one body as a reply of its own and return its id.

    Args:
        open_body: Makes the body on the host's first read.

    Returns:
        The registry id.

    Raises:
        PluginError: ``unavailable`` when the registry is full.
    """
    return register_fetch_reply([open_body])[0]


async def open_fetch_stream(stream_id: str) -> Any:
    """Open a registered body; each id opens once.

    The host reads a reply's files one after another, so once it opens one,
    the rest of that reply are kept until it opens or releases them. A body
    that fails to open ends the host's drain, so the rest of its reply are
    dropped with it.

    Args:
        stream_id: The marker id.

    Returns:
        The body value (``bytes``, a JS ``Response`` or ``ReadableStream``).

    Raises:
        PluginError: ``not_found`` for an unknown or expired id.
    """
    _sweep(time.monotonic())
    entry = _pending.get(str(stream_id))
    if entry is None:
        raise PluginError("not_found", "no such fetched file stream")
    _forget(str(stream_id), entry)
    reply = entry.reply
    if not reply.reading:
        reply.reading = True
        for sibling in reply.ids:
            if sibling in _pending:
                _pending[sibling].expires = math.inf
    try:
        value = entry.opener()
        if inspect.isawaitable(value):
            value = await value
    except BaseException:
        _forget_reply(reply)
        raise
    return value


def release_fetch_streams(stream_ids: list[str]) -> None:
    """Drop the named bodies that are still pending; other ids are left alone.

    Args:
        stream_ids: Registry ids (a drain that ended before opening them).
    """
    for stream_id in stream_ids:
        entry = _pending.get(stream_id)
        if entry is not None:
            _forget(stream_id, entry)


def clear_fetch_streams() -> None:
    """Drop every pending body (tests)."""
    _pending.clear()
    _replies.clear()


def is_valid_fetch_key(key: str) -> bool:
    """Whether ``key`` is 1 to ``MAX_FETCH_KEY_BYTES`` of ``[a-z0-9-]``.

    A name Windows keeps for a device (``con``, ``prn``, ``aux``, ``nul``,
    ``com0``-``com9``, ``lpt0``-``lpt9``) is refused on every platform.

    Args:
        key: Candidate key.

    Returns:
        ``True`` when the host accepts it.
    """
    return (
        isinstance(key, str)
        and 1 <= len(key) <= MAX_FETCH_KEY_BYTES
        and bool(_KEY.fullmatch(key))
        and not _WINDOWS_DEVICE.fullmatch(key)
    )


def _parse_content_range(value: str | None) -> tuple[int, int, int | None] | None:
    """Parse ``bytes start-end/total`` (or ``/*``).

    Only spaces and tabs around the value are dropped, and numbers are 1 to
    15 ASCII digits, as the TypeScript SDK reads them.

    Args:
        value: Header value.

    Returns:
        ``(start, end, total)`` or ``None`` when malformed.
    """
    if not value:
        return None
    m = _CONTENT_RANGE.fullmatch(value.strip(" \t"))
    if not m:
        return None
    start, end = int(m.group(1)), int(m.group(2))
    total = None if m.group(3) == "*" else int(m.group(3))
    if end < start or (total is not None and end >= total):
        return None
    return start, end, total


def _parse_unsatisfied_range(value: str | None) -> int | None:
    """Parse the ``bytes */<length>`` ``Content-Range`` of a ``416``.

    Args:
        value: Header value.

    Returns:
        The length, or ``None`` when malformed.
    """
    m = _UNSATISFIED_RANGE.fullmatch((value or "").strip(" \t"))
    return int(m.group(1)) if m else None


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


def answer_step(
    status: int,
    content_range: str | None,
    answer_validator: str | None,
    start_offset: int,
    validator: str | None = None,
) -> dict[str, Any]:
    """Decide what to do with a store's answer to a body request (sans-IO).

    The same rules as the TypeScript SDK's ``answerStep``, in order:

    1. For a resumed request, an answer whose validator differs from the
       reply's (both present) is another version of the file and fails.
    2. A ``416`` with ``Content-Range: bytes */<start_offset>`` for a resumed
       request is ``empty``: the host already holds the whole file.
    3. Only a ``200`` (from byte 0) or a ``206`` with a valid
       ``bytes start-end/total`` range carries a body; anything else fails.
       The ``bytes`` unit matches in any letter case.
    4. A ``206`` must run to the file's end (``end + 1 == total``, or a
       total of ``*``).
    5. A body from byte 0 for a resumed request whose validator equals the
       reply's (or neither has one) is the same file again: ``skip`` the
       bytes the host holds.
    6. Otherwise the body must start exactly at ``start_offset``.

    A ``206`` also states the ``length`` of what follows (after a skip): a
    body that ends sooner or runs longer is refused.

    Args:
        status: HTTP status.
        content_range: The ``Content-Range`` value as sent, or ``None``.
        answer_validator: The answer's validator (``response_validator``).
        start_offset: Offset the reply promised.
        validator: The file's validator in the reply, if any.

    Returns:
        ``{"kind": "body", "length"?: n}``,
        ``{"kind": "skip", "count": n, "length"?: m}``, ``{"kind": "empty"}``
        or ``{"kind": "fail", "message": why}``.
    """
    if (
        start_offset > 0
        and answer_validator is not None
        and validator is not None
        and answer_validator != validator
    ):
        return {"kind": "fail", "message": "store answered another version of the file"}
    if (
        status == 416
        and start_offset > 0
        and _parse_unsatisfied_range(content_range) == start_offset
    ):
        return {"kind": "empty"}
    begins = 0
    length: int | None = None
    if status == 206:
        parsed = _parse_content_range(content_range)
        if parsed is None:
            return {"kind": "fail", "message": "store answered HTTP 206 with a bad Content-Range"}
        if parsed[2] is not None and parsed[1] + 1 != parsed[2]:
            return {
                "kind": "fail",
                "message": f"store answered {content_range}, not the rest of the file",
            }
        begins = parsed[0]
        length = parsed[1] - parsed[0] + 1
    elif status != 200:
        return {"kind": "fail", "message": f"store answered HTTP {status}"}
    if begins == 0 and start_offset > 0 and answer_validator == validator:
        if length is None:
            return {"kind": "skip", "count": start_offset}
        if length < start_offset:
            return {
                "kind": "fail",
                "message": (
                    f"store answered {length} bytes, fewer than the {start_offset} the host holds"
                ),
            }
        return {"kind": "skip", "count": start_offset, "length": length - start_offset}
    if begins != start_offset:
        return {
            "kind": "fail",
            "message": f"store answered from byte {begins}, not the promised {start_offset}",
        }
    return {"kind": "body"} if length is None else {"kind": "body", "length": length}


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
        ``{"startOffset": ..., "body": <async callable>}``, and
        ``"validator"`` when one was given, to merge into a file.
    """
    held = fetch_resume(params, key)
    same = (held or {}).get("validator") == validator
    start = int(held["offset"]) if held and int(held.get("offset", 0)) > 0 and same else 0

    async def body() -> Any:
        request_headers = {
            k: v for k, v in (headers or {}).items() if k.lower() not in ("range", "if-range")
        }
        if start > 0:
            request_headers["range"] = f"bytes={start}-"
            if validator:
                request_headers["if-range"] = validator
        if fetch is not None:
            return await fetch(url, headers=request_headers)
        from js import fetch as js_fetch  # pragma: no cover - isolate only

        from .workerd import js

        return await js_fetch(url, js({"headers": request_headers}))  # pragma: no cover

    out: dict[str, Any] = {"startOffset": start, "body": body}
    if validator is not None:
        out["validator"] = validator
    return out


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
    checked: list[tuple[dict[str, Any], Opener]] = []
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
        checked.append((out, opener))
    # Every file checked; register the whole reply at once.
    ids = register_fetch_reply([opener for _, opener in checked])
    marked = [{**out, "body": {"fetchStream": i}} for (out, _), i in zip(checked, ids, strict=True)]
    return {**fetched, "files": marked}
