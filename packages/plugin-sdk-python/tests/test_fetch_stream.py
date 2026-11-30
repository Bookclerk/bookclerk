"""Streamed fetchTitle bodies: markers, Response metadata, resume, the drain."""

from __future__ import annotations

import asyncio
import json
import os
import random
from pathlib import Path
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


def test_reading_one_file_keeps_the_rest_until_released(monkeypatch: pytest.MonkeyPatch) -> None:
    now = [1000.0]
    monkeypatch.setattr(fs.time, "monotonic", lambda: now[0])
    files = [
        {"key": "a", "role": "part", "body": b"a"},
        {"key": "b", "role": "part", "body": b"b"},
        {"key": "c", "role": "part", "body": b"c"},
    ]
    marked = fs.prepare_fetch_reply({**BASE, "files": files})
    unread = fs.prepare_fetch_reply({**BASE, "files": files})
    now[0] += fs.FETCH_STREAM_TTL_SECONDS - 1
    run(fs.open_fetch_stream(marked["files"][0]["body"]["fetchStream"]))
    # A slow first file: three days later the rest is still there.
    now[0] += 3 * 24 * 60 * 60
    assert run(fs.open_fetch_stream(marked["files"][1]["body"]["fetchStream"])) == b"b"
    with pytest.raises(PluginError, match="no such fetched file stream"):
        run(fs.open_fetch_stream(unread["files"][0]["body"]["fetchStream"]))
    # The host lets go of the last file unopened (forwarded by the adapter).
    fs.release_fetch_streams([marked["files"][2]["body"]["fetchStream"]])
    with pytest.raises(PluginError, match="no such fetched file stream"):
        run(fs.open_fetch_stream(marked["files"][2]["body"]["fetchStream"]))


def test_a_body_that_fails_to_open_drops_the_rest_of_its_reply() -> None:
    def failing() -> bytes:
        raise PluginError("unavailable", "store refused")

    rounds = 3 * (fs.MAX_PENDING_FETCH_STREAMS // fs.MAX_FETCHED_FILES)
    for _ in range(rounds):
        first = fs.register_fetch_reply([failing] * fs.MAX_FETCHED_FILES)[0]
        with pytest.raises(PluginError, match="store refused"):
            run(fs.open_fetch_stream(first))
    later = fs.register_fetch_reply(_full_reply())
    assert run(fs.open_fetch_stream(later[0])) == b""


def test_a_reply_refused_for_room_drops_nothing() -> None:
    replies = fs.MAX_PENDING_FETCH_STREAMS // fs.MAX_FETCHED_FILES
    for group in [fs.register_fetch_reply(_full_reply()) for _ in range(replies)]:
        run(fs.open_fetch_stream(group[0]))
    unread = fs.register_fetch_reply([lambda: b"kept", lambda: b"kept"])
    with pytest.raises(PluginError, match="waiting for the host"):
        fs.register_fetch_reply(_full_reply())
    assert [run(fs.open_fetch_stream(i)) for i in unread] == [b"kept", b"kept"]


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
    for device in ("con", "nul", "com1", "lpt9"):
        assert not fs.is_valid_fetch_key(device)
    assert fs.is_valid_fetch_key("com10")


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
    with pytest.raises(PluginError, match="another version of the file"):
        drain(other)
    # A 206 at the promised offset, or a 416 for the held length, from
    # another version is refused too; the same version is not.
    newer = answer(b"456789", 206, {"content-range": "bytes 4-9/10", "etag": '"v2"'})
    with pytest.raises(PluginError, match="another version of the file"):
        drain({"startOffset": 4, "validator": '"v1"', "body": newer})
    done = answer(b"", 416, {"content-range": "bytes */4", "etag": '"v2"'})
    with pytest.raises(PluginError, match="another version of the file"):
        drain({"startOffset": 4, "validator": '"v1"', "body": done})
    same_version = answer(b"456789", 206, {"content-range": "Bytes 4-9/10", "etag": '"v1"'})
    assert drain({"startOffset": 4, "validator": '"v1"', "body": same_version}).files[0].data == (
        b"456789"
    )
    # A 206 body shorter or longer than its stated range is refused.
    with pytest.raises(PluginError, match="3 of the 6 bytes it promised"):
        drain({"startOffset": 4, "body": answer(b"456", 206, {"content-range": "bytes 4-9/10"})})
    with pytest.raises(PluginError, match="more than the 6 bytes"):
        drain(
            {"startOffset": 4, "body": answer(b"4567890", 206, {"content-range": "bytes 4-9/10"})}
        )
    with pytest.raises(PluginError, match="declared size 5"):
        drain({"size": 5, "body": b"abc"})
    # Like the host, a body past its declared size is the guest's error.
    with pytest.raises(PluginError, match="longer than its declared size 2") as longer:
        drain({"size": 2, "body": b"abc"})
    assert longer.value.code == "invalid_params"


def test_cut_drains_check_the_declared_size_like_the_host() -> None:
    def drain(file: dict[str, Any], cut: tuple[str, int]) -> Any:
        whole = {"key": "whole", "role": "whole", **file}
        return run(drain_fetch({**BASE, "files": [whole]}, cut=cut))

    # A positive cut inside the size still refuses a body past it.
    with pytest.raises(PluginError, match="longer than its declared size 2") as longer:
        drain({"size": 2, "body": b"abc"}, ("whole", 1))
    assert longer.value.code == "invalid_params"
    # A body within its size is cut as asked.
    assert drain({"size": 3, "body": b"abc"}, ("whole", 1)).files[0].data == b"a"
    # A zero cut reads nothing, so checks nothing about the body.
    assert drain({"size": 2, "body": b"abc"}, ("whole", 0)).cut_at == "whole"

    # Not even a response the body check would refuse (a short 206) is read.
    async def short() -> FakeResponse:
        return FakeResponse(b"4", 206, {"content-range": "bytes 4-9/10"})

    zero = drain({"startOffset": 4, "body": short}, ("whole", 0))
    assert zero.cut_at == "whole"
    assert zero.files[0].data == b""
    with pytest.raises(PluginError, match="1 of the 6 bytes it promised"):
        drain({"startOffset": 4, "body": short}, ("whole", 1))

    # Nor is the body opened at all.
    async def broken() -> bytes:
        raise PluginError("unavailable", "store down")

    assert drain({"body": broken}, ("whole", 0)).cut_at == "whole"
    # A body that ends before the cut is checked like any other.
    with pytest.raises(PluginError, match="ended at byte 2, not its declared size 3"):
        drain({"size": 3, "body": b"ab"}, ("whole", 5))
    # A body cannot start past the size it declares, cut or not.
    with pytest.raises(PluginError, match="past its declared size 2"):
        drain({"size": 2, "startOffset": 3, "body": b""}, ("whole", 0))


def test_a_cut_drain_leaves_nothing_registered() -> None:
    files = [{"key": f"p-{i}", "role": "part", "body": b"x"} for i in range(3)]
    done = run(drain_fetch({**BASE, "files": files}, cut=("p-0", 0)))
    assert done.cut_at == "p-0"
    assert fs._pending == {}


# The store-answer boundary (`fetch_answer` in docs/contributing/fuzzing.md).
# The repository root is found by a marker, never a fixed depth.
REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
ANSWER_CORPUS = REPO_ROOT / "fuzz" / "corpus" / "fetch_answer"


def _trim(value: str) -> str:
    """Drop spaces and tabs from both ends, one character at a time."""
    a, b = 0, len(value)
    while a < b and value[a] in (" ", "\t"):
        a += 1
    while b > a and value[b - 1] in (" ", "\t"):
        b -= 1
    return value[a:b]


def _is_digits(text: str) -> bool:
    """Whether ``text`` is 1 to 15 ASCII digits."""
    return 1 <= len(text) <= 15 and all("0" <= c <= "9" for c in text)


def _ascii_lower(text: str) -> str:
    """``text`` with only ASCII ``A``-``Z`` lowered (no Unicode case folding)."""
    return "".join(chr(ord(c) + 32) if "A" <= c <= "Z" else c for c in text)


def _oracle_range(value: str | None) -> tuple[int, int, int | None] | None:
    """An independent reading of ``bytes start-end/total`` by splitting."""
    if not value:
        return None
    v = _trim(value)
    if _ascii_lower(v[:6]) != "bytes ":
        return None
    parts = v[6:].split("/")
    if len(parts) != 2:
        return None
    span = parts[0].split("-")
    if len(span) != 2 or not _is_digits(span[0]) or not _is_digits(span[1]):
        return None
    if parts[1] != "*" and not _is_digits(parts[1]):
        return None
    start, end = int(span[0]), int(span[1])
    total = None if parts[1] == "*" else int(parts[1])
    if end < start or (total is not None and end >= total):
        return None
    return start, end, total


def _oracle(case: dict[str, Any]) -> dict[str, Any]:
    """The step the rules give, worked out without regular expressions."""
    status, offset = case["status"], case["startOffset"]
    ours, theirs = case["validator"], case["answerValidator"]
    if offset > 0 and ours is not None and theirs is not None and ours != theirs:
        return {"kind": "fail"}
    if status == 416 and offset > 0:
        v = _trim(case["contentRange"] or "")
        if _ascii_lower(v[:8]) == "bytes */" and _is_digits(v[8:]) and int(v[8:]) == offset:
            return {"kind": "empty"}
    begins = 0
    length = None
    if status == 206:
        parsed = _oracle_range(case["contentRange"])
        if parsed is None or (parsed[2] is not None and parsed[1] + 1 != parsed[2]):
            return {"kind": "fail"}
        begins = parsed[0]
        length = parsed[1] - parsed[0] + 1
    elif status != 200:
        return {"kind": "fail"}
    if begins == 0 and offset > 0 and theirs == ours:
        if length is None:
            return {"kind": "skip", "count": offset}
        if length < offset:
            return {"kind": "fail"}
        return {"kind": "skip", "count": offset, "length": length - offset}
    if begins != offset:
        return {"kind": "fail"}
    return {"kind": "body"} if length is None else {"kind": "body", "length": length}


def _step(case: dict[str, Any]) -> dict[str, Any]:
    """Run ``answer_step`` on a corpus-shaped case."""
    return fs.answer_step(
        case["status"],
        case["contentRange"],
        case["answerValidator"],
        case["startOffset"],
        case["validator"],
    )


def _same(got: dict[str, Any], want: dict[str, Any]) -> bool:
    """Whether two steps agree (kind, count for a skip, and stated length)."""
    return (
        got["kind"] == want["kind"]
        and (want["kind"] != "skip" or got["count"] == want["count"])
        and got.get("length") == want.get("length")
    )


def _seeds() -> list[dict[str, Any]]:
    """Every seed of the shared corpus, with its file name."""
    return [
        {"name": path.name, **json.loads(path.read_text(encoding="utf-8"))}
        for path in sorted(ANSWER_CORPUS.glob("*.json"))
    ]


def test_answer_corpus_seeds_give_their_named_step() -> None:
    seeds = _seeds()
    assert len(seeds) >= 25, "fetch_answer corpus is incomplete"
    for seed in seeds:
        got = _step(seed)
        assert got["kind"] == seed["step"], seed["name"]
        if seed["step"] == "skip":
            assert got["count"] == seed["count"], seed["name"]
        assert got.get("length") == seed.get("length"), seed["name"]
        assert _same(got, _oracle(seed)), seed["name"]
    # The fixed corpus covers every step, so a short random run need not.
    assert {_step(seed)["kind"] for seed in seeds} == {"body", "empty", "fail", "skip"}


def test_random_answers_match_an_independent_reading() -> None:
    # FUZZ_SEED picks another run and FUZZ_ITERATIONS its length; the
    # defaults repeat on every pull request.
    rng = random.Random(int(os.environ.get("FUZZ_SEED", "20261129")))
    seeds = _seeds()
    alphabet = list("019-/* \tbBsS+e.") + ["\n", "\u0661", "\u0663", "\x1c", "\u00a0", "\u017f"]

    def mutate(text: str) -> str:
        chars = list(text)
        for _ in range(rng.randrange(1, 5)):
            at = rng.randrange(len(chars) + 1)
            op = rng.randrange(3)
            if op == 0:
                chars.insert(at, rng.choice(alphabet))
            elif op == 1 and at < len(chars):
                del chars[at]
            elif at < len(chars):
                chars[at] = rng.choice(alphabet)
        return "".join(chars)

    validators = [None, '"a"', '"b"']
    kinds: set[str] = set()
    iterations = int(os.environ.get("FUZZ_ITERATIONS", "20000"))
    for _ in range(iterations):
        seed = rng.choice(seeds)
        offsets = [0, 1, 5, 9, 10, 100, 999999999999998, seed["startOffset"]]
        off = rng.choice(offsets)
        ranges = [
            seed["contentRange"],
            f"bytes {rng.randrange(12)}-{rng.randrange(12)}/{rng.randrange(14)}",
            f"bytes */{rng.randrange(12)}",
            f"bytes */{off}",
            f"bytes {off}-{off + rng.randrange(3)}/{off + rng.randrange(4)}",
            f"bytes 0-{off + rng.randrange(3)}/{rng.choice(['*', str(off + rng.randrange(4))])}",
        ]
        content_range = rng.choice(ranges)
        if content_range is not None and rng.randrange(2) == 0:
            content_range = mutate(content_range)
        case = {
            "status": rng.choice([200, 206, 206, 416, 403, 500, 0])
            if rng.randrange(3) == 0
            else seed["status"],
            "contentRange": content_range,
            "answerValidator": rng.choice(validators),
            "startOffset": rng.choice(offsets) if rng.randrange(4) == 0 else off,
            "validator": rng.choice(validators),
        }
        got, want = _step(case), _oracle(case)
        assert _same(got, want), (case, got, want)
        if got["kind"] == "fail":
            assert isinstance(got["message"], str)
        kinds.add(got["kind"])
    # A full-length run should still reach every step; a short replay only
    # compares what it draws.
    if iterations >= 10000:
        assert kinds == {"body", "empty", "fail", "skip"}
