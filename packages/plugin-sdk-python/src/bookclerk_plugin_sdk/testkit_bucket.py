"""In-memory ``[[buckets]]`` bindings for plugin tests.

They check keys by the rules the host runs and refuse what the host refuses
(a byte range past the object, a body that is not its declared length), so
code that passes against them does not first meet those errors on a deployed
host. The TypeScript testkit's ``createTestBucket`` and the Rust testkit's
``TestBucket`` behave the same way; all three are held to one set of cases
with the host's own binding.

Example:
    >>> from pathlib import Path
    >>> from bookclerk_plugin_sdk.testkit import create_test_buckets
    >>> env = {**create_test_buckets(Path("plugin.toml").read_text())}
    >>> env["FILES"].snapshot()  # what the plugin stored
    {}
"""

from __future__ import annotations

import hashlib
import re
import time
import unicodedata
from collections.abc import AsyncIterator, Callable
from dataclasses import dataclass
from typing import Any, Literal

from ._abi import MAX_LIST_PAGE
from .tools import read_manifest_text, validate_manifest
from .workerd import PluginError

TestBucketOperation = Literal["head", "list", "get", "put", "delete"]
"""Operations a test can make fail once with :meth:`TestBucket.fail_next`."""

_MAX_BUCKET_KEY_BYTES = 1024
"""Longest key or list prefix, in UTF-8 bytes (R2's object-key limit)."""

_RESERVED_KEY_SEGMENT = re.compile(r"\.bookclerk-meta\.json[. ]*\Z", re.ASCII | re.IGNORECASE)
"""End of the names a destination keeps for itself, in any ASCII case and with
the dots and spaces Windows would drop."""

_MAX_BUCKET_CURSOR_BYTES = 4096
"""Longest list cursor the host's bucket route forwards, in bytes."""

_READ_CHUNK_BYTES = 64 * 1024
"""Largest chunk of a read, as the host streams it."""


@dataclass
class _StoredObject:
    """One stored object.

    Attributes:
        data: The object's bytes.
        content_type: MIME type it was written with, or ``None``.
        modified_at_ms: When it was written, in milliseconds since the Unix
            epoch.
    """

    data: bytes
    content_type: str | None
    modified_at_ms: int

    def entry(self, key: str) -> dict[str, Any]:
        """Describe the object as a listing does.

        Args:
            key: Its key.

        Returns:
            ``{"key", "size", "etag", "modifiedAtMs"}``.
        """
        return {
            "key": key,
            "size": len(self.data),
            "etag": _digest(self.data),
            "modifiedAtMs": self.modified_at_ms,
        }

    def metadata(self, key: str) -> dict[str, Any]:
        """Describe the object as ``head`` does.

        Args:
            key: Its key.

        Returns:
            :meth:`entry` plus ``contentType``, when it has one.
        """
        out = self.entry(key)
        if self.content_type:
            out["contentType"] = self.content_type
        return out


def _invalid(message: str) -> PluginError:
    """Build the error the host answers for a refused argument.

    Args:
        message: What was wrong.

    Returns:
        The error to raise.
    """
    return PluginError.from_wire("invalid_params", message)


def _digest(data: bytes) -> str:
    """Hash bytes.

    Args:
        data: What to hash.

    Returns:
        Lowercase hex SHA-256.
    """
    return hashlib.sha256(data).hexdigest()


def _check_name(what: Literal["key", "list prefix"], text: str) -> None:
    """Check a key, or the prefix of a listing, the way the host does.

    Args:
        what: Which of the two; a list prefix may be empty and may end part
            way through a segment.
        text: The text the plugin sent.

    Raises:
        PluginError: ``invalid_params`` when it is too long, or has an empty
            or dot segment, a backslash or a control character, or is a key
            with a segment a destination keeps for itself.
    """
    if not isinstance(text, str):
        raise _invalid(f"bucket {what} must be a string")
    if what == "key" and not text:
        raise _invalid("bucket key is empty")
    if len(text.encode("utf-8")) > _MAX_BUCKET_KEY_BYTES:
        raise _invalid(f"bucket {what} is longer than {_MAX_BUCKET_KEY_BYTES} bytes")
    if any(char == "\\" or unicodedata.category(char) == "Cc" for char in text):
        raise _invalid(f"bucket {what} holds a backslash or a control character")
    segments = text.split("/")
    if what == "list prefix" and not segments[-1]:
        segments.pop()
    if any(segment in ("", ".", "..") for segment in segments):
        raise _invalid(f"bucket {what} has an empty or dot segment")
    if what == "key" and any(_RESERVED_KEY_SEGMENT.search(segment) for segment in segments):
        raise _invalid("bucket key has a segment ending in the reserved .bookclerk-meta.json")


def _window(data: bytes, offset: int | None, length: int | None) -> bytes:
    """Pick the bytes a ranged read answers.

    Args:
        data: The whole object.
        offset: First byte to read.
        length: Bytes to read, to the end when ``None``.

    Returns:
        The selected bytes.

    Raises:
        PluginError: ``invalid_params`` for an empty window or one past the
            object.
    """
    if offset is None and length is None:
        return data
    # Below zero counts as zero, as in the binding on a host.
    start = max(0, int(offset or 0))
    end = len(data) if length is None else start + max(0, int(length))
    if start > len(data) or end > len(data) or (length is not None and end == start):
        raise _invalid(
            f"bucket range (offset {offset}, length {length}) is empty or past the "
            f"object's {len(data)} bytes"
        )
    return data[start:end]


async def _chunks(data: bytes) -> AsyncIterator[bytes]:
    """Stream ``data`` in chunks no larger than the host's.

    Args:
        data: What to stream.

    Yields:
        Each non-empty chunk, in order.
    """
    for at in range(0, len(data), _READ_CHUNK_BYTES):
        yield data[at : at + _READ_CHUNK_BYTES]


class TestBucket:
    """A ``Bucket`` held in memory that answers as the host's does.

    A list cursor is opaque and stands for the last key of its page: once
    that key is deleted the cursor answers ``invalid_cursor``, as on a
    local-disk destination, so a plugin that deletes while it lists has to
    start over.
    """

    __test__ = False  # not a pytest test class

    def __init__(self, *, now: Callable[[], int] | None = None) -> None:
        """Start empty.

        Args:
            now: Clock in milliseconds since the Unix epoch.
        """
        self._now = now or (lambda: int(time.time() * 1000))
        self._objects: dict[str, _StoredObject] = {}
        self._failures: dict[str, PluginError] = {}

    def fail_next(self, op: TestBucketOperation, error: PluginError) -> None:
        """Make the next call of ``op`` raise ``error`` instead of running.

        Args:
            op: The operation.
            error: What it raises, such as ``unavailable`` for a destination
                that is not deployed.
        """
        self._failures[op] = error

    def snapshot(self) -> dict[str, bytes]:
        """Return every object's bytes, for assertions.

        Returns:
            Key to bytes, in key order.
        """
        return {key: self._objects[key].data for key in sorted(self._objects)}

    def _failure(self, op: TestBucketOperation) -> None:
        """Raise the failure queued for ``op``, when there is one.

        Args:
            op: The operation about to run.
        """
        err = self._failures.pop(op, None)
        if err is not None:
            raise err

    async def head(self, key: str) -> dict[str, Any] | None:
        """Metadata for one key.

        Args:
            key: Key inside the bucket.

        Returns:
            ``{"key", "size", "contentType"?, "etag", "modifiedAtMs"}``, or
            ``None`` when the key does not exist.
        """
        self._failure("head")
        _check_name("key", key)
        found = self._objects.get(key)
        return None if found is None else found.metadata(key)

    async def list(self, *, prefix: str = "", cursor: str = "", limit: int = 0) -> dict[str, Any]:
        """List keys in lexical order, one page at a time.

        Args:
            prefix: Only keys starting with this prefix (may end mid-segment).
            cursor: ``nextCursor`` from the previous page.
            limit: Most keys to return (``MAX_LIST_PAGE`` when 0).

        Returns:
            ``{"objects": [{"key", "size", ...}], "nextCursor"?: str}``.

        Raises:
            PluginError: ``invalid_params`` for a limit over ``MAX_LIST_PAGE``,
                ``invalid_cursor`` for a cursor whose key is gone.
        """
        self._failure("list")
        _check_name("list prefix", prefix)
        limit = max(0, int(limit))
        if len(cursor.encode("utf-8")) > _MAX_BUCKET_CURSOR_BYTES:
            raise _invalid(f"bucket list cursor is longer than {_MAX_BUCKET_CURSOR_BYTES} bytes")
        if limit > MAX_LIST_PAGE:
            raise _invalid(f"bucket list limit of {limit} exceeds {MAX_LIST_PAGE}")
        after = ""
        if cursor:
            named = (key for key in self._objects if _digest(key.encode("utf-8")) == cursor)
            after = next(named, "")
            if not after:
                raise PluginError.from_wire(
                    "invalid_cursor", "list cursor is not valid; list again from the start"
                )
        keys = sorted(key for key in self._objects if key.startswith(prefix) and key > after)
        page = keys[: limit or MAX_LIST_PAGE]
        out: dict[str, Any] = {"objects": [self._objects[key].entry(key) for key in page]}
        if len(page) < len(keys):
            out["nextCursor"] = _digest(page[-1].encode("utf-8"))
        return out

    async def get(
        self, key: str, *, offset: int | None = None, length: int | None = None
    ) -> dict[str, Any]:
        """Stream one object, or a byte range of it.

        Args:
            key: Key inside the bucket.
            offset: First byte to read.
            length: Bytes to read from ``offset``.

        Returns:
            ``{"meta": {"key", "size", ...}, "body": AsyncIterator[bytes]}``.

        Raises:
            PluginError: ``not_found`` when the key does not exist,
                ``invalid_params`` for a range past the object.
        """
        self._failure("get")
        _check_name("key", key)
        found = self._objects.get(key)
        if found is None:
            raise PluginError.from_wire("not_found", "bucket object not found")
        meta = found.metadata(key)
        # A read's answer carries no modification time on a host.
        del meta["modifiedAtMs"]
        return {"meta": meta, "body": _chunks(_window(found.data, offset, length))}

    async def put(
        self,
        key: str,
        body: bytes | str | AsyncIterator[bytes],
        *,
        content_type: str | None = None,
        content_length: int | None = None,
    ) -> dict[str, Any]:
        """Write one object, replacing any previous one.

        Args:
            key: Key inside the bucket.
            body: ``bytes``, ``str`` (UTF-8) or an async iterator of ``bytes``.
            content_type: MIME type to store with the object.
            content_length: Exact length, when known ahead of a stream.

        Returns:
            ``{"key", "bytesWritten", "etag"}``.

        Raises:
            PluginError: ``invalid_params`` when the body is not
                ``content_length`` bytes long.
        """
        self._failure("put")
        _check_name("key", key)
        if isinstance(body, str):
            data = body.encode("utf-8")
        elif isinstance(body, (bytes, bytearray, memoryview)):
            data = bytes(body)
        else:
            data = b"".join([bytes(chunk) async for chunk in body])
        if content_length is not None and int(content_length) != len(data):
            raise _invalid("the object body did not match its declared length")
        self._objects[key] = _StoredObject(data, content_type or None, self._now())
        return {"key": key, "bytesWritten": len(data), "etag": _digest(data)}

    async def delete(self, key: str) -> None:
        """Delete one key; a missing key is not an error.

        Args:
            key: Key inside the bucket.
        """
        self._failure("delete")
        _check_name("key", key)
        self._objects.pop(key, None)


def create_test_buckets(
    plugin_toml: str, *, now: Callable[[], int] | None = None
) -> dict[str, TestBucket]:
    """Create an empty :class:`TestBucket` for each ``[[buckets]]`` row of a manifest.

    Args:
        plugin_toml: The text of the plugin's ``plugin.toml``.
        now: Clock every bucket gets, in milliseconds since the Unix epoch.

    Returns:
        The buckets by binding name; empty when the manifest declares none.

    Raises:
        ValueError: When the host would refuse the manifest.
    """
    manifest, _ = read_manifest_text(plugin_toml)
    validate_manifest(manifest)
    return {str(row["binding"]): TestBucket(now=now) for row in manifest.get("buckets") or []}


__all__ = ["TestBucket", "TestBucketOperation", "create_test_buckets"]
