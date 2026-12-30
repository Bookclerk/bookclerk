#!/usr/bin/env python3
"""Sends each heavy pull request CI job to the lane with the shortest line.

The organization has 60 hosted runners (GitHub Team), and GitHub gives a ``merge_group``
run no priority over pull request runs. So pull request jobs wait in
**lanes**: job-level ``concurrency`` groups named ``ci-pr-lane-<n>`` with
``queue: max``, one running job per lane. The plan job runs this script on
a ``pull_request`` event to pick each of its jobs' lanes:

- Lanes ``0`` to ``BASE_LANES - 1`` are always open to pull requests.
  Together with CodeQL's and ClusterFuzzLite's own slots they make the 36
  runners pull requests may always hold, so the merge queue keeps at least
  24 whatever pull requests do.
- Lanes ``BASE_LANES`` to ``BASE_LANES + BORROWED_LANES - 1`` are lent to
  pull requests only while no ``merge_group`` CI run has a gating job
  running or waiting (its report-only jobs don't count), and only
  when nothing runs or waits in them, so each normally holds one job. When
  a merge group arrives, no new job enters them and they empty within one
  pull request job, giving the queue its runners back. There is no lock:
  plans that read the jobs API within the same few seconds, before either
  run's jobs exist, can each place a job in the same empty lane, so a lent
  lane holds at most one job per plan in that window and empties within
  that many jobs.
- Each job goes to the open lane with the fewest jobs running or waiting
  in it, counted from the jobs of every active pull request CI run. A run's
  own jobs count as they are placed, so they spread out. On a tie a base
  lane wins over a lent one, so lent lanes fill only when every base lane
  is busy; ties within each kind are broken by a shuffle seeded with the
  run id, so two plans finishing at once rarely pick the same lane.

Lane loads come from job names: a lane job's name ends in
``LABEL_PREFIX<n>`` on a pull request (``unit + integration tests · lane
3``). When the API can't be read, every job goes to a base lane in the
seeded order with no lane lent, which is the limit pull requests always
had.

CodeQL and ClusterFuzzLite have **slots** of their own (``SLOT_POOLS``):
fixed pools of groups, never lent and never shared with the lanes. With
``--slots WORKFLOW`` the script places that workflow's jobs in its pools the
same way, each in the slot with the fewest jobs running or waiting, read
from job names ending in ``SLOT_LABEL_PREFIX<pool>-<n>``.

The readers are sans-IO functions over the bytes the GitHub API returns,
so ``scripts/tests/test_ci_lanes.py`` drives the same code the workflow
does. See ``docs/contributing/ci.md#pull-request-lanes``.

Usage: ``ci_lanes.py --repo OWNER/NAME --run-id ID --outputs JSON`` with
``GH_TOKEN`` set, where ``JSON`` is the plan's resolve step outputs
(``toJSON(steps.resolve.outputs)``). Writes ``lanes=<JSON>`` to
``$GITHUB_OUTPUT`` (or stdout without it): an object from
``<job>-<leg>`` to ``{"group": ..., "label": ...}``. With
``--slots WORKFLOW --legs JSON`` (``JSON`` a list of matrix values) instead
of ``--outputs``, it writes ``slots=<JSON>``: an object from each matrix
value to the same shape.
"""

from __future__ import annotations

import argparse
import json
import os
import random
import re
import subprocess
import sys
from collections.abc import Callable, Mapping, Sequence

# The CI workflow whose runs share the lanes.
CI_WORKFLOW_FILE = "ci.yml"

# The path the API reports for that workflow.
CI_WORKFLOW_PATH = ".github/workflows/ci.yml"

# Lanes pull requests may always use. With CodeQL's seven slots and
# ClusterFuzzLite's three they hold at most 36 of the 60 runners, so the merge
# queue keeps 24: two merge groups' fan-outs at build concurrency 2.
BASE_LANES = 26

# Lanes lent to pull requests while the merge queue is idle, one job each:
# with them pull requests can use all 60 runners.
BORROWED_LANES = 24

# Every lane.
ALL_LANES = BASE_LANES + BORROWED_LANES

# The concurrency group of lane ``n`` is this prefix followed by ``n``.
GROUP_PREFIX = "ci-pr-lane-"

# A lane job's name ends in this text followed by the lane number.
LABEL_PREFIX = " · lane "

# Reads the lane number at the end of a job name.
LABEL_RE = re.compile(re.escape(LABEL_PREFIX) + r"(0|[1-9][0-9]?)\Z")

# CI jobs that wait in lanes on a pull request, longest first so the
# longest jobs get the emptiest lanes.
LANE_JOBS = ("test", "release", "check", "e2e", "postgres", "confinement", "native-gateway", "desktop", "tray", "site", "ui-visual")

# A slot job's name ends in this text followed by its pool, a dash and the
# slot number.
SLOT_LABEL_PREFIX = " · slot "

# Reads the pool and the slot number at the end of a job name.
SLOT_LABEL_RE = re.compile(re.escape(SLOT_LABEL_PREFIX) + r"([a-z]+)-([0-9])\Z")

# Each pool of slots: the prefix of its concurrency groups and how many it
# has. CodeQL's Rust analysis takes about an hour and its other languages a
# minute or two, so they wait apart.
SLOT_POOLS = {
    "rust": ("codeql-pr-slot-rust-", 5),
    "other": ("codeql-pr-slot-other-", 2),
    "fuzz": ("cflite-pr-slot-", 3),
}

# The pool of each workflow's jobs, by matrix value; ``None`` is every value
# not named.
SLOT_WORKFLOWS: dict[str, dict[str | None, str]] = {
    "codeql.yml": {"rust": "rust", None: "other"},
    "cflite-pr.yml": {None: "fuzz"},
}

# Jobs whose matrix has a fixed number of legs on a pull request. Jobs in
# ``MATRIX_OUTPUTS`` take theirs from a plan output; every other job has one.
FIXED_LEGS = {"postgres": 3}

# Jobs whose matrix is a JSON list in a plan output, one leg per entry: the
# confinement, native-gateway and tray jobs have one leg per runner label
# in ``os_matrix``, and the test job one per part in ``test_parts``.
MATRIX_OUTPUTS = {"confinement": "os_matrix", "native-gateway": "os_matrix", "tray": "os_matrix", "test": "test_parts"}

# Run statuses of a run that hasn't finished. A run whose jobs wait in a
# concurrency group is ``pending``.
ACTIVE_RUN_STATUSES = ("queued", "in_progress", "pending", "waiting", "requested")

# Job statuses of a job that holds or waits for a lane.
ACTIVE_JOB_STATUSES = frozenset({"queued", "in_progress", "pending", "waiting", "requested"})

# Text in the name of a report-only CI job (`REPORT_JOBS` in
# scripts/ci_plan/plan.py), which never holds the merge queue up.
REPORT_ONLY_LABEL = "report only"

# How many active pull request runs' jobs are read at most; a longer list
# is cut, so loads are a lower bound.
MAX_RUNS_READ = 40

# How long one `gh` call may take before the plan gives up on it.
GH_TIMEOUT_SECONDS = 30

# Runs `gh` with the given arguments and returns its stdout; raises
# `subprocess.CalledProcessError` when it fails.
Gh = Callable[[Sequence[str]], bytes]


def _load(raw: bytes) -> object:
    """Parses a JSON body, or returns None when it is not JSON.

    Args:
        raw: The body's bytes.

    Returns:
        The parsed value, or None.
    """
    try:
        return json.loads(raw)
    except (ValueError, UnicodeDecodeError, RecursionError):
        return None


def _is_int(value: object) -> bool:
    """Whether a JSON value is an integer (and not a boolean).

    Args:
        value: The value.

    Returns:
        True for a non-boolean ``int``.
    """
    return isinstance(value, int) and not isinstance(value, bool)


def active_runs(raw: bytes, repo: str, path: str = CI_WORKFLOW_PATH) -> tuple[list[int], list[int]] | None:
    """Reads one page of a workflow's runs: which merge group runs and pull request runs are active.

    Args:
        raw: The JSON body of ``GET /repos/{repo}/actions/workflows/{file}/runs``.
        repo: ``OWNER/NAME`` of this repository.
        path: The path the API reports for the workflow.

    Returns:
        ``(merge group run ids, pull request run ids)`` counting only runs of
        ``path`` in ``repo`` whose status is in
        ``ACTIVE_RUN_STATUSES``; None when the body is not a run listing or
        any entry is malformed, so the caller falls back.
    """
    doc = _load(raw)
    if not isinstance(doc, dict):
        return None
    runs = doc.get("workflow_runs")
    if not isinstance(runs, list):
        return None
    queue: list[int] = []
    prs: list[int] = []
    for run in runs:
        if not isinstance(run, dict):
            return None
        run_id, event, status = run.get("id"), run.get("event"), run.get("status")
        repository = run.get("repository")
        if not _is_int(run_id) or not isinstance(event, str) or not isinstance(status, str):
            return None
        if not isinstance(repository, dict) or repository.get("full_name") != repo or run.get("path") != path:
            continue
        if status not in ACTIVE_RUN_STATUSES:
            continue
        if event == "merge_group" and run_id > 0:
            queue.append(run_id)
        elif event == "pull_request" and run_id > 0:
            prs.append(run_id)
    return queue, prs


def queue_holds_runners(raw: bytes) -> bool | None:
    """Whether a merge group run still has a job that gates it running or waiting.

    A run stays active while its report-only jobs (``REPORT_ONLY_LABEL`` in
    the name, the Windows and macOS full suite) finish, often long after
    CI Gate has decided and the group has landed. Those jobs don't hold the
    queue up, so lanes are lent again once only they are left.

    Args:
        raw: The JSON body of ``GET /repos/{repo}/actions/runs/{id}/jobs``.

    Returns:
        True when any job whose status is in ``ACTIVE_JOB_STATUSES`` is not
        report-only, or the listing has no jobs yet (a run that has just
        started); None when the body is not a job listing or any entry is
        malformed, so the caller counts the queue as busy.
    """
    doc = _load(raw)
    if not isinstance(doc, dict):
        return None
    jobs = doc.get("jobs")
    if not isinstance(jobs, list):
        return None
    if not jobs:
        return True
    busy = False
    for job in jobs:
        if not isinstance(job, dict):
            return None
        name, status = job.get("name"), job.get("status")
        if not isinstance(name, str) or not isinstance(status, str):
            return None
        if status in ACTIVE_JOB_STATUSES and REPORT_ONLY_LABEL not in name:
            busy = True
    return busy


def slot_loads(raw: bytes) -> dict[tuple[str, int], int] | None:
    """Counts the jobs of one run that run or wait in each slot.

    Args:
        raw: The JSON body of ``GET /repos/{repo}/actions/runs/{id}/jobs``.

    Returns:
        A map from ``(pool, slot number)`` in ``SLOT_POOLS`` to the run's
        jobs whose status is in ``ACTIVE_JOB_STATUSES`` and whose name ends
        in that slot's label; None when the body is not a job listing or any
        entry is malformed.
    """
    doc = _load(raw)
    if not isinstance(doc, dict):
        return None
    jobs = doc.get("jobs")
    if not isinstance(jobs, list):
        return None
    loads: dict[tuple[str, int], int] = {}
    for job in jobs:
        if not isinstance(job, dict):
            return None
        name, status = job.get("name"), job.get("status")
        if not isinstance(name, str) or not isinstance(status, str):
            return None
        match = SLOT_LABEL_RE.search(name)
        if status not in ACTIVE_JOB_STATUSES or match is None:
            continue
        pool, slot = match.group(1), int(match.group(2))
        if pool in SLOT_POOLS and slot < SLOT_POOLS[pool][1]:
            loads[pool, slot] = loads.get((pool, slot), 0) + 1
    return loads


def assign_slots(
    workflow: str, legs: Sequence[str], loads: Mapping[tuple[str, int], int] | None, seed: int
) -> dict[str, tuple[str, int]]:
    """Picks a slot for each leg: the one of its pool with the shortest line.

    Args:
        workflow: A key of ``SLOT_WORKFLOWS``.
        legs: The run's matrix values, in placement order.
        loads: Jobs running or waiting per slot across active pull request
            runs, or None when they couldn't be read (then the legs go round
            their pool in seeded order).
        seed: The run id, which seeds the tie-break shuffle.

    Returns:
        A map from each leg to its ``(pool, slot number)``.
    """
    pools = SLOT_WORKFLOWS[workflow]
    rng = random.Random(seed)
    rank = {pool: rng.sample(range(size), size) for pool, (_, size) in SLOT_POOLS.items()}
    count = dict(loads or {})
    picked: dict[str, tuple[str, int]] = {}
    for leg in legs:
        pool = pools.get(leg, pools[None])
        slot = min(range(SLOT_POOLS[pool][1]), key=lambda n: (count.get((pool, n), 0), rank[pool][n]))
        count[pool, slot] = count.get((pool, slot), 0) + 1
        picked[leg] = (pool, slot)
    return picked


def slots_output(picked: Mapping[str, tuple[str, int]]) -> str:
    """Renders the ``slots`` output.

    Args:
        picked: The pool and slot of each leg.

    Returns:
        Compact ASCII JSON: each leg maps to its concurrency ``group`` and
        the ``label`` its job name ends in.
    """
    return json.dumps(
        {
            leg: {"group": f"{SLOT_POOLS[pool][0]}{slot}", "label": f"{SLOT_LABEL_PREFIX}{pool}-{slot}"}
            for leg, (pool, slot) in picked.items()
        },
        separators=(",", ":"),
        sort_keys=True,
    )


def lane_loads(raw: bytes) -> dict[int, int] | None:
    """Counts the jobs of one run that run or wait in each lane.

    Args:
        raw: The JSON body of ``GET /repos/{repo}/actions/runs/{id}/jobs``.

    Returns:
        A map from lane number (below ``ALL_LANES``) to the run's jobs whose
        status is in ``ACTIVE_JOB_STATUSES`` and whose name ends in that
        lane's label; None when the body is not a job listing or any entry
        is malformed.
    """
    doc = _load(raw)
    if not isinstance(doc, dict):
        return None
    jobs = doc.get("jobs")
    if not isinstance(jobs, list):
        return None
    loads: dict[int, int] = {}
    for job in jobs:
        if not isinstance(job, dict):
            return None
        name, status = job.get("name"), job.get("status")
        if not isinstance(name, str) or not isinstance(status, str):
            return None
        if status not in ACTIVE_JOB_STATUSES:
            continue
        match = LABEL_RE.search(name)
        if match is None:
            continue
        lane = int(match.group(1))
        if lane < ALL_LANES:
            loads[lane] = loads.get(lane, 0) + 1
    return loads


def planned_legs(outputs: Mapping[str, object]) -> list[str]:
    """Lists the ``<job>-<leg>`` keys of the lane jobs a plan runs.

    Args:
        outputs: The resolve step's outputs (``job_<job>`` is ``"true"``
            for a planned job; each output in ``MATRIX_OUTPUTS`` is a JSON
            list with one entry per leg).

    Returns:
        The keys, in ``LANE_JOBS`` order and then by leg. A matrix output
        that is missing, not a list or empty counts as one leg.
    """
    keys: list[str] = []
    for job in LANE_JOBS:
        if outputs.get(f"job_{job.replace('-', '_')}") != "true":
            continue
        legs = FIXED_LEGS.get(job, 1)
        if job in MATRIX_OUTPUTS:
            legs = 1
            raw = outputs.get(MATRIX_OUTPUTS[job])
            matrix = _load(raw.encode()) if isinstance(raw, str) else None
            if isinstance(matrix, list) and matrix:
                legs = len(matrix)
        keys.extend(f"{job}-{leg}" for leg in range(legs))
    return keys


def assign(keys: Sequence[str], loads: Mapping[int, int] | None, queue_active: bool, seed: int) -> dict[str, int]:
    """Picks a lane for each job leg: the open lane with the shortest line.

    Args:
        keys: The run's ``<job>-<leg>`` keys, in placement order.
        loads: Jobs running or waiting per lane across active pull request
            runs, or None when they couldn't be read (then no lane is lent
            and jobs go round the base lanes in seeded order).
        queue_active: Whether a ``merge_group`` CI run is active (then no
            lane is lent).
        seed: The run id, which seeds the tie-break shuffle.

    Returns:
        A map from each key to its lane number.
    """
    order = list(range(ALL_LANES))
    random.Random(seed).shuffle(order)
    rank = {lane: i for i, lane in enumerate(order)}
    count = {lane: (loads or {}).get(lane, 0) for lane in range(ALL_LANES)}
    lend = loads is not None and not queue_active
    picked: dict[str, int] = {}
    for key in keys:
        open_lanes = list(range(BASE_LANES))
        if lend:
            open_lanes += [lane for lane in range(BASE_LANES, ALL_LANES) if count[lane] == 0]
        lane = min(open_lanes, key=lambda n: (count[n], n >= BASE_LANES, rank[n]))
        count[lane] += 1
        picked[key] = lane
    return picked


def lanes_output(picked: Mapping[str, int]) -> str:
    """Renders the ``lanes`` plan output.

    Args:
        picked: The lane of each ``<job>-<leg>`` key.

    Returns:
        Compact ASCII JSON: each key maps to its concurrency ``group`` and
        the ``label`` its job name ends in.
    """
    return json.dumps(
        {key: {"group": f"{GROUP_PREFIX}{lane}", "label": f"{LABEL_PREFIX}{lane}"} for key, lane in picked.items()},
        separators=(",", ":"),
        sort_keys=True,
    )


def read_state(repo: str, own_run: int, gh: Gh) -> tuple[dict[int, int] | None, bool, str]:
    """Reads the lane loads and whether a merge group is active.

    Args:
        repo: ``OWNER/NAME`` of this repository.
        own_run: This run's id, whose jobs don't exist yet and are skipped.
        gh: Runs ``gh``.

    Returns:
        ``(loads, queue active, reason)``; loads are None when anything
        couldn't be read, and the queue then counts as active.
    """
    queue = False
    groups: list[int] = []
    runs: list[int] = []
    for status in ACTIVE_RUN_STATUSES:
        try:
            raw = gh(["api", f"repos/{repo}/actions/workflows/{CI_WORKFLOW_FILE}/runs?status={status}&per_page=100"])
        except subprocess.CalledProcessError:
            return None, True, f"could not list {status} CI runs"
        listed = active_runs(raw, repo)
        if listed is None:
            return None, True, f"unreadable {status} CI run listing"
        groups.extend(r for r in listed[0] if r not in groups)
        runs.extend(r for r in listed[1] if r != own_run and r not in runs)
    for run_id in groups[:MAX_RUNS_READ]:
        try:
            raw = gh(["api", f"repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"])
        except subprocess.CalledProcessError:
            return None, True, f"could not list the jobs of merge group run {run_id}"
        holds = queue_holds_runners(raw)
        if holds is None:
            return None, True, f"unreadable job listing of merge group run {run_id}"
        queue = queue or holds
    if len(groups) > MAX_RUNS_READ:
        queue = True
    loads: dict[int, int] = {}
    for run_id in runs[:MAX_RUNS_READ]:
        try:
            raw = gh(["api", f"repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"])
        except subprocess.CalledProcessError:
            return None, True, f"could not list the jobs of run {run_id}"
        run_loads = lane_loads(raw)
        if run_loads is None:
            return None, True, f"unreadable job listing of run {run_id}"
        for lane, n in run_loads.items():
            loads[lane] = loads.get(lane, 0) + n
    busy = sum(loads.values())
    return loads, queue, f"{len(runs)} active pull request runs, {busy} lane jobs, merge queue {'busy' if queue else 'idle'}"


def read_slot_state(
    repo: str, workflow: str, own_run: int, gh: Gh
) -> tuple[dict[tuple[str, int], int] | None, str]:
    """Reads how many jobs run or wait in each slot of a workflow's pools.

    Args:
        repo: ``OWNER/NAME`` of this repository.
        workflow: A key of ``SLOT_WORKFLOWS``.
        own_run: This run's id, whose jobs don't exist yet and are skipped.
        gh: Runs ``gh``.

    Returns:
        ``(loads, reason)``; loads are None when anything couldn't be read.
    """
    runs: list[int] = []
    for status in ACTIVE_RUN_STATUSES:
        try:
            raw = gh(["api", f"repos/{repo}/actions/workflows/{workflow}/runs?status={status}&per_page=100"])
        except subprocess.CalledProcessError:
            return None, f"could not list {status} {workflow} runs"
        listed = active_runs(raw, repo, f".github/workflows/{workflow}")
        if listed is None:
            return None, f"unreadable {status} {workflow} run listing"
        runs.extend(r for r in listed[1] if r != own_run and r not in runs)
    loads: dict[tuple[str, int], int] = {}
    for run_id in runs[:MAX_RUNS_READ]:
        try:
            raw = gh(["api", f"repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"])
        except subprocess.CalledProcessError:
            return None, f"could not list the jobs of run {run_id}"
        run_loads = slot_loads(raw)
        if run_loads is None:
            return None, f"unreadable job listing of run {run_id}"
        for slot, n in run_loads.items():
            loads[slot] = loads.get(slot, 0) + n
    return loads, f"{len(runs)} active pull request runs, {sum(loads.values())} slot jobs"


def write_result(output: str, summary: str) -> None:
    """Writes the step's output and summary line.

    Args:
        output: The ``name=value`` line, for ``$GITHUB_OUTPUT`` or stdout
            without it.
        summary: The line for ``$GITHUB_STEP_SUMMARY``, when that is set.
    """
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a", encoding="utf-8") as fh:
            fh.write(f"{output}\n")
    else:
        print(output)
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write(f"{summary}\n")


def place_slots(repo: str, workflow: str, run_id: int, legs: Sequence[str], gh: Gh) -> None:
    """Places a run's legs in their pools and writes the ``slots`` output.

    Args:
        repo: ``OWNER/NAME`` of this repository.
        workflow: A key of ``SLOT_WORKFLOWS``.
        run_id: This run's id.
        legs: The run's matrix values.
        gh: Runs ``gh``.
    """
    loads, reason = read_slot_state(repo, workflow, run_id, gh)
    picked = assign_slots(workflow, legs, loads, run_id)
    line = f"{reason}; {len(picked)} jobs placed" + ("" if loads is not None else " (fallback: by run id)")
    print(line)
    write_result(f"slots={slots_output(picked)}", f"Pull request slots: {line}")


def run_gh(args: Sequence[str]) -> bytes:
    """Runs ``gh`` and returns its stdout.

    Args:
        args: The arguments after ``gh``.

    Returns:
        What ``gh`` printed.

    Raises:
        subprocess.CalledProcessError: When ``gh`` exits non-zero or takes
            longer than ``GH_TIMEOUT_SECONDS``.
    """
    try:
        return subprocess.run(["gh", *args], check=True, capture_output=True, timeout=GH_TIMEOUT_SECONDS).stdout
    except subprocess.TimeoutExpired as err:
        raise subprocess.CalledProcessError(124, err.cmd) from err


def main(argv: Sequence[str] | None = None, gh: Gh = run_gh) -> int:
    """Command-line entry point.

    Args:
        argv: Arguments without the program name; ``sys.argv[1:]`` when None.
        gh: Runs ``gh``.

    Returns:
        0, also when the API couldn't be read (jobs then use base lanes, or
        their pool's slots in seeded order);
        2 on bad arguments.
    """
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--repo", required=True)
    parser.add_argument("--run-id", required=True, type=int)
    parser.add_argument("--outputs", help="the resolve step's outputs as JSON")
    parser.add_argument("--slots", choices=sorted(SLOT_WORKFLOWS), help="place this workflow's jobs in its slots")
    parser.add_argument("--legs", help="with --slots, the matrix values as a JSON list")
    args = parser.parse_args(argv)
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", args.repo) or args.run_id <= 0:
        print("ci_lanes: bad --repo or --run-id", file=sys.stderr)
        return 2
    if args.slots is not None:
        legs = _load((args.legs or "").encode())
        if args.outputs is not None or not isinstance(legs, list) or not all(isinstance(leg, str) for leg in legs):
            print("ci_lanes: --slots takes --legs with a JSON list of strings, and no --outputs", file=sys.stderr)
            return 2
        place_slots(args.repo, args.slots, args.run_id, legs, gh)
        return 0
    outputs = _load((args.outputs or "").encode())
    if args.legs is not None or not isinstance(outputs, dict):
        print("ci_lanes: bad --outputs, or --legs without --slots", file=sys.stderr)
        return 2
    keys = planned_legs(outputs)
    if keys:
        loads, queue, reason = read_state(args.repo, args.run_id, gh)
    else:
        loads, queue, reason = {}, False, "no lane jobs planned"
    picked = assign(keys, loads, queue, args.run_id)
    lent = sum(1 for lane in picked.values() if lane >= BASE_LANES)
    line = f"{reason}; {len(picked)} jobs placed, {lent} in lent lanes" + (
        "" if loads is not None else " (fallback: base lanes only)"
    )
    print(line)
    write_result(f"lanes={lanes_output(picked)}", f"Pull request lanes: {line}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
