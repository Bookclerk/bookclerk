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
    _header,
    answer_step,
    open_fetch_stream,
    prepare_fetch_reply,
    release_fetch_streams,
    response_validator,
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


def _bytes_of(value: Any, start_offset: int, validator: str | None = None) -> bytes:
    """The bytes of an opened body, checking a response-like one.

    A ``200`` for a body promised from a later offset is the whole file
    again; when it is the same file (its validator equal to the reply's, or
    neither has one) the bytes the host holds are skipped, as the runtime
    does.

    Args:
        value: The opened body.
        start_offset: Offset the reply promised.
        validator: The file's validator in the reply, if any.

    Returns:
        The body bytes.

    Raises:
        PluginError: ``unavailable`` on an HTTP failure or offset mismatch.
    """
    if isinstance(value, (bytes, bytearray)):
        return bytes(value)
    step = answer_step(
        int(value.status),
        _header(value, "content-range"),
        response_validator(value),
        start_offset,
        validator,
    )
    if step["kind"] == "empty":
        return b""
    if step["kind"] == "fail":
        raise PluginError("unavailable", step["message"])
    body = bytes(value.body)
    if step["kind"] == "skip":
        if len(body) < step["count"]:
            raise PluginError(
                "unavailable", f"store sent {len(body)} of the {step['count']} bytes the host holds"
            )
        body = body[step["count"] :]
    length = step.get("length")
    if length is not None and len(body) < length:
        raise PluginError(
            "unavailable", f"store sent {len(body)} of the {length} bytes it promised"
        )
    if length is not None and len(body) > length:
        raise PluginError("unavailable", f"store sent more than the {length} bytes it promised")
    return body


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
    try:
        return await _drain_marked(marked, cut)
    finally:
        # Whatever the drain did not open is released, so a cut or failed
        # drain leaves nothing registered.
        release_fetch_streams([file["body"]["fetchStream"] for file in marked["files"]])


async def _drain_marked(marked: dict[str, Any], cut: tuple[str, int] | None) -> DrainedFetch:
    """Read a marked reply's bodies in order, as the host does.

    Args:
        marked: The prepared reply.
        cut: ``(key, after_bytes)`` to stop reading that file and the drain there.

    Returns:
        What was read.

    Raises:
        PluginError: As :func:`drain_fetch`.
    """
    out = DrainedFetch()
    for file in marked["files"]:
        start = int(file["startOffset"])
        size = file.get("size")
        if size is not None and start > int(size):
            # Like the host: a body cannot start past the size it declares.
            raise PluginError(
                "invalid_params",
                f"fetched file {file['key']} starts at byte {start}, past its declared size {size}",
            )
        cut_here = cut is not None and cut[0] == file["key"]
        # A zero cut ends the drain before the body is opened, so it reads
        # and checks nothing (the caller releases the unopened marker); any
        # other read is checked against the declared size before it is cut,
        # as the host checks each chunk before writing it.
        zero_cut = cut_here and cut is not None and cut[1] <= 0
        if zero_cut:
            data = b""
        else:
            opened = await open_fetch_stream(file["body"]["fetchStream"])
            data = _bytes_of(opened, start, file.get("validator"))
        if not zero_cut and size is not None and start + len(data) > int(size):
            # Like the host: a body past its declared size is the guest's error.
            raise PluginError(
                "invalid_params",
                f"fetched file {file['key']} is longer than its declared size {size}",
            )
        # A cut is marked only where the drain reaches it: a body that ends
        # first is checked like any other.
        if cut_here and cut is not None and len(data) >= cut[1]:
            data = data[: max(0, cut[1])]
            out.cut_at = file["key"]
        if out.cut_at is None and size is not None and start + len(data) != int(size):
            raise PluginError(
                "unavailable",
                f"fetched file {file['key']} ended at byte {start + len(data)}, "
                f"not its declared size {size}",
            )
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
