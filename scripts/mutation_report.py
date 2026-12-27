#!/usr/bin/env python3
"""Summarizes a cargo-mutants run for the mutation testing workflow.

Mutation testing checks that tests would catch a bug, not only that they run
the code: cargo-mutants makes small changes to the code merged since the
last daily run (a flipped comparison, a function that returns a default) and runs
the package's tests against each one. A mutant the tests still pass on is
"missed": the changed code has no test that checks that behavior. See
``docs/contributing/ci.md#mutation-testing``.

``.github/workflows/mutation.yml`` runs cargo-mutants in parallel jobs on
the mutants ``scripts/mutation_plan.py`` chose, and then this script, which
reads every job's results and writes one Markdown summary to
``$GITHUB_STEP_SUMMARY``, and with ``--issue`` the issue body
``.github/workflows/mutation-issue.yml`` files when a mutant was missed. It
never blocks a merge. It exits 1 when a package's mutants were not tested
(the baseline failed, cargo-mutants errored or its job left no results), so
the workflow run shows as failed; what was not tested is still waiting for the
next run.

A job's folder is ``mutants-rust-<job>``. It holds ``batches.json``
(``mutation_plan.py run``), a numbered folder per batch with cargo-mutants'
own ``mutants.out`` directory, whose ``caught.txt``, ``missed.txt``,
``timeout.txt`` and ``unviable.txt`` list one mutant per line, the exit code
in ``code``, and in ``stopped`` why the workflow stopped it, if it did. Parsing
is sans-IO so ``scripts/tests/test_mutation_report.py`` drives the same code.

Usage: ``mutation_report.py --plan FILE --results DIR --state FILE`` from
the repository root (``--summary FILE`` defaults to
``$GITHUB_STEP_SUMMARY``). ``--state`` is the state after the run.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path
from typing import Any

#: Most missed mutants listed in the summary; the rest are counted.
MAX_LISTED = 50

#: Most missed mutants a Rust summary lists; its jobs together test hundreds.
#: At ``MAX_LINE`` characters each they would pass the issue's size limit, but
#: a line is about 100.
MAX_MISSED = 400

#: Longest list line kept, in characters; longer ones are cut.
MAX_LINE = 300

#: Largest list file read, in bytes; the rest is ignored.
MAX_LIST_BYTES = 4 * 1024 * 1024


class Outcome(Enum):
    """What happened to one mutant, named after cargo-mutants' list file."""

    #: A test failed: the tests catch this change.
    CAUGHT = "caught"
    #: Every test passed: no test checks this behavior.
    MISSED = "missed"
    #: The tests ran past their time limit; counted as caught.
    TIMEOUT = "timeout"
    #: The mutant did not build, so it says nothing about the tests.
    UNVIABLE = "unviable"


class Run(Enum):
    """How the cargo-mutants process ended, from its exit code."""

    #: Every mutant was caught (or there were none).
    CLEAN = "clean"
    #: Some mutants were missed (exit 2).
    MISSED = "missed"
    #: Some mutants timed out (exit 3).
    TIMEOUTS = "timeouts"
    #: The unmutated tree failed to build or its tests failed (exit 4).
    BASELINE_FAILED = "baseline failed"
    #: Any other exit: bad arguments, an unreadable diff or a crash.
    ERROR = "error"


class Stop(Enum):
    """Why the workflow stopped cargo-mutants before it tested every mutant."""

    #: The run reached the workflow's time limit.
    TIME_LIMIT = "time-limit"
    #: The runner's disk was nearly full; a full disk kills the runner and
    #: every result with it.
    LOW_DISK = "low-disk"
    #: The runner was nearly out of memory, which also kills the runner.
    LOW_MEMORY = "low-memory"


#: The note a stopped run's summary ends with, by why it stopped.
STOP_NOTES = {
    Stop.TIME_LIMIT: "The run reached its time limit, so some mutants were not tested.",
    Stop.LOW_DISK: "The runner ran low on disk space, so the run stopped early and some mutants were not tested.",
    Stop.LOW_MEMORY: "The runner ran low on memory, so the run stopped early and some mutants were not tested.",
}


#: cargo-mutants' documented exit codes.
EXIT_CODES = {0: Run.CLEAN, 2: Run.MISSED, 3: Run.TIMEOUTS, 4: Run.BASELINE_FAILED}


@dataclass
class Results:
    """The mutants of one run, by outcome, in the order cargo-mutants listed them."""

    #: Mutant descriptions (``path:line:col: replace … with …``) per outcome.
    mutants: dict[Outcome, list[str]] = field(default_factory=lambda: {o: [] for o in Outcome})

    def count(self, outcome: Outcome) -> int:
        """Return how many mutants had ``outcome``."""
        return len(self.mutants[outcome])

    @property
    def tested(self) -> int:
        """Mutants that built and ran the tests: caught, missed or timed out."""
        return self.count(Outcome.CAUGHT) + self.count(Outcome.MISSED) + self.count(Outcome.TIMEOUT)

    def score(self) -> float | None:
        """Return the share of tested mutants the tests caught, in percent.

        Returns:
            Caught and timed-out mutants over all tested ones, or ``None``
            when no mutant was tested.
        """
        if not self.tested:
            return None
        return 100.0 * (self.count(Outcome.CAUGHT) + self.count(Outcome.TIMEOUT)) / self.tested


def parse_list(text: str) -> list[str]:
    """Parse one cargo-mutants list file into mutant descriptions.

    Args:
        text: The file's contents: one mutant per line.

    Returns:
        The non-blank lines, stripped, with control characters replaced and
        each cut to ``MAX_LINE`` characters, so a line cannot break the
        Markdown summary or the log.
    """
    mutants = []
    for line in text.splitlines():
        line = "".join(c if c.isprintable() else "?" for c in line.strip())
        if line:
            mutants.append(line[:MAX_LINE])
    return mutants


def run_state(exit_code: int) -> Run:
    """Map cargo-mutants' exit code to how the run ended."""
    return EXIT_CODES.get(exit_code, Run.ERROR)


def usable(run: Run, stopped: Stop | None) -> bool:
    """Say whether a cargo-mutants run tested the mutants it was given.

    One the workflow stopped, at its time limit or because the runner ran
    low on disk or memory, counts: what it tested stands, and the rest waits
    for the next run.

    Args:
        run: How cargo-mutants ended.
        stopped: Why the workflow stopped it, or ``None`` when it ran to
            the end.

    Returns:
        ``False`` when the baseline failed or cargo-mutants exited with an
        error on its own.
    """
    return stopped is not None or run not in (Run.BASELINE_FAILED, Run.ERROR)


def read_results(out: Path) -> Results:
    """Read the list files of a ``mutants.out`` directory.

    Args:
        out: The directory; a missing list file counts as empty.

    Returns:
        The mutants by outcome.
    """
    results = Results()
    for outcome in Outcome:
        path = out / f"{outcome.value}.txt"
        if path.is_file():
            with path.open("rb") as handle:
                data = handle.read(MAX_LIST_BYTES)
            results.mutants[outcome] = parse_list(data.decode("utf-8", errors="replace"))
    return results


def _code(text: str) -> str:
    """Quote ``text`` as Markdown inline code, whatever backticks it holds.

    The fence is one backtick longer than the longest run of backticks in
    ``text``, padded with spaces when ``text`` holds any.
    """
    longest, run = 0, 0
    for char in text:
        run = run + 1 if char == "`" else 0
        longest = max(longest, run)
    fence = "`" * (longest + 1)
    return f"{fence} {text} {fence}" if longest else f"`{text}`"


@dataclass
class Job:
    """One parallel job of a run."""

    #: Its number, from 0.
    number: int
    #: The packages it was given.
    packages: list[str]
    #: Its mutants by outcome.
    results: Results
    #: How cargo-mutants ended for each batch that was started and not
    #: stopped, with the batch's package.
    runs: list[tuple[str, Run]]
    #: Why the workflow stopped it, or ``None`` when it ran to the end.
    stopped: Stop | None
    #: Whether it ended on its own or was stopped for a known reason. A job
    #: that was killed, or that left no results, did not.
    ended: bool


def job_notes(job: Job) -> list[str]:
    """Say why a job's results are not complete.

    Args:
        job: The job.

    Returns:
        One sentence per reason; none when it tested all its mutants.
    """
    notes = []
    for package, run in job.runs:
        if run is Run.BASELINE_FAILED:
            notes.append(f"Without any mutant, {_code(package)} failed to build or its tests failed, so its mutants were not tested. Check the job log.")
        elif run is Run.ERROR:
            notes.append(f"cargo-mutants did not finish {_code(package)}, so its results are incomplete or missing. Check the job log.")
    if job.stopped is not None:
        notes.append(STOP_NOTES[job.stopped])
    elif not job.ended:
        notes.append("The job did not finish, so its results are incomplete or missing. Check the job log.")
    return notes


def progress(plan: dict[str, Any], state: dict[str, Any], *, tested: bool) -> str:
    """Say how much code still waits after a run.

    Args:
        plan: The run's ``plan.json``.
        state: The state after the run.
        tested: Whether the run tested any mutant.

    Returns:
        One sentence.
    """
    functions = [(path, name) for by_path in plan["functions"].values() for path, names in by_path.items() for name in names]
    if plan["pass"] == "security":
        # Both are empty before anything was ever tested; a finished round
        # empties a table that was not, or tested everything in one run.
        if not state["security"] and (plan["state"]["security"] or tested):
            return "Every function of the security packages has now been tested, so the next pass starts over."
        done = sum((name in state["security"].get(path, [])) for path, name in functions)
        return f"This round of the security pass has tested {done} of {len(functions)} functions; the next pass goes on from there."
    waiting = state["waiting"]
    left = sum(path in waiting and name not in waiting[path]["done"] for path, name in functions)
    return f"{left} changed functions in {len(waiting)} files still wait and are carried forward to the next run."


def render(jobs: list[Job], plan: dict[str, Any], state: dict[str, Any]) -> str:
    """Write the Markdown summary of a run.

    Args:
        jobs: The run's jobs.
        plan: The run's ``plan.json``.
        state: The state after the run.

    Returns:
        The summary, ending with a newline.
    """
    security = plan["pass"] == "security"
    lines = [f"## Mutation testing (Rust{', security pass' if security else ''})", ""]
    results = Results()
    for job in jobs:
        for outcome in Outcome:
            results.mutants[outcome] += job.results.mutants[outcome]
    if not jobs:
        lines += ["No mutants to test: no function waits.", ""]
    else:
        packages = sorted(package for job in jobs for package in job.packages)
        lines += [f"Packages given to this run: {', '.join(_code(package) for package in packages)}.", ""]
    if plan["widened"]:
        lines += [
            "These files changed only outside function bodies (attributes, types or constants), "
            "so a few of the functions in them were mutated instead:",
            "",
        ]
        lines += [f"- {_code(path)}" for path in plan["widened"][:MAX_LISTED]]
        lines.append("")
    if results.tested or results.count(Outcome.UNVIABLE):
        score = results.score()
        if score is not None:
            lines += [f"The tests caught **{score:.0f}%** of {results.tested} mutants ({results.count(Outcome.MISSED)} missed).", ""]
        lines += [
            "| Caught | Missed | Timed out | Unviable |",
            "| ---: | ---: | ---: | ---: |",
            "| " + " | ".join(str(results.count(o)) for o in (Outcome.CAUGHT, Outcome.MISSED, Outcome.TIMEOUT, Outcome.UNVIABLE)) + " |",
            "",
        ]
    notes = [f"> Job {job.number}: {note}" for job in jobs for note in job_notes(job)]
    if notes:
        lines += ["> [!NOTE]", *"\n>\n".join(notes).split("\n"), ""]
    lines += [progress(plan, state, tested=bool(results.tested)), ""]
    missed = results.mutants[Outcome.MISSED]
    if missed:
        lines += ["Missed mutants: the tests still pass with each of these changes.", ""]
        lines += [f"- {_code(m)}" for m in missed[:MAX_MISSED]]
        if len(missed) > MAX_MISSED:
            lines.append(f"- … and {len(missed) - MAX_MISSED} more (see the `mutants-rust-*` artifacts).")
        lines.append("")
    lines.append("Missed mutants are filed as an issue and never block a merge.")
    return "\n".join(lines) + "\n"


def read_job(folder: Path, number: int, packages: list[str]) -> Job:
    """Read one job's results.

    Args:
        folder: The job's ``mutants-rust-<job>`` folder; when it is missing,
            the job counts as failed.
        number: The job's number.
        packages: The packages it was given.

    Returns:
        The job.
    """

    def text(name: str) -> str:
        path = folder / name
        return path.read_text(encoding="utf-8").strip() if path.is_file() else ""

    code, stopped = text("code"), text("stopped")
    job = Job(number, packages, Results(), [], Stop(stopped) if stopped else None, ended=bool(stopped) or code == "0")
    for batch in json.loads(text("batches.json") or "[]"):
        if batch["code"] is not None:
            job.runs.append((batch["package"], run_state(batch["code"])))
        found = read_results(folder / str(batch["batch"]) / "mutants.out")
        for outcome in Outcome:
            job.results.mutants[outcome] += found.mutants[outcome]
    return job


def write_issue(path: Path | None, markdown: str, results: Results | None) -> None:
    """Write the summary as an issue body when the run missed a mutant.

    The daily workflows file the body as an issue (one per area, updated by
    later runs), so a run with no missed mutant writes nothing.

    Args:
        path: Where to write the body; nothing is written when ``None``.
        markdown: The run's summary.
        results: The run's mutants, or ``None`` when it produced none.
    """
    if path is not None and results is not None and results.count(Outcome.MISSED):
        path.write_text(markdown, encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    """Write the summary of a run.

    Args:
        argv: Command-line arguments; ``sys.argv`` when ``None``.

    Returns:
        0, including when mutants were missed (they become an issue); 1 when
        a package's mutants were not tested (``usable``), so the run fails.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--plan", type=Path, required=True, help="the run's plan.json")
    parser.add_argument("--results", type=Path, required=True, help="folder with each job's mutants-rust-<job> folder")
    parser.add_argument("--state", type=Path, required=True, help="the state after the run")
    parser.add_argument("--summary", default=os.environ.get("GITHUB_STEP_SUMMARY", ""), help="file to append the summary to (none when empty)")
    parser.add_argument("--issue", type=Path, help="file to write the summary to when a mutant was missed, for the issue the workflow files")
    args = parser.parse_args(argv)
    plan = json.loads(args.plan.read_text(encoding="utf-8"))
    jobs = [
        read_job(args.results / f"mutants-rust-{number}", number, sorted({batch["package"] for batch in batches}))
        for number, batches in enumerate(plan["jobs"])
    ]
    markdown = render(jobs, plan, json.loads(args.state.read_text(encoding="utf-8")))
    sys.stdout.write(markdown)
    for job in jobs:
        write_issue(args.issue, markdown, job.results)
    if args.summary:
        with Path(args.summary).open("a", encoding="utf-8") as handle:
            handle.write(markdown)
    return 0 if all(job.ended and all(usable(run, None) for _, run in job.runs) for job in jobs) else 1


if __name__ == "__main__":
    sys.exit(main())
