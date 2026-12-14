"""``[[metrics.datasets]]`` bindings: point checks, the shared budget and the send."""

from __future__ import annotations

import asyncio
from typing import Any

import pytest

from bookclerk_plugin_sdk.workerd import (
    MAX_DATA_POINT_BLOB_BYTES,
    MAX_DATA_POINTS_PER_INVOCATION,
    MetricsDataset,
    PluginError,
    _invocation_env,
    _settle_author_call,
    wire_data_point,
)


class FakeTransport:
    """A settled transport that records each ``writeDataPoints`` batch."""

    def __init__(self, fail: bool = False) -> None:
        self.batches: list[list[dict[str, Any]]] = []
        self.fail = fail

    async def settle(self, method: str, args: list[Any]) -> dict[str, Any]:
        assert method == "writeDataPoints"
        self.batches.append(args[0])
        if self.fail:
            return {"err": {"code": "unavailable", "message": "down", "details": ""}}
        return {"ok": {"accepted": len(args[0])}}


def test_wire_data_point_encodes_bytes_and_defaults() -> None:
    assert wire_data_point(None) == {"blobs": [], "doubles": [], "indexes": []}
    assert wire_data_point(
        {"blobs": ["libro", None, b"\x01\x02"], "doubles": [1, 2.5], "indexes": [b"k"]}
    ) == {
        "blobs": ["libro", None, {"b64": "AQI="}],
        "doubles": [1.0, 2.5],
        "indexes": [{"b64": "aw=="}],
    }


@pytest.mark.parametrize(
    ("point", "message"),
    [
        ({"blobs": ["x"] * 21}, "21 blobs; max is 20"),
        ({"doubles": [1.0] * 21}, "21 doubles; max is 20"),
        ({"indexes": ["a", "b"]}, "2 indexes; max is 1"),
        ({"doubles": [float("nan")]}, "double1 must be a finite number"),
        ({"doubles": [1.0, float("inf")]}, "double2 must be a finite number"),
        ({"doubles": [True]}, "double1 must be a finite number"),
        ({"doubles": ["1"]}, "double1 must be a finite number"),
        ({"blobs": [1]}, "blob1 must be a str, bytes or None"),
        ({"blobs": "abc"}, "must be lists"),
        ({"blobs": ["x" * (MAX_DATA_POINT_BLOB_BYTES + 1)]}, "max is 16384"),
        ({"indexes": ["é" * 49]}, "index is 98 bytes; max is 96"),
    ],
)
def test_wire_data_point_rejects_each_limit(point: dict[str, Any], message: str) -> None:
    with pytest.raises(PluginError) as err:
        wire_data_point(point)
    assert err.value.wire_code == "invalid_params"
    assert message in str(err.value)


def test_points_are_batched_and_sent_before_the_dispatch_answers() -> None:
    transport = FakeTransport()

    class Target:
        async def bookclerkJob(self) -> str:  # noqa: N802 - dispatch name
            env = _invocation_env(
                None, {"metricsDatasets": [{"name": "DOWNLOADS", "dataset": transport}]}
            )
            assert isinstance(env.DOWNLOADS, MetricsDataset)
            env.DOWNLOADS.write_data_point({"blobs": ["libro"], "doubles": [1]})
            env.DOWNLOADS.write_data_point({"blobs": ["chirp"], "doubles": [2]})
            assert transport.batches == []
            return "done"

    async def run() -> Any:
        return await _settle_author_call(Target(), ("bookclerkJob",), "bookclerkJob", [])

    reply = asyncio.run(run())
    assert reply == {"ok": "done"}
    assert transport.batches == [
        [
            {"blobs": ["libro"], "doubles": [1.0], "indexes": []},
            {"blobs": ["chirp"], "doubles": [2.0], "indexes": []},
        ]
    ]


def test_points_are_sent_when_the_handler_fails_and_a_failed_send_is_not_raised() -> None:
    transport = FakeTransport(fail=True)

    class Target:
        async def bookclerkJob(self) -> None:  # noqa: N802 - dispatch name
            env = _invocation_env(None, {"metricsDatasets": [{"name": "M", "dataset": transport}]})
            env.M.write_data_point({"doubles": [1]})
            raise PluginError.from_wire("not_found", "gone")

    reply = asyncio.run(_settle_author_call(Target(), ("bookclerkJob",), "bookclerkJob", []))
    assert reply["err"]["code"] == "not_found"
    assert len(transport.batches) == 1


def test_one_budget_is_shared_by_every_dataset_binding_of_an_invocation() -> None:
    transport = FakeTransport()

    async def run() -> None:
        env = _invocation_env(
            None,
            {
                "metricsDatasets": [
                    {"name": "A", "dataset": transport},
                    {"name": "B", "dataset": transport},
                    {"name": "", "dataset": transport},
                    {"name": "C"},
                ]
            },
        )
        assert env.get("C", "absent") == "absent"
        for i in range(MAX_DATA_POINTS_PER_INVOCATION):
            (env.A if i % 2 else env.B).write_data_point({"doubles": [i]})
        with pytest.raises(PluginError) as err:
            env.A.write_data_point({"doubles": [1]})
        assert err.value.wire_code == "limit_exceeded"
        # A bad point is refused before the budget is checked.
        with pytest.raises(PluginError) as bad:
            env.B.write_data_point({"doubles": [float("nan")]})
        assert bad.value.wire_code == "invalid_params"
        await asyncio.sleep(0)
        await asyncio.sleep(0)

    asyncio.run(run())
    assert sum(len(batch) for batch in transport.batches) == MAX_DATA_POINTS_PER_INVOCATION
    # A later invocation starts with a fresh budget.
    later = _invocation_env(None, {"metricsDatasets": [{"name": "A", "dataset": transport}]})

    async def again() -> None:
        later.A.write_data_point({"doubles": [1]})
        await asyncio.sleep(0)

    asyncio.run(again())
