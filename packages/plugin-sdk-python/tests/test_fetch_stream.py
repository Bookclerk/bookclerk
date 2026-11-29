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
        [{"key": f"p-{i}", "role": "part", "body": b""} for i in range(fs.MAX_FETCHED_FILES + 1)],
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


def _full_reply() -> list[Any]:
    return [lambda: b"" for _ in range(fs.MAX_FETCHED_FILES)]


def test_the_registry_drops_unread_replies_and_refuses_only_when_reading() -> None:
    replies = fs.MAX_PENDING_FETCH_STREAMS // fs.MAX_FETCHED_FILES
    groups = [fs.register_fetch_reply(_full_reply()) for _ in range(replies)]
    extra = fs.register_fetch_reply(_full_reply())
    with pytest.raises(PluginError, match="no such fetched file stream"):
        run(fs.open_fetch_stream(groups[0][0]))
    for group in [*groups[1:], extra]:
        run(fs.open_fetch_stream(group[0]))
    with pytest.raises(PluginError, match="waiting for the host"):
        fs.register_fetch_reply(_full_reply())


def test_a_refused_reply_registers_nothing() -> None:
    with pytest.raises(PluginError, match="repeated"):
        fs.prepare_fetch_reply(
            {
                **BASE,
                "files": [
                    {"key": "a", "role": "part", "body": b"a"},
                    {"key": "a", "role": "part", "body": b"b"},
                ],
            }
        )
    assert fs._pending == {}


def test_opening_one_reply_renews_only_its_siblings(monkeypatch: pytest.MonkeyPatch) -> None:
    now = [1000.0]
    monkeypatch.setattr(fs.time, "monotonic", lambda: now[0])
    files = [
        {"key": "a", "role": "part", "body": b"1"},
        {"key": "b", "role": "part", "body": b"2"},
    ]
    a = fs.prepare_fetch_reply({**BASE, "files": files})
    b = fs.prepare_fetch_reply({**BASE, "files": files})
    now[0] += fs.FETCH_STREAM_TTL_SECONDS - 1
    run(fs.open_fetch_stream(a["files"][0]["body"]["fetchStream"]))
    now[0] += 2
    assert run(fs.open_fetch_stream(a["files"][1]["body"]["fetchStream"])) == b"2"
    with pytest.raises(PluginError, match="no such fetched file stream"):
        run(fs.open_fetch_stream(b["files"][1]["body"]["fetchStream"]))


def test_a_key_with_a_trailing_newline_is_refused() -> None:
    assert fs.is_valid_fetch_key("audio")
    assert not fs.is_valid_fetch_key("audio\n")


def test_resumable_body_replaces_caller_range_headers_in_any_case() -> None:
    sent: list[dict[str, str]] = []

    async def fake_fetch(_url: str, headers: dict[str, str]) -> FakeResponse:
        sent.append(headers)
        return FakeResponse(b"", 206, {"content-range": "bytes 4-9/10"})

    params = {"resume": [{"key": "whole", "offset": 4, "validator": '"v1"'}]}
    caller = {"Range": "bytes=0-", "If-Range": '"old"', "Authorization": "Bearer t"}
    out = fs.resumable_body(params, "whole", "https://x/a", caller, '"v1"', fetch=fake_fetch)
    assert out["validator"] == '"v1"'
    run(out["body"]())
    assert sent == [{"Authorization": "Bearer t", "range": "bytes=4-", "if-range": '"v1"'}]
    restart = fs.resumable_body(params, "whole", "https://x/a", caller, '"v2"', fetch=fake_fetch)
    run(restart["body"]())
    assert sent[1] == {"Authorization": "Bearer t"}


def test_short_ranges_skipped_prefixes_and_declared_sizes() -> None:
    def answer(body: bytes, status: int = 200, headers: dict[str, str] | None = None) -> Any:
        async def make() -> FakeResponse:
            return FakeResponse(body, status, headers)

        return make

    def drain(file: dict[str, Any]) -> Any:
        return run(drain_fetch({**BASE, "files": [{"key": "whole", "role": "whole", **file}]}))

    short = {"startOffset": 4, "body": answer(b"456", 206, {"content-range": "bytes 4-6/10"})}
    with pytest.raises(PluginError, match="not the rest of the file"):
        drain(short)
    # A store that ignores Range for the same file: the held prefix is skipped.
    same = {"startOffset": 4, "body": answer(b"0123456789")}
    assert drain(same).files[0].data == b"456789"
    other = {
        "startOffset": 4,
        "validator": '"v1"',
        "body": answer(b"0123456789", 200, {"etag": '"v2"'}),
    }
    with pytest.raises(PluginError, match="not the promised 4"):
        drain(other)
    with pytest.raises(PluginError, match="declared size 5"):
        drain({"size": 5, "body": b"abc"})


def test_a_cut_drain_leaves_nothing_registered() -> None:
    files = [{"key": f"p-{i}", "role": "part", "body": b"x"} for i in range(3)]
    done = run(drain_fetch({**BASE, "files": files}, cut=("p-0", 0)))
    assert done.cut_at == "p-0"
    assert fs._pending == {}
