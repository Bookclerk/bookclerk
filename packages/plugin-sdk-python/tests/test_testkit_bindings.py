"""The testkit's in-memory ``KV``, ``WEBHOOKS`` and bucket bindings hold the host's limits.

The TypeScript testkit's bindings are checked against the same cases
(``scripts/test-testkit-bindings.mjs``).
"""

from __future__ import annotations

import inspect
import json
import unittest
from collections.abc import AsyncIterator
from datetime import datetime
from pathlib import Path
from typing import Any

from bookclerk_plugin_sdk.testkit import TestBucket, TestKv, TestWebhooks, create_test_buckets
from bookclerk_plugin_sdk.workerd import Bucket, PluginError

REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
_BUCKET_CASES = REPO_ROOT / "crates/bookclerk-plugin-abi/fixtures/bucket/cases.json"
"""Cases the host's own bucket binding and the other SDKs' fakes run too."""


class _Case(unittest.IsolatedAsyncioTestCase):
    """Shared assertion."""

    async def _rejects(self, run: Any, code: str) -> None:
        """Assert awaiting ``run()`` raises a plugin error of ``code``.

        Args:
            run: Returns the awaitable.
            code: The expected code.
        """
        with self.assertRaises(PluginError) as ctx:
            await run()
        self.assertEqual(ctx.exception.code, code)


class TestKvTest(_Case):
    """``TestKv``."""

    async def test_values_expiry_listing_and_limits(self) -> None:
        """Values, metadata, expiry, listing, limits and one-shot failures."""
        clock = [1_000_000]
        kv = TestKv(max_value_bytes=16, max_keys=3, now=lambda: clock[0])
        self.assertIsNone(await kv.get("missing"))
        await kv.put("a", "hello", metadata={"n": 1})
        self.assertEqual(await kv.get("a"), "hello")
        self.assertEqual(await kv.get_with_metadata("a"), ("hello", {"n": 1}))
        await kv.put("j", '{"x":[1]}')
        self.assertEqual(await kv.get("j", "json"), {"x": [1]})
        self.assertEqual(await kv.get("a", "bytes"), b"hello")
        await kv.put("t", b"\x01\x02", expiration_ttl=10)
        self.assertIsNotNone(await kv.get("t"))
        await self._rejects(lambda: kv.put("four", "x"), "forbidden")
        await kv.put("a", "again")
        clock[0] += 10_000
        self.assertIsNone(await kv.get("t"))
        await kv.put("four", "x")
        await self._rejects(lambda: kv.put("", "x"), "invalid_params")
        await self._rejects(lambda: kv.put("k" * 513, "x"), "payload_too_large")
        await self._rejects(lambda: kv.get("k" * 513), "payload_too_large")
        await self._rejects(lambda: kv.put("a", "x" * 17), "payload_too_large")
        await self._rejects(lambda: kv.put("a", "x", metadata="m" * 1100), "payload_too_large")
        await self._rejects(lambda: kv.put("a", "x", expiration_ttl=-1), "invalid_params")
        first = await kv.list(limit=2)
        self.assertEqual([k["name"] for k in first["keys"]], ["a", "four"])
        self.assertFalse(first["list_complete"])
        rest = await kv.list(cursor=first["cursor"])
        self.assertEqual(rest, {"keys": [{"name": "j"}], "list_complete": True})
        self.assertEqual((await kv.list(prefix="f"))["keys"], [{"name": "four"}])
        await self._rejects(lambda: kv.list(limit=257), "invalid_params")
        order = TestKv()
        await order.put("a\U0001f600", "1")
        await order.put("a\ufffd", "2")
        self.assertEqual(
            [k["name"] for k in (await order.list())["keys"]], ["a\ufffd", "a\U0001f600"]
        )
        await kv.delete("j")
        await kv.delete("j")
        self.assertEqual(list(kv.snapshot()), ["a", "four"])
        kv.fail_next("get", PluginError.from_wire("unavailable", "down"))
        await self._rejects(lambda: kv.get("a"), "unavailable")
        self.assertEqual(await kv.get("a"), "again")
        with self.assertRaises(ValueError):
            await kv.get("a", "yaml")
        big = TestKv(max_value_bytes=10 * 1024 * 1024)
        await self._rejects(lambda: big.put("k", bytes(1024 * 1024 + 1)), "payload_too_large")


class TestWebhooksTest(_Case):
    """``TestWebhooks``."""

    async def test_leases_acks_retries_and_limits(self) -> None:
        """Leases, acks under the right name, retries first, missed and limits."""
        hooks = TestWebhooks()
        self.assertEqual(await hooks.url("changes"), "https://library.example/hooks/changes")
        self.assertIsNone(await TestWebhooks(base_url=None).url("changes"))
        hooks.deliver("changes", "one", {"x-sig": "s"})
        hooks.deliver("changes", b"\x02")
        hooks.deliver("other", "elsewhere")
        first = await hooks.pull("changes", batch_size=1)
        self.assertFalse(first.missed)
        (one,) = first.messages
        self.assertEqual(one.body, b"one")
        self.assertEqual(one.headers, {"x-sig": "s"})
        self.assertEqual(one.attempts, 1)
        self.assertIsInstance(one.timestamp, datetime)
        self.assertEqual(hooks.waiting("changes"), 1)
        await hooks.ack("changes", retries=[one.lease_id])
        self.assertEqual(hooks.retried("changes"), [one.lease_id])
        again = await hooks.pull("changes")
        self.assertEqual(len(again.messages), 2)
        self.assertEqual(again.messages[0].attempts, 2)
        await hooks.ack("other", acks=[again.messages[0].lease_id])
        self.assertEqual(hooks.acked("other"), [])
        await hooks.ack("changes", acks=[m.lease_id for m in again.messages])
        self.assertEqual(len(hooks.acked("changes")), 2)
        self.assertEqual(hooks.waiting("changes"), 0)
        hooks.mark_missed("changes")
        self.assertTrue((await hooks.pull("changes")).missed)
        self.assertFalse((await hooks.pull("changes")).missed)
        await self._rejects(lambda: hooks.pull("changes", batch_size=0), "invalid_params")
        await self._rejects(lambda: hooks.pull("changes", batch_size=101), "invalid_params")
        await self._rejects(
            lambda: hooks.pull("changes", visibility_timeout_ms=43_200_001), "invalid_params"
        )
        await self._rejects(lambda: hooks.pull("Changes"), "invalid_params")
        await self._rejects(lambda: hooks.url("bad name"), "invalid_params")
        await self._rejects(lambda: hooks.ack("changes", acks=["bad lease!"]), "invalid_params")
        await self._rejects(lambda: hooks.ack("changes", acks=["l"] * 101), "invalid_params")
        await self._rejects(
            lambda: hooks.ack("changes", acks=["l1"], retries=["l1"]), "invalid_params"
        )


def _case_text(value: Any) -> str:
    """Return a shared case's text, spelled out or as a repeated piece.

    Args:
        value: Text, or ``{"repeat", "times", "then"?}``.

    Returns:
        The text.
    """
    if isinstance(value, str):
        return value
    return value["repeat"] * value["times"] + value.get("then", "")


async def _read(body: AsyncIterator[bytes]) -> bytes:
    """Read a whole body.

    Args:
        body: The chunks.

    Returns:
        The bytes.
    """
    return b"".join([chunk async for chunk in body])


class TestBucketTest(_Case):
    """``TestBucket`` and ``create_test_buckets``."""

    async def test_names_are_checked_as_on_the_host(self) -> None:
        """Keys and list prefixes, from the shared cases."""
        cases = json.loads(_BUCKET_CASES.read_text(encoding="utf-8"))
        bucket = TestBucket()
        for key in map(_case_text, cases["keys"]["accepted"]):
            self.assertIsNone(await bucket.head(key))
        for key in map(_case_text, cases["keys"]["refused"]):
            with self.subTest(key=key):
                await self._rejects(lambda k=key: bucket.head(k), "invalid_params")
                await self._rejects(lambda k=key: bucket.get(k), "invalid_params")
                await self._rejects(lambda k=key: bucket.put(k, b"x"), "invalid_params")
                await self._rejects(lambda k=key: bucket.delete(k), "invalid_params")
        for prefix in map(_case_text, cases["listPrefixes"]["accepted"]):
            await bucket.list(prefix=prefix)
        for prefix in map(_case_text, cases["listPrefixes"]["refused"]):
            with self.subTest(prefix=prefix):
                await self._rejects(lambda p=prefix: bucket.list(prefix=p), "invalid_params")

    async def test_operations_answer_as_on_the_host(self) -> None:
        """The shared steps, in order on one bucket."""
        cases = json.loads(_BUCKET_CASES.read_text(encoding="utf-8"))
        bucket = TestBucket()
        cursor = ""

        async def run(step: dict[str, Any]) -> None:
            nonlocal cursor
            key = step.get("key", "")
            if step["op"] == "head":
                meta = await bucket.head(key)
                if step.get("missing"):
                    self.assertIsNone(meta)
                    return
                assert meta is not None
                self.assertEqual((meta["key"], meta["size"]), (key, step["size"]))
                self.assertEqual(meta.get("contentType"), step.get("contentType"))
                self.assertTrue(meta["etag"] and meta["modifiedAtMs"])
            elif step["op"] == "get":
                read = await bucket.get(key, **step.get("range", {}))
                self.assertEqual((await _read(read["body"])).decode(), step["body"])
                self.assertEqual(read["meta"]["size"], step["size"])
                if "contentType" in step:
                    self.assertEqual(read["meta"]["contentType"], step["contentType"])
            elif step["op"] == "put":
                put = await bucket.put(
                    key,
                    step["body"],
                    content_type=step.get("contentType"),
                    content_length=step.get("contentLength"),
                )
                self.assertEqual(
                    (put["key"], put["bytesWritten"]), (key, len(step["body"].encode()))
                )
            elif step["op"] == "delete":
                await bucket.delete(key)
            else:
                self.assertEqual(step["op"], "list")
                page = await bucket.list(
                    prefix=step.get("prefix", ""),
                    limit=step.get("limit", 0),
                    cursor=cursor if step.get("cursor") else "",
                )
                self.assertEqual([entry["key"] for entry in page["objects"]], step["keys"])
                self.assertEqual("nextCursor" in page, step["more"])
                cursor = page.get("nextCursor", "")

        for index, step in enumerate(cases["steps"]):
            with self.subTest(index=index, step=step):
                if "error" in step:
                    await self._rejects(lambda s=step: run(s), step["error"])
                else:
                    await run(step)

    def test_the_fake_takes_the_binding_s_arguments(self) -> None:
        """Every ``Bucket`` method has the same parameters on the fake."""
        for name in ("head", "list", "get", "put", "delete"):
            with self.subTest(name=name):
                self.assertEqual(
                    inspect.signature(getattr(TestBucket, name)),
                    inspect.signature(getattr(Bucket, name)),
                )
        self.assertFalse(hasattr(TestBucket, "copy"), "a bucket binding has no copy")

    async def test_streams_limits_and_controls(self) -> None:
        """Streamed bodies, the isolate's own limits and one-shot failures."""
        bucket = TestBucket(now=lambda: 42)

        async def chunks(fail: bool) -> AsyncIterator[bytes]:
            yield b"\x07" * 100_000
            if fail:
                raise RuntimeError("cut")
            yield b"\x07" * 50_000

        put = await bucket.put("k", chunks(fail=False), content_length=150_000)
        self.assertEqual(
            await bucket.head("k"),
            {"key": "k", "size": 150_000, "etag": put["etag"], "modifiedAtMs": 42},
        )
        read = await bucket.get("k")
        self.assertEqual([len(c) async for c in read["body"]], [65_536, 65_536, 18_928])
        with self.assertRaisesRegex(RuntimeError, "cut"):
            await bucket.put("k", chunks(fail=True))
        self.assertEqual(bucket.snapshot(), {"k": b"\x07" * 150_000})
        await self._rejects(lambda: bucket.head(7), "invalid_params")  # type: ignore[arg-type]
        await self._rejects(lambda: bucket.list(limit=1_000_000), "invalid_params")
        await self._rejects(lambda: bucket.list(cursor="c" * 4097), "invalid_params")
        await self._rejects(lambda: bucket.list(cursor="made up"), "invalid_cursor")

        calls: dict[Any, Any] = {
            "head": lambda: bucket.head("k"),
            "list": bucket.list,
            "get": lambda: bucket.get("k"),
            "put": lambda: bucket.put("other", bytearray(b"x")),
            "delete": lambda: bucket.delete("other"),
        }
        for op, call in calls.items():
            bucket.fail_next(op, PluginError.from_wire("unavailable", "down"))
            await self._rejects(call, "unavailable")
            await call()

    async def test_buckets_come_from_the_manifest(self) -> None:
        """One bucket per ``[[buckets]]`` row, and the host's manifest rules."""

        def manifest(rows: str) -> str:
            return f"""api_version = 3
id = "bucket_probe"
version = "0.1.0"
runtime = "workerd"
entrypoints = ["cli"]
{rows}
[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
[capabilities.network]
mode = "deny"
"""

        rows = '[[buckets]]\nbinding = "FILES"\n[[buckets]]\nbinding = "CACHE"'
        buckets = create_test_buckets(manifest(rows))
        self.assertEqual(list(buckets), ["FILES", "CACHE"])
        await buckets["FILES"].put("k", "x")
        self.assertEqual(buckets["CACHE"].snapshot(), {})
        self.assertEqual(create_test_buckets(manifest("")), {})
        with self.assertRaisesRegex(ValueError, "binding must be"):
            create_test_buckets(manifest('[[buckets]]\nbinding = "files"'))


if __name__ == "__main__":
    unittest.main()
