"""Streamed fetchTitle bodies: markers, Response metadata, resume, the drain."""

from __future__ import annotations

import asyncio
from typing import Any

import pytest

from bookclerk_plugin_sdk import fetch_stream as fs
from bookclerk_plugin_sdk.testkit import drain_fetch
from bookclerk_plugin_sdk.workerd import PluginError

BASE: dict[str, Any] = {"mediaKind": "audio", "chapters": [], "chapterKind": "tracks"}


class FakeResponse:
    """A response-like object: status, headers and bytes body."""

    def __init__(self, body: bytes, status: int = 200, headers: dict[str, str] | None = None):
        self.body = body
        self.status = status
        self.headers = {k.lower(): v for k, v in (headers or {}).items()}


def run(coro: Any) -> Any:
    return asyncio.run(coro)


def setup_function() -> None:
    fs.clear_fetch_streams()


def test_bodies_drain_in_order_and_lazy_ones_wait() -> None:
    calls: list[int] = []

    async def cover() -> FakeResponse:
        calls.append(1)
        return FakeResponse(b"jpeg", headers={"content-type": "image/jpeg"})

    out = run(
        drain_fetch(
            {
                **BASE,
                "files": [
                    {"key": "part-0001", "role": "part", "body": b"one"},
                    {"key": "cover", "role": "cover", "body": cover},
                ],
            }
        )
    )
    assert [(f.key, f.data) for f in out.files] == [("part-0001", b"one"), ("cover", b"jpeg")]
    assert calls == [1]


def test_markers_are_plain_and_open_once() -> None:
    marked = fs.prepare_fetch_reply(
        {**BASE, "files": [{"key": "whole", "role": "whole", "body": b"x"}]}
    )
    body = marked["files"][0]["body"]
    assert list(body) == ["fetchStream"]
    assert run(fs.open_fetch_stream(body["fetchStream"])) == b"x"
    with pytest.raises(PluginError, match="no such fetched file stream"):
        run(fs.open_fetch_stream(body["fetchStream"]))


def test_an_already_made_response_is_refused() -> None:
    with pytest.raises(PluginError, match="return a function"):
        fs.prepare_fetch_reply(
            {**BASE, "files": [{"key": "whole", "role": "whole", "body": FakeResponse(b"x")}]}
        )


def test_reading_one_file_keeps_the_rest_alive(monkeypatch: pytest.MonkeyPatch) -> None:
    now = [1000.0]
    monkeypatch.setattr(fs.time, "monotonic", lambda: now[0])
    marked = fs.prepare_fetch_reply(
        {
            **BASE,
            "files": [
                {"key": "a", "role": "part", "body": b"a"},
                {"key": "b", "role": "part", "body": b"b"},
                {"key": "c", "role": "part", "body": b"c"},
            ],
        }
    )
    now[0] += fs.FETCH_STREAM_TTL_SECONDS - 1
    run(fs.open_fetch_stream(marked["files"][0]["body"]["fetchStream"]))
    # A slow first file: hours later the rest is still there.
    now[0] += fs.FETCH_STREAM_READING_TTL_SECONDS - 1
    assert run(fs.open_fetch_stream(marked["files"][1]["body"]["fetchStream"])) == b"b"
    now[0] += fs.FETCH_STREAM_READING_TTL_SECONDS + 1
    with pytest.raises(PluginError, match="no such fetched file stream"):
        run(fs.open_fetch_stream(marked["files"][2]["body"]["fetchStream"]))


def test_bad_keys_and_failures_are_refused() -> None:
    for files in (
        [{"key": "Part 1", "role": "part", "body": b""}],
        [{"key": "a", "role": "part", "body": b""}, {"key": "a", "role": "part", "body": b""}],
        [{"key": f"p-{i}", "role": "part", "body": b""} for i in range(1025)],
    ):
        with pytest.raises(PluginError):
            fs.prepare_fetch_reply({**BASE, "files": files})
    assert fs.is_valid_fetch_key("x" * 64)
    assert not fs.is_valid_fetch_key("x" * 65)


def test_a_file_already_held_whole_reads_empty() -> None:
    def gone(length: int) -> Any:
        async def body() -> FakeResponse:
            return FakeResponse(b"", 416, {"content-range": f"bytes */{length}"})

        return body

    done = run(
        drain_fetch(
            {
                **BASE,
                "files": [{"key": "whole", "role": "whole", "startOffset": 10, "body": gone(10)}],
            }
        )
    )
    assert done.files[0].data == b""
    with pytest.raises(PluginError, match="HTTP 416"):
        run(
            drain_fetch(
                {
                    **BASE,
                    "files": [
                        {"key": "whole", "role": "whole", "startOffset": 4, "body": gone(10)}
                    ],
                }
            )
        )


def test_a_cut_drain_resumes_at_the_cut() -> None:
    full = b"0123456789"
    seen: list[str | None] = []

    async def fake_fetch(_url: str, headers: dict[str, str]) -> FakeResponse:
        rng = headers.get("range")
        seen.append(rng)
        if rng:
            start = int(rng.removeprefix("bytes=").rstrip("-"))
            return FakeResponse(full[start:], 206, {"content-range": f"bytes {start}-9/10"})
        return FakeResponse(full)

    params: dict[str, Any] = {"titleId": "t", "resume": []}
    first = run(
        drain_fetch(
            {
                **BASE,
                "files": [
                    {
                        "key": "whole",
                        "role": "whole",
                        **fs.resumable_body(params, "whole", "u", fetch=fake_fetch),
                    }
                ],
            },
            cut=("whole", 4),
        )
    )
    assert first.cut_at == "whole"
    assert first.resume == [{"key": "whole", "offset": 4}]
    retry = {"titleId": "t", "resume": first.resume}
    second = run(
        drain_fetch(
            {
                **BASE,
                "files": [
                    {
                        "key": "whole",
                        "role": "whole",
                        **fs.resumable_body(retry, "whole", "u", fetch=fake_fetch),
                    }
                ],
            }
        )
    )
    assert second.files[0].start_offset == 4
    assert first.files[0].data + second.files[0].data == full
    assert seen == [None, "bytes=4-"]
    changed = fs.resumable_body(
        {"resume": [{"key": "whole", "offset": 4, "validator": '"old"'}]},
        "whole",
        "u",
        validator='"new"',
    )
    assert changed["startOffset"] == 0


def test_the_registry_is_bounded() -> None:
    for _ in range(fs.MAX_PENDING_FETCH_STREAMS):
        fs.register_fetch_stream(lambda: b"")
    with pytest.raises(PluginError, match="waiting for the host"):
        fs.register_fetch_stream(lambda: b"")
