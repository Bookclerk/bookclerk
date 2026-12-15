"""Isolate adapter batch runner (``db_value.execute_adapter_batch*``).

Runs against a real SQLite engine (``sqlite3``) and the host's receipt-wrap
vector (``crates/bookclerk-library-schema/fixtures/guest_receipt/isolate_adapter.json``).
"""

from __future__ import annotations

import asyncio
import copy
import dataclasses
import json
import sqlite3
import unittest
from collections.abc import Callable
from pathlib import Path
from typing import Any

from bookclerk_plugin_sdk._abi import MAX_SCALAR_BYTES
from bookclerk_plugin_sdk.db_value import (
    GUEST_READ_ONLY_REPLAY_PAYLOAD,
    GUEST_RECEIPT_CLAIM_LOST,
    GUEST_RECEIPT_RESULT_LOST,
    GUEST_REPLAY_PAYLOAD_MAX_BYTES,
    ExecuteStreamLimits,
    decode_execute_stream,
    encode_execute_stream,
    execute_adapter_batch,
    execute_adapter_batch_streamed,
    guest_batch_is_read_only,
    guest_receipt_finalize_statements,
    guest_replay_payload,
    run_adapter_batch,
    should_skip_remaining_guest_work,
    streams_incrementally,
)
from bookclerk_plugin_sdk.workerd import PluginError

# The repository root: the nearest folder above holding the ABI crate. A
# fixed depth would break when mutation testing runs these tests from a copy
# under `mutants/` (docs/contributing/ci.md#python-sdk).
REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)

FIXTURE = json.loads(
    (REPO_ROOT / "crates/bookclerk-library-schema/fixtures/guest_receipt/isolate_adapter.json").read_text(
        encoding="utf-8"
    )
)
SOURCE = "sqlite_txn"
LIMITS = ExecuteStreamLimits(
    max_bytes=64 << 20,
    bytes_limit="maxStreamedResultBytes",
    max_rows=0,
    rows_limit="maxStreamedResultRows",
)
EMPTY: dict[str, Any] = {"rows": [], "columns": [], "rowsAffected": 0}


def _value(raw: dict[str, Any]) -> dict[str, Any]:
    if raw["kind"] == "bytes":
        return {"kind": "bytes", "value": bytes(raw["value"])}
    return dict(raw)


def _result(raw: dict[str, Any]) -> dict[str, Any]:
    return {
        "rows": [{"values": [_value(v) for v in row["values"]]} for row in raw["rows"]],
        "columns": raw["columns"],
        "rowsAffected": raw["rowsAffected"],
    }


def _request(name: str) -> dict[str, Any]:
    raw = copy.deepcopy(FIXTURE[name]["request"])
    return {
        "operationId": raw["operationId"],
        "statements": [
            {**s, "parameters": [_value(p) for p in s["parameters"]]} for s in raw["statements"]
        ],
        "receipt": raw["receipt"],
    }


def _db_type(declared: str | None) -> str:
    return {"INTEGER": "int64", "TEXT": "text", "REAL": "float64", "BLOB": "bytes"}.get(
        (declared or "").upper(), "unspecified"
    )


def _cell(v: Any, db_type: str) -> dict[str, Any]:
    if v is None:
        return {"kind": "null", "value": db_type}
    if isinstance(v, int):
        return {"kind": "int64", "value": v}
    if isinstance(v, str):
        return {"kind": "text", "value": v}
    if isinstance(v, float):
        return {"kind": "float64", "value": v}
    return {"kind": "bytes", "value": bytes(v)}


def _bind(v: dict[str, Any]) -> Any:
    if v["kind"] == "null":
        return None
    if v["kind"] == "boolean":
        return int(v["value"])
    return v["value"]


class _Txn:
    def __init__(self, engine: _Engine) -> None:
        self.engine = engine

    async def run(self, statement: dict[str, Any]) -> dict[str, Any]:
        if self.engine.delay:
            await asyncio.sleep(self.engine.delay)
        return self.engine.run(statement)

    async def commit(self) -> None:
        self.engine.db.execute("COMMIT")
        self.engine.commits += 1

    async def rollback(self) -> None:
        self.engine.db.execute("ROLLBACK")
        self.engine.rollbacks += 1
        if self.engine.fail_rollback:
            raise RuntimeError("rollback failed")


class _Engine:
    """An in-memory SQLite engine that lowers through the fixture's table."""

    def __init__(self) -> None:
        self.db = sqlite3.connect(":memory:", isolation_level=None)
        for ddl in FIXTURE["setup"]:
            self.db.execute(ddl)
        self.commits = 0
        self.rollbacks = 0
        self.ran: list[str] = []
        self.fail_on: str | None = None
        self.fail_rollback = False
        self.delay = 0.0
        # Rewrites a query's rows, standing in for an adapter's own result.
        self.map_rows: Callable[[dict[str, Any], list[Any]], list[Any]] | None = None
        # Runs before each statement, standing in for a concurrent attempt.
        self.before_run: Callable[[dict[str, Any]], None] | None = None

    async def begin(self) -> _Txn:
        self.db.execute("BEGIN")
        return _Txn(self)

    def run(self, statement: dict[str, Any]) -> dict[str, Any]:
        sql = FIXTURE["sqlite"].get(statement["sql"])
        assert sql is not None, f"no SQLite lowering for {statement['sql']}"
        self.ran.append(statement["sql"])
        if self.before_run:
            self.before_run(statement)
        if self.fail_on and self.fail_on in statement["sql"]:
            raise RuntimeError(f"fail on {self.fail_on}")
        cur = self.db.execute(sql, [_bind(p) for p in statement["parameters"]])
        if statement["kind"] == "execute":
            return {"rows": [], "columns": [], "rowsAffected": max(cur.rowcount, 0)}
        names = [d[0] for d in cur.description or []]
        rows_raw = cur.fetchall()
        types = self._types(names)
        columns = [{"name": n, "dbType": t} for n, t in zip(names, types, strict=True)]
        rows = [
            {"values": [_cell(v, t) for v, t in zip(row, types, strict=True)]} for row in rows_raw
        ]
        if self.map_rows:
            rows = self.map_rows(statement, rows)
        affected = len(rows) if statement["kind"] == "returning" else 0
        return {"rows": rows, "columns": columns, "rowsAffected": affected}

    def _types(self, names: list[str]) -> list[str]:
        declared = {"id": "INTEGER"}
        return [_db_type(declared.get(n, "TEXT")) for n in names]

    def receipt(self, operation_id: str) -> tuple[Any, ...] | None:
        return self.db.execute(
            "SELECT status, payload, request_hash FROM bookclerk_receipts WHERE operation_id = ?",
            (operation_id,),
        ).fetchone()

    def has_notes(self) -> bool:
        row = self.db.execute(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'notes'"
        ).fetchone()
        return row is not None

    def note_count(self) -> int:
        return self.db.execute("SELECT count(*) FROM notes").fetchone()[0]


def _run(coro: Any) -> Any:
    return asyncio.run(coro)


async def _frames(lazy: Any) -> bytes:
    """Every frame a streamed read answers: inline bytes, or a lazy read to the end."""
    if isinstance(lazy, bytes):
        return lazy
    out = bytearray()
    async for chunk in lazy():
        out.extend(chunk)
    return bytes(out)


class FinalizeParityTest(unittest.TestCase):
    def test_finalize_matches_the_host(self) -> None:
        f = FIXTURE["finalize"]
        partial = {
            "operationId": f["partial"]["operationId"],
            "statements": [_result(s) for s in f["partial"]["statements"]],
            "timing": f["partial"]["timing"],
        }
        got = guest_receipt_finalize_statements(partial, f["guestLen"], f["guestHash"], False)
        want = [{**s, "parameters": [_value(p) for p in s["parameters"]]} for s in f["statements"]]
        self.assertEqual(got, want)
        read_only = guest_receipt_finalize_statements(partial, f["guestLen"], f["guestHash"], True)
        self.assertEqual(read_only[0]["parameters"][0]["value"], FIXTURE["readOnlyPayload"])
        self.assertEqual(GUEST_READ_ONLY_REPLAY_PAYLOAD, FIXTURE["readOnlyPayload"])
        self.assertEqual(GUEST_REPLAY_PAYLOAD_MAX_BYTES, FIXTURE["replayPayloadMaxBytes"])


class BatchTest(unittest.TestCase):
    def _engine(self) -> _Engine:
        engine = _Engine()
        self.addCleanup(engine.db.close)
        return engine

    def test_write_commits_once_and_retry_replays(self) -> None:
        engine = self._engine()
        first = _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(engine.commits, 1)
        self.assertEqual(len(first["statements"]), 4)
        self.assertEqual(first["statements"][2]["rows"][0]["values"][1]["value"], "first")
        self.assertEqual(first["timing"]["dbTimingSource"], SOURCE)
        status, payload, _hash = engine.receipt("fixture-write")
        self.assertEqual(status, "ok")
        decoded = json.loads(payload)
        self.assertEqual(decoded["operation_id"], "fixture-write")
        self.assertEqual(
            decoded["statements"][1]["rows"][0]["values"],
            [{"kind": "int64", "value": 1}, {"kind": "text", "value": "first"}],
        )

        engine.ran = []
        retry = _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(engine.commits, 2)
        self.assertEqual(len(engine.ran), 1)
        self.assertEqual(retry["statements"][0]["rows"][0]["values"][3]["value"], payload)
        self.assertEqual(retry["statements"][1:], [EMPTY, EMPTY, EMPTY])
        self.assertEqual(engine.note_count(), 1)

    def test_streamed_reply_decodes_to_the_inline_reply(self) -> None:
        engine = self._engine()
        frames = _run(
            execute_adapter_batch_streamed(_request("write"), engine.begin, SOURCE, LIMITS)
        )
        reply = decode_execute_stream(frames, LIMITS)
        self.assertEqual(reply["operationId"], "fixture-write")
        self.assertEqual(len(reply["statements"]), 4)
        self.assertEqual(reply["statements"][2]["rows"][0]["values"][1]["value"], "first")

    def test_read_only_claims_no_receipt_and_reads_again(self) -> None:
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(_request("readOnly")["receipt"]["guestLen"], 0)
        engine.ran = []
        first = _run(execute_adapter_batch(_request("readOnly"), engine.begin, SOURCE))
        self.assertIsNone(engine.receipt("fixture-read"))
        # The prior-receipt SELECT and the read, nothing else.
        self.assertEqual([sql.split(" ")[0] for sql in engine.ran], ["SELECT", "SELECT"])
        self.assertEqual(len(first["statements"]), 2)
        self.assertEqual(len(first["statements"][1]["rows"]), 1)
        engine.db.execute("INSERT INTO notes (id, body) VALUES (2, 'second')")
        retry = _run(execute_adapter_batch(_request("readOnly"), engine.begin, SOURCE))
        self.assertEqual(len(retry["statements"][1]["rows"]), 2)

    def test_read_streams_while_it_runs(self) -> None:
        """A read-only batch runs on the host's read, past one scalar too."""
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        wide = "w" * (150 * 1024)
        engine.db.execute("INSERT INTO notes (id, body) VALUES (2, ?), (3, ?)", (wide, wide))
        commits = engine.commits
        engine.ran = []

        async def go() -> bytes:
            lazy = await execute_adapter_batch_streamed(
                _request("readOnly"), engine.begin, SOURCE, LIMITS
            )
            self.assertTrue(callable(lazy), "a read past one scalar answers lazily")
            self.assertEqual(engine.rollbacks, 1, "the inline attempt stopped and rolled back")
            engine.ran = []
            chunks = lazy()
            self.assertEqual(engine.ran, [], "the read runs again when the host reads the reply")
            out = bytearray()
            async for chunk in chunks:
                out.extend(chunk)
            return bytes(out)

        frames = _run(go())
        self.assertGreater(len(frames), MAX_SCALAR_BYTES)
        streamed = decode_execute_stream(frames, LIMITS)
        inline = _run(execute_adapter_batch(_request("readOnly"), engine.begin, SOURCE))
        self.assertEqual(
            [s["rows"] for s in streamed["statements"]],
            [s["rows"] for s in inline["statements"]],
        )
        self.assertEqual(len(streamed["statements"][1]["rows"]), 3)
        self.assertEqual(streamed["timing"]["dbTimingSource"], SOURCE)
        self.assertEqual(engine.rollbacks, 1)
        self.assertGreater(engine.commits, commits)
        self.assertIsNone(engine.receipt("fixture-read"))

    def test_read_cursor_pages_and_abandoned_reader_rolls_back(self) -> None:
        """A cursor's pages go out as they come; a reader that stops rolls back."""
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        pages: list[int] = []

        class _CursorTxn(_Txn):
            async def stream(self, statement: dict[str, Any]) -> dict[str, Any]:
                done = self.engine.run(statement)
                notes = statement["sql"].startswith("SELECT id, body FROM notes")

                async def rows() -> Any:
                    if not notes:
                        yield done["rows"]
                        return
                    for i in range(40):
                        pages.append(i)
                        yield [
                            {
                                "values": [
                                    {"kind": "int64", "value": i},
                                    {"kind": "text", "value": "p" * (8 * 1024)},
                                ]
                            }
                        ]

                return {"columns": done["columns"], "rows": rows()}

        async def begin() -> _Txn:
            engine.db.execute("BEGIN")
            return _CursorTxn(engine)

        async def whole() -> bytes:
            lazy = await execute_adapter_batch_streamed(_request("readOnly"), begin, SOURCE, LIMITS)
            return await _frames(lazy)

        reply = decode_execute_stream(_run(whole()), LIMITS)
        self.assertEqual(len(reply["statements"][1]["rows"]), 40)
        self.assertEqual(reply["statements"][1]["rows"][39]["values"][0]["value"], 39)

        async def abandoned() -> None:
            nonlocal rollbacks
            lazy = await execute_adapter_batch_streamed(_request("readOnly"), begin, SOURCE, LIMITS)
            self.assertLess(len(pages), 40, "the inline attempt stops at one scalar")
            pages.clear()
            rollbacks = engine.rollbacks
            chunks = lazy()
            await chunks.__anext__()
            await chunks.__anext__()
            await chunks.aclose()

        pages.clear()
        rollbacks = 0
        _run(abandoned())
        self.assertLess(len(pages), 40, "an abandoned read stops early")
        self.assertEqual(engine.rollbacks, rollbacks + 1, "an abandoned read rolls back")

    def test_cursor_row_of_the_wrong_width_ends_with_an_err_frame(self) -> None:
        """A cursor row whose cells do not match the columns is refused and closed."""
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        opened: list[bool] = []
        closed: list[bool] = []

        class _WideTxn(_Txn):
            async def stream(self, statement: dict[str, Any]) -> dict[str, Any]:
                done = self.engine.run(statement)
                opened.append(True)

                async def rows() -> Any:
                    try:
                        yield [{"values": [*r["values"], {"kind": "null"}]} for r in done["rows"]]
                        yield done["rows"]
                    finally:
                        closed.append(True)

                return {"columns": done["columns"], "rows": rows()}

        async def begin() -> _Txn:
            engine.db.execute("BEGIN")
            return _WideTxn(engine)

        rollbacks = engine.rollbacks
        frames = _run(execute_adapter_batch_streamed(_request("readOnly"), begin, SOURCE, LIMITS))
        with self.assertRaises(PluginError) as caught:
            decode_execute_stream(frames, LIMITS)
        self.assertEqual(caught.exception.code, "invalid_params")
        self.assertIn("cells for", str(caught.exception))
        self.assertEqual(closed, opened, "every cursor is closed, the failing one too")
        self.assertEqual(engine.rollbacks, rollbacks + 1)

    def test_a_read_whose_reply_fits_the_budget_streams_whole(self) -> None:
        """Frame headers do not count against the reply budget the host checks."""
        from bookclerk_plugin_sdk.db_value import _require_reply_within_budget

        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        whole = _run(
            execute_adapter_batch_streamed(_request("readOnly"), engine.begin, SOURCE, LIMITS)
        )
        reply = decode_execute_stream(whole, LIMITS)

        def fits(budget: int) -> bool:
            try:
                _require_reply_within_budget(reply, dataclasses.replace(LIMITS, max_bytes=budget))
            except PluginError:
                return False
            return True

        # A few bytes of room for the timing, which differs between runs.
        budget = next(b for b in range(1, len(whole) + 1) if fits(b)) + 8
        self.assertLess(budget, len(whole), "the frames carry headers past the reply")
        tight = dataclasses.replace(LIMITS, max_bytes=budget)
        frames = _run(
            _frames(
                _run(
                    execute_adapter_batch_streamed(
                        _request("readOnly"), engine.begin, SOURCE, tight
                    )
                )
            )
        )
        streamed = decode_execute_stream(frames, tight)
        self.assertEqual(streamed["statements"], reply["statements"])

    def test_read_past_its_budget_ends_with_an_err_frame(self) -> None:
        """Rows or bytes past the budget, or a failing statement, end with ``err``."""
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        engine.db.execute("INSERT INTO notes (id, body) VALUES (2, 'second')")

        def frames_under(limits: ExecuteStreamLimits) -> bytes:
            async def go() -> bytes:
                lazy = await execute_adapter_batch_streamed(
                    _request("readOnly"), engine.begin, SOURCE, limits
                )
                return await _frames(lazy)

            return _run(go())

        small_read = _run(
            execute_adapter_batch_streamed(_request("readOnly"), engine.begin, SOURCE, LIMITS)
        )
        self.assertIsInstance(small_read, bytes, "a read within one scalar answers inline")
        self.assertEqual(len(decode_execute_stream(small_read, LIMITS)["statements"][1]["rows"]), 2)
        rows = frames_under(dataclasses.replace(LIMITS, max_rows=1))
        with self.assertRaises(PluginError) as caught:
            decode_execute_stream(rows, LIMITS)
        self.assertEqual(caught.exception.code, "limit_exceeded")
        self.assertIn("maxStreamedResultRows", str(caught.exception))
        self.assertEqual(engine.rollbacks, 1)
        small = frames_under(dataclasses.replace(LIMITS, max_bytes=64))
        with self.assertRaises(PluginError) as caught:
            decode_execute_stream(small, LIMITS)
        self.assertIn("maxStreamedResultBytes", str(caught.exception))
        engine.fail_on = "FROM notes"
        failed = frames_under(LIMITS)
        with self.assertRaises(PluginError) as caught:
            decode_execute_stream(failed, LIMITS)
        self.assertIn("fail on FROM notes", str(caught.exception))
        self.assertEqual(engine.rollbacks, 3)

    def test_write_whose_reply_cannot_be_recorded_rolls_back(self) -> None:
        engine = self._engine()
        request = _request("write")
        request["statements"][2]["parameters"][1] = {
            "kind": "text",
            "value": "x" * GUEST_REPLAY_PAYLOAD_MAX_BYTES,
        }
        with self.assertRaises(PluginError) as caught:
            _run(execute_adapter_batch_streamed(request, engine.begin, SOURCE, LIMITS))
        self.assertEqual(caught.exception.code, "internal")
        self.assertRegex(str(caught.exception), r"guest replay payload is \d+ bytes; max is 65536")
        self.assertEqual(engine.commits, 0)
        self.assertFalse(engine.has_notes())
        self.assertIsNone(engine.receipt("fixture-write"))

    def test_write_over_the_streamed_budget_rolls_back_then_commits_once(self) -> None:
        engine = self._engine()
        engine.map_rows = lambda s, rows: rows + rows if s["kind"] == "returning" else rows
        tight = dataclasses.replace(LIMITS, max_rows=1)
        with self.assertRaises(PluginError) as caught:
            _run(execute_adapter_batch_streamed(_request("write"), engine.begin, SOURCE, tight))
        self.assertEqual(caught.exception.code, "limit_exceeded")
        self.assertIn("maxStreamedResultRows", str(caught.exception))
        self.assertEqual(engine.commits, 0)
        self.assertFalse(engine.has_notes())
        self.assertIsNone(engine.receipt("fixture-write"))
        engine.map_rows = None
        for _ in range(2):
            _run(execute_adapter_batch_streamed(_request("write"), engine.begin, SOURCE, tight))
        self.assertEqual(engine.commits, 2)
        self.assertEqual(engine.note_count(), 1)

    def test_reply_over_the_streamed_byte_budget_rolls_back_then_commits_once(self) -> None:
        engine = self._engine()
        tight = dataclasses.replace(LIMITS, max_bytes=256)
        with self.assertRaises(PluginError) as caught:
            _run(execute_adapter_batch_streamed(_request("write"), engine.begin, SOURCE, tight))
        self.assertEqual(caught.exception.code, "limit_exceeded")
        self.assertRegex(str(caught.exception), r"maxStreamedResultBytes is 256; used \d+")
        self.assertEqual(engine.commits, 0)
        self.assertFalse(engine.has_notes())
        self.assertIsNone(engine.receipt("fixture-write"))
        unlimited = dataclasses.replace(LIMITS, max_bytes=0)
        _run(execute_adapter_batch_streamed(_request("write"), engine.begin, SOURCE, unlimited))
        _run(execute_adapter_batch_streamed(_request("write"), engine.begin, SOURCE, LIMITS))
        self.assertEqual(engine.commits, 2)
        self.assertEqual(engine.note_count(), 1)

    def test_invalid_result_cell_rolls_back_before_the_receipt(self) -> None:
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        engine.db.execute("INSERT INTO notes (id, body) VALUES (2, ?)", ("a\x00b",))
        with self.assertRaises(PluginError) as caught:
            _run(execute_adapter_batch(_request("readOnly"), engine.begin, SOURCE))
        self.assertEqual(caught.exception.code, "invalid_params")
        self.assertIn("U+0000", str(caught.exception))
        self.assertEqual(engine.rollbacks, 1)
        self.assertIsNone(engine.receipt("fixture-read"))

    def test_receipt_records_the_measured_timing(self) -> None:
        engine = self._engine()
        engine.delay = 0.002
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        timing = json.loads(engine.receipt("fixture-write")[1])["timing"]
        self.assertGreaterEqual(timing["attemptElapsedUs"], 1000)
        self.assertEqual(timing["dbExecutionUs"], timing["attemptElapsedUs"])

    def test_cancelled_rollback_still_completes(self) -> None:
        async def scenario() -> list[str]:
            entered = asyncio.Event()
            release = asyncio.Event()
            events: list[str] = []

            class Txn:
                async def run(self, statement: dict[str, Any]) -> dict[str, Any]:
                    raise ValueError("boom")

                async def commit(self) -> None:
                    events.append("commit")

                async def rollback(self) -> None:
                    entered.set()
                    await release.wait()
                    events.append("rolled back")

            async def begin() -> Txn:
                return Txn()

            task = asyncio.create_task(execute_adapter_batch(_request("write"), begin, SOURCE))
            await entered.wait()
            task.cancel()
            for _ in range(3):
                await asyncio.sleep(0)
            self.assertFalse(task.done(), "the batch waits for its rollback")
            release.set()
            with self.assertRaises(ValueError):
                await task
            return events

        self.assertEqual(_run(scenario()), ["rolled back"])

    def test_receipt_claimed_after_the_prior_select_rolls_back(self) -> None:
        engine = self._engine()

        def concurrent_commit(statement: dict[str, Any]) -> None:
            if statement["sql"].startswith("INSERT INTO notes"):
                engine.db.execute(
                    "INSERT INTO bookclerk_receipts (operation_id, operation_kind, request_hash, "
                    "status, payload, created_at, expires_at) "
                    "VALUES ('fixture-write', 'guest', 'h', 'ok', '{}', 0, 1)"
                )

        engine.before_run = concurrent_commit
        with self.assertRaises(PluginError) as caught:
            _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(caught.exception.code, "unavailable")
        self.assertIn(GUEST_RECEIPT_CLAIM_LOST, str(caught.exception))
        self.assertEqual(engine.commits, 0)
        self.assertEqual(engine.rollbacks, 1)

    def test_batch_past_one_scalar_commits_first(self) -> None:
        """A host ``RETURNING`` (not a plain read) commits, then answers every frame."""
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        wide = "w" * (150 * 1024)
        engine.db.execute("INSERT INTO notes (id, body) VALUES (2, ?), (3, ?)", (wide, wide))
        commits = engine.commits
        request = _request("readOnly")
        request["statements"][1]["kind"] = "returning"
        frames = _run(execute_adapter_batch_streamed(request, engine.begin, SOURCE, LIMITS))
        self.assertIsInstance(frames, bytes)
        self.assertGreater(len(frames), MAX_SCALAR_BYTES)
        reply = decode_execute_stream(frames, LIMITS)
        self.assertEqual(len(reply["statements"][1]["rows"]), 3)
        self.assertEqual(engine.commits, commits + 1)

    def test_receipt_without_its_reply_is_unavailable(self) -> None:
        engine = self._engine()
        _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        engine.db.execute(
            "UPDATE bookclerk_receipts SET payload = '' WHERE operation_id = 'fixture-write'"
        )
        with self.assertRaises(PluginError) as caught:
            _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(caught.exception.code, "unavailable")
        self.assertIn(GUEST_RECEIPT_RESULT_LOST, str(caught.exception))

    def _seed_receipt(self, engine: _Engine, request_hash: str, status: str, payload: str) -> None:
        engine.db.execute(
            "INSERT INTO bookclerk_receipts (operation_id, operation_kind, request_hash, status, "
            "payload, created_at, expires_at) VALUES ('fixture-write', 'guestTyped', ?, ?, ?, "
            "'x', '2999')",
            (request_hash, status, payload),
        )

    def test_in_flight_claim_resumes_without_finalize(self) -> None:
        engine = self._engine()
        self._seed_receipt(engine, "a" * 64, "claimed", "")
        reply = _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(len(engine.ran), 4)
        self.assertEqual(reply["statements"][2]["rows"], [])
        self.assertEqual(engine.receipt("fixture-write")[0], "claimed")

    def test_receipt_for_another_request_skips_guest_work(self) -> None:
        engine = self._engine()
        self._seed_receipt(engine, "d" * 64, "ok", "{}")
        reply = _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(len(engine.ran), 1)
        self.assertEqual(len(reply["statements"]), 4)
        self.assertFalse(engine.has_notes())

    def test_without_a_receipt_the_statements_run_as_given(self) -> None:
        engine = self._engine()
        bare = {
            "operationId": "bare",
            "statements": [_request("write")["statements"][1]],
            "receipt": {"guestLen": 0, "guestHash": ""},
        }
        reply = _run(execute_adapter_batch(bare, engine.begin, SOURCE))
        self.assertEqual(len(reply["statements"]), 1)
        self.assertTrue(engine.has_notes())

    def test_failing_statement_rolls_back_and_a_failing_rollback_does_not_hide_it(self) -> None:
        engine = self._engine()
        engine.fail_on = "INSERT INTO notes"
        engine.fail_rollback = True
        with self.assertRaisesRegex(RuntimeError, "fail on INSERT INTO notes"):
            _run(execute_adapter_batch(_request("write"), engine.begin, SOURCE))
        self.assertEqual(engine.rollbacks, 1)
        self.assertEqual(engine.commits, 0)

    def test_run_adapter_batch_leaves_the_commit_to_the_caller(self) -> None:
        engine = self._engine()
        engine.db.execute("BEGIN")
        reply = _run(run_adapter_batch(_request("write"), _Txn(engine), SOURCE))
        self.assertEqual(len(reply["statements"]), 4)
        engine.db.execute("ROLLBACK")
        self.assertFalse(engine.has_notes())

    def test_locks_come_first_and_claims_run_skip_locked(self) -> None:
        engine = self._engine()
        calls: list[tuple[str, Any]] = []

        class _LockingTxn(_Txn):
            async def lock(self, names: list[str]) -> None:
                assert not self.engine.ran, "locks come before the first statement"
                calls.append(("lock", list(names)))

            async def run(self, statement: dict[str, Any]) -> dict[str, Any]:
                calls.append(("run", False))
                return await super().run(statement)

            async def run_skip_locked(self, statement: dict[str, Any]) -> dict[str, Any]:
                calls.append(("run", True))
                return await super().run(statement)

        request = _request("write")
        request["locks"] = ["job-queue", "event-inflight:ab"]
        request["skipLockedStatements"] = [1]
        engine.db.execute("BEGIN")
        _run(run_adapter_batch(request, _LockingTxn(engine), SOURCE))
        engine.db.execute("ROLLBACK")
        self.assertEqual(calls[0], ("lock", ["job-queue", "event-inflight:ab"]))
        self.assertEqual(sum(1 for c in calls if c[0] == "lock"), 1)
        self.assertEqual([c[1] for c in calls[1:4]], [False, True, False])
        # An adapter without `lock` refuses a request with locks before running it.
        engine.db.execute("BEGIN")
        before = len(engine.ran)
        with self.assertRaisesRegex(PluginError, "no transaction locks"):
            _run(run_adapter_batch(request, _Txn(engine), SOURCE))
        engine.db.execute("ROLLBACK")
        self.assertEqual(len(engine.ran), before)

    def test_a_batch_with_locks_never_streams(self) -> None:
        read = {
            "operationId": "r",
            "statements": [
                {
                    "sql": "SELECT 1",
                    "parameters": [],
                    "kind": "select",
                    "maxRows": 1,
                    "resultSelection": "rows",
                }
            ],
            "receipt": {"guestLen": 0, "guestHash": ""},
        }
        self.assertTrue(streams_incrementally(read))
        self.assertFalse(streams_incrementally({**read, "locks": ["job-queue"]}))


def _prior(hash_: str, status: str, payload: str) -> dict[str, Any]:
    values = [{"kind": "text", "value": v} for v in ("op", hash_, status, payload)]
    return {"rows": [{"values": values}], "columns": [], "rowsAffected": 0}


class RulesTest(unittest.TestCase):
    def test_wrap_shape_is_checked(self) -> None:
        partial = {"operationId": "op", "statements": [EMPTY], "timing": {}}
        with self.assertRaisesRegex(PluginError, "wrap returned 1 statements; expected 3"):
            guest_receipt_finalize_statements(partial, 1, "h", False)

    def test_skip_rules(self) -> None:
        self.assertTrue(should_skip_remaining_guest_work([_prior("h", "ok", "{}")], 3, "h"))
        self.assertFalse(should_skip_remaining_guest_work([_prior("h", "claimed", "")], 3, "h"))
        self.assertFalse(
            should_skip_remaining_guest_work(
                [_prior("h", "ok", GUEST_READ_ONLY_REPLAY_PAYLOAD)], 3, "h"
            )
        )
        self.assertFalse(should_skip_remaining_guest_work([EMPTY], 3, "h"))
        # An empty hash is still a receipt, for another request.
        self.assertTrue(should_skip_remaining_guest_work([_prior("", "ok", "")], 3, "h"))
        self.assertFalse(should_skip_remaining_guest_work([], 3, "h"))
        self.assertFalse(should_skip_remaining_guest_work([_prior("h", "ok", "{}")], 1, "h"))
        self.assertFalse(guest_batch_is_read_only([{"kind": "select"}], 1))  # type: ignore[list-item]
        self.assertTrue(
            guest_batch_is_read_only([{"kind": "select"}, {"kind": "select"}], 1)  # type: ignore[list-item]
        )
        self.assertFalse(guest_batch_is_read_only([], 0))
        short = {"rows": [{"values": [{"kind": "text", "value": "op"}]}], "columns": []}
        self.assertFalse(should_skip_remaining_guest_work([short], 3, "h"))  # type: ignore[list-item]
        odd = {
            "rows": [{"values": [{"kind": "text", "value": "op"}, {"kind": "int64", "value": 1}]}],
            "columns": [],
            "rowsAffected": 0,
        }
        partial = {
            "operationId": "op",
            "statements": [odd, EMPTY, {**EMPTY, "rowsAffected": 1}],
            "timing": {"attemptElapsedUs": 0, "dbExecutionUs": 0, "dbTimingSource": "t"},
        }
        self.assertEqual(len(guest_receipt_finalize_statements(partial, 1, "h", False)), 1)

    def test_payload_refuses_what_serde_cannot_decode(self) -> None:
        def reply(values: list[dict[str, Any]], **extra: Any) -> dict[str, Any]:
            stmt = {"rows": [{"values": values}], "columns": [], "rowsAffected": 0, **extra}
            return {
                "operationId": "op",
                "statements": [stmt],
                "timing": {"attemptElapsedUs": 0, "dbExecutionUs": 0, "dbTimingSource": "t"},
            }

        with self.assertRaisesRegex(PluginError, "non-finite"):
            guest_replay_payload(reply([{"kind": "float64", "value": float("nan")}]))
        with self.assertRaisesRegex(PluginError, "not a u64"):
            guest_replay_payload(reply([], rowsAffected=-1))
        with self.assertRaisesRegex(PluginError, "not a u64"):
            guest_replay_payload(reply([], rowsAffected=True))
        with self.assertRaisesRegex(PluginError, "unknown odd cell"):
            guest_replay_payload(reply([{"kind": "odd", "value": 1}]))
        self.assertEqual(
            guest_replay_payload(
                reply(
                    [
                        {"kind": "int64", "value": 9007199254740993},
                        {"kind": "boolean", "value": False},
                    ]
                )
            ),
            '{"operation_id":"op","statements":[{"rows":[{"values":[{"kind":"int64",'
            '"value":9007199254740993},{"kind":"boolean","value":false}]}],"columns":[],'
            '"rowsAffected":0}],"timing":{"attemptElapsedUs":0,"dbExecutionUs":0,'
            '"dbTimingSource":"t"}}',
        )

    def test_wide_rows_split_into_frames(self) -> None:
        def row(n: int) -> dict[str, Any]:
            return {
                "values": [
                    {"kind": "text", "value": "r" * n},
                    {"kind": "bytes", "value": bytes(8)},
                    {"kind": "int64", "value": 1},
                ]
            }

        reply = {
            "operationId": "wide",
            "statements": [
                {
                    "rows": [row(100 * 1024), row(100 * 1024), row(300 * 1024)]
                    + [row(10) for _ in range(50)],
                    "columns": [
                        {"name": "a", "dbType": "text"},
                        {"name": "b", "dbType": "bytes"},
                        {"name": "c", "dbType": "int64"},
                    ],
                    "rowsAffected": 0,
                }
            ],
            "timing": {"attemptElapsedUs": 1, "dbExecutionUs": 1, "dbTimingSource": "t"},
        }
        decoded = decode_execute_stream(encode_execute_stream(reply), LIMITS)
        self.assertEqual(len(decoded["statements"][0]["rows"]), 53)
        self.assertEqual(len(decoded["statements"][0]["rows"][2]["values"][0]["value"]), 300 * 1024)
        # With no target, one rows frame would pass a scalar and is halved.
        frames = encode_execute_stream(reply, frame_target_bytes=1 << 40)
        self.assertEqual(decode_execute_stream(frames, LIMITS), decoded)
