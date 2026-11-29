"""A fake host drain for storefront tests.

Runs a ``fetchTitle`` reply through the same checks and registry as the
runtime, then reads every body in list order the way the host does,
optionally cutting one mid-stream so a test can exercise
``params["resume"]``. Matches the TypeScript SDK's ``drainTestFetch``.

Outside an isolate a body must open to ``bytes`` or a response-like object
whose ``body`` is ``bytes`` (the shape the tests fake).
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

from .fetch_stream import (
    _response_ends_at,
    open_fetch_stream,
    prepare_fetch_reply,
    response_start,
)
from .workerd import PluginError


@dataclass
class DrainedFile:
    """One drained file."""

    key: str
    """The file's key."""
    role: str
    """Its role."""
    start_offset: int
    """Where its body began."""
    size: int | None
    """Its declared total length, when given."""
    validator: str | None
    """Its validator, when given."""
    data: bytes
    """The bytes read (from ``start_offset``)."""


@dataclass
class DrainedFetch:
    """What :func:`drain_fetch` read."""

    files: list[DrainedFile] = field(default_factory=list)
    """Files read, in order (a cut file holds only the bytes before the cut)."""
    cut_at: str | None = None
    """The key the drain was cut at, if any."""
    resume: list[dict[str, Any]] = field(default_factory=list)
    """The resume list a host would send on the next attempt."""


def _bytes_of(value: Any, start_offset: int) -> bytes:
    """The bytes of an opened body, checking a response-like one.

    Args:
        value: The opened body.
        start_offset: Offset the reply promised.

    Returns:
        The body bytes.

    Raises:
        PluginError: ``unavailable`` on an HTTP failure or offset mismatch.
    """
    if isinstance(value, (bytes, bytearray)):
        return bytes(value)
    if _response_ends_at(value, start_offset):
        return b""
    begins = response_start(value)
    if begins is None:
        raise PluginError("unavailable", f"store answered HTTP {value.status}")
    if begins != start_offset:
        raise PluginError(
            "unavailable", f"store answered from byte {begins}, not the promised {start_offset}"
        )
    return bytes(value.body)


async def drain_fetch(fetched: dict[str, Any], cut: tuple[str, int] | None = None) -> DrainedFetch:
    """Drain a ``fetchTitle`` reply like the host.

    Args:
        fetched: What the storefront's ``fetchTitle`` returned.
        cut: ``(key, after_bytes)`` to stop reading that file and the drain there.

    Returns:
        Every file read and the resume list for a retry.

    Raises:
        PluginError: Whatever the runtime would refuse.
    """
    marked = prepare_fetch_reply(fetched)
    out = DrainedFetch()
    for file in marked["files"]:
        start = int(file["startOffset"])
        data = _bytes_of(await open_fetch_stream(file["body"]["fetchStream"]), start)
        if cut is not None and cut[0] == file["key"]:
            data = data[: cut[1]]
            out.cut_at = file["key"]
        out.files.append(
            DrainedFile(
                key=file["key"],
                role=file["role"],
                start_offset=start,
                size=file.get("size"),
                validator=file.get("validator"),
                data=data,
            )
        )
        entry: dict[str, Any] = {"key": file["key"], "offset": start + len(data)}
        if file.get("validator"):
            entry["validator"] = file["validator"]
        out.resume.append(entry)
        if out.cut_at is not None:
            break
    return out
