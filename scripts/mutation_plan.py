#!/usr/bin/env python3
"""Chooses what a Rust mutation testing run tests, and remembers what is left.

More code merges in a day than one night can mutate, so a run cannot test
everything that changed since the last one
(``docs/contributing/ci.md#rust``). This keeps the rest on a list that every
run carries forward, and chooses from it so that no package waits behind
another for long:

- **The state** (``State``) is a JSON file each scheduled run stores as an
  artifact and the next one reads. For each changed file it holds the commit
  before its oldest untested change, and the functions tested since. A
  file's line numbers then always come from a diff against today's ``HEAD``.
- **The unit** is a function. It counts as tested once one of its mutants
  ran, chosen at random, so a night covers many functions instead of every
  mutant of a few: about as many functions change in a day as a night can
  try mutants. Leftover time goes to the remaining mutants.
- **The order** is by package, the one tested longest ago first. Each gets a
  slice of time, and the slices are spread over the run's parallel jobs.

A weekly **security pass** chooses in the same way from every function of
the packages in ``scripts/mutation_security.toml``, changed or not, and goes
on each week where it stopped.

Usage, from the root of a full-history checkout with cargo-mutants installed:

- ``mutation_plan.py plan --pass changed|security --out DIR --jobs N --seed N
  [--base REV]`` reads the last scheduled run's state from the GitHub API
  (``GH_TOKEN``, ``GITHUB_REPOSITORY``) and writes ``plan.json``. ``--base``
  ignores the state and tests one range.
- ``mutation_plan.py select --plan FILE --job N --diff FILE`` prints one
  job's cargo-mutants arguments, NUL-separated, and writes the diff they
  name.
- ``mutation_plan.py finish --plan FILE --results DIR --state FILE`` writes
  the state after the run.

Everything but the commands is sans-IO, so
``scripts/tests/test_mutation_plan.py`` drives the same code.
"""

from __future__ import annotations

import argparse
import datetime
import io
import json
import os
import random
import re
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from collections import defaultdict
from collections.abc import Iterable
from dataclasses import dataclass, field
from pathlib import Path

import mutation_base

#: The state's format; a state of another version is refused.
STATE_VERSION = 1

#: The artifact a scheduled run keeps its state in, and the file inside.
STATE_ARTIFACT = "mutation-state-rust"
STATE_FILE = "state.json"

#: Largest state read, in bytes. Every function of the workspace takes about 2 MiB.
MAX_STATE_BYTES = 32 * 1024 * 1024

#: The two passes: code that changed, and all security code.
CHANGED, SECURITY = "changed", "security"

#: Functions tested of a file that changed only outside function bodies.
WIDENED_FUNCTIONS = 5

#: Seconds one job's mutants may be expected to take, which leaves its
#: 4 hours room for the first build and for estimates that are too low.
JOB_SECONDS = 180 * 60

#: Seconds of mutants a package gets before the next package's turn.
SLICE_SECONDS = 40 * 60

#: Seconds a package costs a job before its first mutant: building and
#: running its tests unmutated.
PACKAGE_SECONDS = 5 * 60

#: Seconds one mutant takes in a package no run has timed yet.
DEFAULT_MUTANT_SECONDS = 60.0

#: Outcomes in ``outcomes.json`` that mean the mutant was tried.
TRIED = frozenset({"CaughtMutant", "MissedMutant", "Timeout", "Unviable"})

#: A Rust file's path as git and cargo-mutants write it. The first character
#: rules out options and absolute paths.
RUST_PATH = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9_.+/-]{0,400}\.rs$")

#: A Cargo package name.
PACKAGE = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9_-]{0,99}$")

#: A calendar day, ``YYYY-MM-DD``.
DAY = re.compile(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$")

#: A hunk header of a ``git diff -U0``: the new side's first line and count.
HUNK = re.compile(r"^@@ -[0-9]+(?:,[0-9]+)? \+([0-9]+)(?:,([0-9]+))? @@")


@dataclass
class Waiting:
    """A changed file whose functions have not all been tested."""

    #: The commit before the file's oldest untested change.
    base: str
    #: The functions tested since, by name.
    done: list[str] = field(default_factory=list)


@dataclass
class State:
    """What scheduled runs carry forward."""

    #: The commit whose changes are all accounted for: tested, or waiting.
    head: str
    #: Changed files with untested functions, by path.
    waiting: dict[str, Waiting] = field(default_factory=dict)
    #: The day each package was last tested, by pass and package.
    last: dict[str, dict[str, str]] = field(default_factory=lambda: {CHANGED: {}, SECURITY: {}})
    #: Security functions tested in this round, by path. A package's files
    #: are removed once all its functions were, which starts its next round.
    security: dict[str, list[str]] = field(default_factory=dict)
    #: Measured seconds per mutant, by package.
    seconds: dict[str, float] = field(default_factory=dict)


def _names(value: object) -> list[str]:
    """Return ``value`` when it is a list of strings.

    Raises:
        ValueError: It is anything else.
    """
    if not isinstance(value, list) or not all(isinstance(name, str) for name in value):
        raise ValueError("not a list of names")
    return value


def _table(value: object, key: re.Pattern[str]) -> dict[str, object]:
    """Return ``value`` when it is an object whose keys all match ``key``.

    Raises:
        ValueError: It is anything else.
    """
    if not isinstance(value, dict) or not all(key.fullmatch(name) and ".." not in name for name in value):
        raise ValueError("not a table with the expected keys")
    return value


def parse_state(raw: bytes) -> State:
    """Parse the state a scheduled run stored.

    It comes back through the GitHub API, and its paths and commits end up
    in git's arguments, so everything is checked.

    Args:
        raw: The contents of ``state.json``.

    Returns:
        The state.

    Raises:
        ValueError: The bytes are not a state of this version. Starting over
            would forget the waiting code, so the run must fail instead.
    """
    try:
        doc = json.loads(raw.decode("utf-8"))
    except RecursionError as err:
        raise ValueError("nested too deeply") from err
    if not isinstance(doc, dict) or type(doc.get("version")) is not int or doc["version"] != STATE_VERSION:
        raise ValueError("not a state of this version")
    head = doc.get("head")
    if not isinstance(head, str) or not mutation_base.SHA.fullmatch(head):
        raise ValueError("head is not a commit")
    waiting = {}
    for path, entry in _table(doc.get("waiting"), RUST_PATH).items():
        if not isinstance(entry, dict) or not isinstance(entry.get("base"), str) or not mutation_base.SHA.fullmatch(entry["base"]):
            raise ValueError("a waiting file has no base commit")
        waiting[path] = Waiting(entry["base"], _names(entry.get("done")))
    last: dict[str, dict[str, str]] = {}
    for name in (CHANGED, SECURITY):
        days = _table(_table(doc.get("last"), PACKAGE).get(name), PACKAGE)
        if not all(isinstance(day, str) and DAY.fullmatch(day) for day in days.values()):
            raise ValueError("a package's last day is not a day")
        last[name] = {package: str(day) for package, day in days.items()}
    security = {path: _names(names) for path, names in _table(doc.get("security"), RUST_PATH).items()}
    seconds = {}
    for package, value in _table(doc.get("seconds"), PACKAGE).items():
        if type(value) not in (int, float) or not 0 < value < 86400:
            raise ValueError("a package's seconds are out of range")
        seconds[package] = float(value)
    return State(head, waiting, last, security, seconds)


def write_state(state: State) -> str:
    """Serialize ``state`` for ``parse_state``."""
    return json.dumps(
        {
            "version": STATE_VERSION,
            "head": state.head,
            "waiting": {path: {"base": w.base, "done": sorted(set(w.done))} for path, w in sorted(state.waiting.items())},
            "last": state.last,
            "security": {path: sorted(set(names)) for path, names in sorted(state.security.items())},
            "seconds": {package: round(value, 1) for package, value in sorted(state.seconds.items())},
        }
    )


@dataclass(frozen=True)
class Mutant:
    """One mutant ``cargo mutants --list --json`` printed."""

    #: The full name, ``path:line:col: replace … with …``.
    name: str
    #: The package whose tests it runs.
    package: str
    #: The file it changes.
    path: str
    #: The function it is in; empty outside any function.
    function: str
    #: The function's first and last line, or the mutant's own outside one.
    lines: tuple[int, int]


def parse_mutants(text: str) -> list[Mutant]:
    """Parse ``cargo mutants --list --json``, written in the same job.

    Args:
        text: The JSON listing; empty when there are no mutants.

    Returns:
        The mutants in listing order, each name once.

    Raises:
        ValueError: The listing is not JSON.
        KeyError: An entry lacks a field, as after a format change.
    """
    mutants = {}
    for entry in json.loads(text) if text.strip() else []:
        function = entry.get("function") or {}
        span = function.get("span") or entry["span"]
        mutants[entry["name"]] = Mutant(
            entry["name"],
            entry["package"],
            entry["file"],
            function.get("function_name", ""),
            (span["start"]["line"], span["end"]["line"]),
        )
    return list(mutants.values())


def changed_lines(diff: str) -> dict[str, list[tuple[int, int]]]:
    """Read the changed line ranges of each Rust file in a ``git diff -U0``.

    Args:
        diff: The diff, with ``a/`` and ``b/`` prefixes.

    Returns:
        By new path, the first and last line of each hunk on the new side. A
        pure deletion gives the two lines around it. Deleted files are left
        out.
    """
    ranges: dict[str, list[tuple[int, int]]] = {}
    path, header = "", False
    for line in diff.split("\n"):
        if line.startswith("diff --git "):
            path, header = "", True
        elif header and line.startswith("+++ b/") and line.endswith(".rs"):
            path = line[len("+++ b/") :]
            ranges[path] = []
        elif match := HUNK.match(line):
            header = False
            if path:
                start, count = int(match[1]), int(match[2] or 1)
                ranges[path].append((start, start + count - 1) if count else (start, start + 1))
    return ranges


def carry(state: State, base: str, head: str, changed: Iterable[str], tracked: set[str]) -> None:
    """Add what merged since the last run to the waiting files.

    Args:
        state: The last run's state, updated in place.
        base: The commit the last run covered up to.
        head: The commit this run tests.
        changed: The Rust files that changed between the two.
        tracked: Every file at ``head``; waiting files that are gone are
            dropped.
    """
    for path in changed:
        if RUST_PATH.fullmatch(path):
            state.waiting.setdefault(path, Waiting(base))
    for path in [path for path in state.waiting if path not in tracked]:
        del state.waiting[path]
    state.head = head


def forget_changed(state: State, mutants: Iterable[Mutant], lines: dict[str, list[tuple[int, int]]]) -> None:
    """Make tested functions wait again when they changed since.

    Args:
        state: The state, updated in place.
        mutants: The waiting files' mutants, for the functions' lines.
        lines: The lines that changed since the last run
            (``changed_lines``).
    """
    touched = {
        (m.path, m.function)
        for m in mutants
        if any(start <= m.lines[1] and m.lines[0] <= end for start, end in lines.get(m.path, []))
    }
    for path, waiting in state.waiting.items():
        waiting.done = [name for name in waiting.done if (path, name) not in touched]


def widen(mutants: list[Mutant], bases: dict[str, str]) -> list[Mutant]:
    """Choose functions to test in files that changed only outside functions.

    Args:
        mutants: Every mutant of those files.
        bases: The files' base commits. The choice follows the base, so a
            file that waits several nights keeps the same functions.

    Returns:
        The mutants of up to ``WIDENED_FUNCTIONS`` functions per file.
    """
    functions: dict[str, set[str]] = defaultdict(set)
    for mutant in mutants:
        functions[mutant.path].add(mutant.function)
    kept = set()
    for path, names in functions.items():
        rng = random.Random(f"{bases.get(path, '')}:{path}")
        kept |= {(path, name) for name in rng.sample(sorted(names), min(WIDENED_FUNCTIONS, len(names)))}
    return [m for m in mutants if (m.path, m.function) in kept]


@dataclass
class Selection:
    """What a run tests."""

    #: The names of each parallel job's mutants.
    jobs: list[list[str]]
    #: The mutant that must run for a function to count as tested, by path
    #: and function, for the functions chosen.
    required: dict[str, dict[str, str]]
    #: The job each chosen package is tested in.
    homes: dict[str, int]


def select(mutants: list[Mutant], state: State, which: str, jobs: int, seed: int) -> Selection:
    """Choose a run's mutants.

    Packages take turns, the one tested longest ago first (never tested
    before any other). In a turn a package gets ``SLICE_SECONDS`` of
    mutants: first one of each function, in random order, then the rest.
    All of a package's mutants stay in one job, so its tests are built and
    checked once. Turns go on until the jobs are full or nothing is left.

    Args:
        mutants: The mutants of every function that waits.
        state: The state, for the packages' last days and seconds.
        which: The pass, ``CHANGED`` or ``SECURITY``.
        jobs: The most parallel jobs to use (at least 1).
        seed: Varies the random choices from run to run.

    Returns:
        The selection; it has no job when no mutant waits.
    """
    functions: dict[str, dict[tuple[str, str], list[Mutant]]] = defaultdict(lambda: defaultdict(list))
    for mutant in mutants:
        functions[mutant.package][mutant.path, mutant.function].append(mutant)
    # Each package's work, in order: one mutant of each function, then the
    # others.
    work: dict[str, list[Mutant]] = {}
    for package, by_function in functions.items():
        rng = random.Random(f"{seed}:{package}")
        first, rest = [], []
        for key in rng.sample(sorted(by_function), len(by_function)):
            found = rng.sample(by_function[key], len(by_function[key]))
            first.append(found[0])
            rest += found[1:]
        work[package] = first + rng.sample(rest, len(rest))
    order = sorted(work, key=lambda p: (state.last[which].get(p, ""), random.Random(f"{seed}:{p}").random()))
    picked: list[list[str]] = [[] for _ in range(max(jobs, 1))]
    load = [0.0] * len(picked)
    selection = Selection([], {}, {})
    position = dict.fromkeys(order, 0)
    progress = True
    while progress:
        progress = False
        for package in order:
            if position[package] == len(work[package]):
                continue
            job = selection.homes.get(package)
            setup = 0.0
            if job is None:
                job, setup = min(range(len(load)), key=load.__getitem__), PACKAGE_SECONDS
            cost = min(state.seconds.get(package, DEFAULT_MUTANT_SECONDS), SLICE_SECONDS)
            left = min(SLICE_SECONDS, JOB_SECONDS - load[job] - setup)
            while position[package] < len(work[package]) and cost <= left:
                mutant = work[package][position[package]]
                left -= cost
                load[job] += setup + cost
                setup = 0.0
                selection.homes[package] = job
                picked[job].append(mutant.name)
                if position[package] < len(functions[package]):
                    selection.required.setdefault(mutant.path, {})[mutant.function] = mutant.name
                position[package] += 1
                progress = True
    # Close the gaps, so jobs are numbered from 0 without an empty one.
    used = [job for job, names in enumerate(picked) if names]
    selection.jobs = [picked[job] for job in used]
    selection.homes = {package: used.index(job) for package, job in selection.homes.items()}
    return selection


@dataclass
class JobResult:
    """What one job of the run reported."""

    #: The names of the mutants it tried.
    tried: set[str] = field(default_factory=set)
    #: Seconds each tried mutant took, by package.
    seconds: dict[str, list[float]] = field(default_factory=dict)
    #: Whether the workflow stopped it before it was done.
    stopped: bool = False


def parse_outcomes(text: str, *, stopped: bool) -> JobResult:
    """Parse cargo-mutants' ``outcomes.json``, written in the same run.

    Args:
        text: The file's contents; empty when the job left none.
        stopped: Whether the workflow stopped the job.

    Returns:
        The mutants that were tried. A cut-off or missing file gives none,
        so its functions wait for the next run.
    """
    result = JobResult(stopped=stopped)
    try:
        outcomes = json.loads(text)["outcomes"]
    except (ValueError, KeyError, TypeError):
        return result
    for outcome in outcomes:
        scenario = outcome.get("scenario")
        if not isinstance(scenario, dict) or outcome.get("summary") not in TRIED:
            continue
        mutant = scenario["Mutant"]
        result.tried.add(mutant["name"])
        result.seconds.setdefault(mutant["package"], []).append(sum(phase["duration"] for phase in outcome["phase_results"]))
    return result


def finish(
    state: State,
    which: str,
    functions: dict[str, dict[str, list[str]]],
    selection: Selection,
    results: list[JobResult],
    today: str,
) -> None:
    """Record what a run tested.

    Args:
        state: The planned state, updated in place.
        which: The pass that ran.
        functions: Every function that was waiting (or, in the security
            pass, every function), by package and path.
        selection: What the run was given to test.
        results: Each job's result, in the selection's order.
        today: The run's day, ``YYYY-MM-DD``.
    """
    tried = set().union(*(result.tried for result in results))
    tested = {
        path: [name for name, mutant in names.items() if mutant in tried] for path, names in selection.required.items()
    }
    for package, by_path in functions.items():
        done = {path: set(tested.get(path, [])) for path in by_path}
        if which == CHANGED:
            for path, names in by_path.items():
                waiting = state.waiting.get(path)
                if waiting is None:
                    continue
                waiting.done = sorted(set(waiting.done) | done[path])
                if set(waiting.done).issuperset(names):
                    del state.waiting[path]
        else:
            for path, names in by_path.items():
                # Names that are gone from the file are dropped here.
                kept = (set(state.security.get(path, [])) | done[path]) & set(names)
                if kept:
                    state.security[path] = sorted(kept)
                else:
                    state.security.pop(path, None)
            if all(set(state.security.get(path, [])).issuperset(names) for path, names in by_path.items()):
                for path in by_path:
                    state.security.pop(path, None)
    for package, job in selection.homes.items():
        result = results[job]
        times = result.seconds.get(package, [])
        if times:
            mean = max(sum(times) / len(times), 0.1)
            old = state.seconds.get(package)
            state.seconds[package] = min(mean if old is None else (mean + old) / 2, 86399.0)
        # A package a stopped job never reached keeps its place in line. One
        # whose job failed loses it, or it would fail first every night.
        if times or not result.stopped:
            state.last[which][package] = today


def by_file(mutants: Iterable[Mutant]) -> dict[str, dict[str, list[str]]]:
    """Group the mutants' functions by package and path, each named once."""
    found: dict[str, dict[str, list[str]]] = {}
    for mutant in mutants:
        names = found.setdefault(mutant.package, {}).setdefault(mutant.path, [])
        if mutant.function not in names:
            names.append(mutant.function)
    return found


def rust_regex(name: str) -> str:
    """Write a regex, as cargo-mutants' ``--re`` takes one, that matches only ``name``."""
    return "^" + re.sub(r"([\\.+*?()|\[\]{}^$#&~-])", r"\\\1", name) + "$"


def line_hunks(path: str, source: str, lines: list[int]) -> str:
    """Write a diff section that marks ``lines`` of ``path`` as added.

    cargo-mutants tests the mutants on a diff's added lines and checks that
    each added line matches the file, so the section copies each selected
    line verbatim. Runs of consecutive lines share a hunk.

    Args:
        path: The file, relative to the repository root.
        source: Its contents.
        lines: The 1-based lines to mark, sorted; lines past the end are
            skipped.

    Returns:
        The section, or an empty string when no line is in the file.
    """
    # The same split as Rust's `str::lines`, which cargo-mutants compares with.
    text = source.split("\n")
    if text and text[-1] == "":
        text.pop()
    text = [t.removesuffix("\r") for t in text]
    runs: list[list[int]] = []
    for line in lines:
        if not 0 < line <= len(text):
            continue
        if runs and runs[-1][-1] + 1 == line:
            runs[-1].append(line)
        else:
            runs.append([line])
    if not runs:
        return ""
    out = [f"diff --git a/{path} b/{path}\n", f"--- a/{path}\n", f"+++ b/{path}\n"]
    for run in runs:
        out.append(f"@@ -{run[0] - 1},0 +{run[0]},{len(run)} @@\n")
        out += [f"+{text[line - 1]}\n" for line in run]
    return "".join(out)


def marking_diff(names: Iterable[str], root: Path) -> str:
    """Write a diff that marks the first line of each mutant.

    ``--re`` alone is not enough: cargo-mutants does not apply it to the
    mutants that delete a struct field, so it would test every one of those
    in the job's packages. ``--in-diff`` applies to all.

    Args:
        names: The mutants, ``path:line:col: …``.
        root: The checkout.

    Returns:
        The diff, for ``cargo mutants --in-diff``.
    """
    lines: dict[str, set[int]] = defaultdict(set)
    for name in names:
        path, line, _ = name.split(":", 2)
        lines[path].add(int(line))
    return "".join(line_hunks(path, (root / path).read_text(encoding="utf-8"), sorted(found)) for path, found in sorted(lines.items()))


def _run(*args: str) -> str:
    """Run a command and return its output; its errors go to the log.

    Raises:
        subprocess.CalledProcessError: The command failed.
    """
    return subprocess.run(args, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace", check=True).stdout


def _diff(base: str, *args: str) -> str:
    """Diff ``base`` with ``HEAD``, whatever git's configuration says."""
    return _run("git", "diff", "--no-ext-diff", "--no-color", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/", base, "HEAD", *args)


def _changed_files(base: str) -> list[str]:
    """List the files that differ between ``base`` and ``HEAD`` and still exist."""
    return [path for path in _diff(base, "--name-only", "--diff-filter=d", "-z").split("\0") if path]


def _last_state() -> State | None:
    """Fetch the newest state a scheduled run on this branch stored.

    Only this workflow's own scheduled runs are asked, so no pull request's
    artifact can take its place.

    Returns:
        The state, or ``None`` when none of the last 100 runs has one.

    Raises:
        ValueError: The stored state is malformed or its commits are not
            ancestors of ``HEAD``.
        subprocess.CalledProcessError: The GitHub API could not be asked.
            The run then fails, as starting over would forget what waits.
    """
    repository, branch = os.environ["GITHUB_REPOSITORY"], os.environ.get("GITHUB_REF_NAME", "main")
    if not re.fullmatch(r"[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}", repository) or not mutation_base.REVISION.match(branch):
        raise ValueError("unexpected repository or branch name")
    runs = _run(
        "gh", "api", f"repos/{repository}/actions/workflows/mutation.yml/runs?branch={branch}&event=schedule&status=completed&per_page=100",
        "--jq", ".workflow_runs[].id",
    )  # fmt: skip
    for run in runs.split():
        found = _run(
            "gh", "api", f"repos/{repository}/actions/runs/{int(run)}/artifacts?name={STATE_ARTIFACT}",
            "--jq", ".artifacts[] | select(.expired == false) | .id",
        ).split()  # fmt: skip
        if not found:
            continue
        archive = subprocess.run(
            ["gh", "api", f"repos/{repository}/actions/artifacts/{int(found[0])}/zip"], stdout=subprocess.PIPE, check=True
        ).stdout
        with zipfile.ZipFile(io.BytesIO(archive)) as files, files.open(STATE_FILE) as handle:
            raw = handle.read(MAX_STATE_BYTES + 1)
        if len(raw) > MAX_STATE_BYTES:
            raise ValueError("the state is too large")
        state = parse_state(raw)
        for sha in {state.head} | {waiting.base for waiting in state.waiting.values()}:
            if not mutation_base.is_ancestor(sha):
                raise ValueError("the state names a commit that is not an ancestor of HEAD")
        return state
    return None


def _waiting_mutants(state: State) -> tuple[list[Mutant], list[str]]:
    """List the mutants of every waiting file's changes.

    Files that hold no mutant at all (tests, excluded files) stop waiting.

    Args:
        state: The state, updated in place.

    Returns:
        The mutants, and the files that changed only outside functions.
    """
    groups: dict[str, list[str]] = defaultdict(list)
    for path, waiting in state.waiting.items():
        groups[waiting.base].append(path)
    if not groups:
        return [], []
    with tempfile.NamedTemporaryFile("w", suffix=".diff", encoding="utf-8") as diff:
        for base, paths in sorted(groups.items()):
            diff.write(_diff(base, "--", *sorted(paths)))
        diff.flush()
        mutants = parse_mutants(_run("cargo", "mutants", "--workspace", "--list", "--json", "--in-diff", diff.name))
    outside = sorted(set(state.waiting) - {mutant.path for mutant in mutants})
    if outside:
        files = [arg for path in outside for arg in ("--file", path)]
        whole = parse_mutants(_run("cargo", "mutants", "--workspace", "--list", "--json", *files))
        widened = widen(whole, {path: state.waiting[path].base for path in outside})
        outside = sorted({mutant.path for mutant in widened})
        mutants += widened
    holding = {mutant.path for mutant in mutants}
    for path in [path for path in state.waiting if path not in holding]:
        del state.waiting[path]
    return mutants, outside


def plan_main(args: argparse.Namespace) -> int:
    """Write ``plan.json`` and, for the workflow, the ``jobs`` output.

    Args:
        args: The ``plan`` command's arguments.

    Returns:
        0.
    """
    head = _run("git", "rev-parse", "HEAD").strip()
    widened: list[str] = []
    if args.base:
        base = mutation_base.named_commit(args.base)
        if base is None:
            raise SystemExit("mutation_plan.py: the base is not an ancestor of HEAD")
        state = State(base)
    else:
        # Without a state, what earlier runs left untested is unknown, so go
        # back as far as `mutation_base` allows: 30 days.
        state = _last_state() or State(mutation_base.commit_before(24 * 30) or head)
    if args.which == CHANGED:
        previous = state.head
        lines = changed_lines(_diff(previous, "-U0"))
        carry(state, previous, head, _changed_files(previous), set(_run("git", "ls-files", "-z").split("\0")))
        mutants, widened = _waiting_mutants(state)
        forget_changed(state, mutants, lines)
        done = {path: set(waiting.done) for path, waiting in state.waiting.items()}
    else:
        packages = tomllib.loads(Path("scripts/mutation_security.toml").read_text(encoding="utf-8"))["packages"]
        flags = [arg for package in packages for arg in ("--package", package)]
        mutants = parse_mutants(_run("cargo", "mutants", "--list", "--json", *flags))
        done = {path: set(names) for path, names in state.security.items()}
    left = [m for m in mutants if m.function not in done.get(m.path, set())]
    selection = select(left, state, args.which, args.jobs, args.seed)
    args.out.mkdir(parents=True, exist_ok=True)
    document = {
        "pass": args.which,
        "state": json.loads(write_state(state)),
        "functions": by_file(mutants),
        "jobs": selection.jobs,
        "required": selection.required,
        "homes": selection.homes,
        "widened": [path for path in widened if path in selection.required],
    }
    (args.out / "plan.json").write_text(json.dumps(document), encoding="utf-8")
    waiting = len({(m.path, m.function) for m in left})
    chosen = sum(len(names) for names in selection.required.values())
    sys.stdout.write(
        f"{waiting} functions wait in {len({m.package for m in left})} packages; testing {chosen} of them in "
        f"{len(selection.homes)} packages with {sum(map(len, selection.jobs))} mutants in {len(selection.jobs)} jobs\n"
    )
    if output := os.environ.get("GITHUB_OUTPUT"):
        with Path(output).open("a", encoding="utf-8") as handle:
            handle.write(f"jobs={json.dumps(list(range(len(selection.jobs))))}\n")
    return 0


def select_main(args: argparse.Namespace) -> int:
    """Print one job's cargo-mutants arguments, each followed by a NUL, and write its diff.

    Args:
        args: The ``select`` command's arguments.

    Returns:
        0.
    """
    document = json.loads(args.plan.read_text(encoding="utf-8"))
    args.diff.write_text(marking_diff(document["jobs"][args.job], Path()), encoding="utf-8")
    flags = ["--in-diff", str(args.diff)]
    flags += [arg for package, job in sorted(document["homes"].items()) if job == args.job for arg in ("--package", package)]
    flags += [arg for name in document["jobs"][args.job] for arg in ("--re", rust_regex(name))]
    sys.stdout.write("".join(f"{flag}\0" for flag in flags))
    return 0


def finish_main(args: argparse.Namespace) -> int:
    """Write the state after a run.

    Args:
        args: The ``finish`` command's arguments.

    Returns:
        0.
    """
    document = json.loads(args.plan.read_text(encoding="utf-8"))
    state = parse_state(json.dumps(document["state"]).encode())
    results = []
    for job in range(len(document["jobs"])):
        folder = args.results / f"mutants-rust-{job}"
        outcomes, stopped = folder / "mutants.out" / "outcomes.json", folder / "stopped"
        results.append(
            parse_outcomes(
                outcomes.read_text(encoding="utf-8", errors="replace") if outcomes.is_file() else "",
                stopped=stopped.is_file() and bool(stopped.read_text(encoding="utf-8").strip()),
            )
        )
    today = datetime.datetime.now(datetime.UTC).date().isoformat()
    selection = Selection(document["jobs"], document["required"], document["homes"])
    finish(state, document["pass"], document["functions"], selection, results, today)
    args.state.parent.mkdir(parents=True, exist_ok=True)
    args.state.write_text(write_state(state), encoding="utf-8")
    return 0


def main(argv: list[str] | None = None) -> int:
    """Run the ``plan``, ``select`` or ``finish`` command.

    Args:
        argv: Command-line arguments; ``sys.argv`` when ``None``.

    Returns:
        The command's exit code.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    commands = parser.add_subparsers(dest="command", required=True)
    plan = commands.add_parser("plan", help="choose the run's mutants")
    plan.add_argument("--pass", dest="which", choices=[CHANGED, SECURITY], required=True)
    plan.add_argument("--out", type=Path, required=True, help="folder to write plan.json to")
    plan.add_argument("--jobs", type=int, required=True, help="the most parallel jobs")
    plan.add_argument("--seed", type=int, required=True, help="varies the choice (the run number)")
    plan.add_argument("--base", default="", help="ignore the state and test the changes since this revision")
    chosen = commands.add_parser("select", help="print one job's cargo-mutants arguments")
    chosen.add_argument("--plan", type=Path, required=True)
    chosen.add_argument("--job", type=int, required=True)
    chosen.add_argument("--diff", type=Path, required=True, help="where to write the diff that marks the job's mutants")
    done = commands.add_parser("finish", help="write the state after the run")
    done.add_argument("--plan", type=Path, required=True)
    done.add_argument("--results", type=Path, required=True, help="folder with each job's mutants-rust-<job> artifact")
    done.add_argument("--state", type=Path, required=True, help="where to write the state")
    args = parser.parse_args(argv)
    return {"plan": plan_main, "select": select_main, "finish": finish_main}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())
