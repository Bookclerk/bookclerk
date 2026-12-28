#!/usr/bin/env python3
"""Tests for scripts/mutation_plan.py: the waiting list, the choice and the stored state.

The state comes back through the GitHub API, so its parser is an
untrusted-input boundary: the corpus in ``mutation_state_corpus`` is
replayed, and seeded mutations of it are checked against an independent
reading. Everything else is written and read in one run.
"""

from __future__ import annotations

import copy
import json
import random
import re
import signal
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import mutation_plan as mp  # noqa: E402

# state.json files, named `ok__<case>` or `bad__<case>`.
CORPUS = Path(__file__).resolve().parent / "mutation_state_corpus"
A, B, C = "a" * 40, "b" * 40, "c" * 40


def mutant(package: str, path: str, function: str, line: int, *, last: int | None = None, what: str = "x") -> mp.Mutant:
    """A mutant on ``line`` of a function that ends on ``last``."""
    return mp.Mutant(f"{path}:{line}:5: replace {what} in {function}", package, path, function, (line, last or line))


def package_mutants(package: str, functions: int, each: int = 2) -> list[mp.Mutant]:
    """``each`` mutants in each of ``functions`` functions of one package."""
    return [
        mutant(package, f"crates/{package}/src/lib.rs", f"f{f}", 10 * f + m + 1, last=10 * f + 9)
        for f in range(functions)
        for m in range(each)
    ]


def tried(selection: mp.Selection, *, seconds: float = 60.0) -> list[mp.BatchResult]:
    """Results of jobs whose tests ran against every mutant they were given."""
    return [mp.BatchResult(b.package, 2, set(b.mutants), seconds=[seconds] * len(b.mutants)) for job in selection.jobs for b in job]


def packages_of(selection: mp.Selection) -> set[str]:
    """The packages a selection tests."""
    return {batch.package for job in selection.jobs for batch in job}


class StateTest(unittest.TestCase):
    """``parse_state`` accepts what ``write_state`` writes and refuses everything else."""

    def read(self, raw: bytes) -> mp.State | None:
        """The parsed state, or ``None`` when it is refused with ``ValueError``."""
        try:
            return mp.parse_state(raw)
        except ValueError:
            return None

    def oracle(self, raw: bytes) -> bool:
        """An independent reading of the format, character by character."""
        try:
            doc = json.loads(raw.decode("utf-8"))
        except (ValueError, RecursionError):
            return False
        word = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_")

        def sha(v: Any) -> bool:
            return isinstance(v, str) and len(v) == 40 and set(v) <= set("0123456789abcdef")

        def rust(v: str) -> bool:
            stem = v.removesuffix(".rs")
            return stem != v and 1 <= len(stem) <= 401 and stem[0] in word and set(stem) <= word | set(".+/-") and ".." not in v

        def package(v: str) -> bool:
            return 1 <= len(v) <= 100 and v[0] in word and set(v) <= word | {"-"}

        def names(v: Any) -> bool:
            return isinstance(v, list) and all(isinstance(n, str) for n in v)

        def day(v: Any) -> bool:
            return isinstance(v, str) and len(v) == 10 and all((c == "-") if i in (4, 7) else c in "0123456789" for i, c in enumerate(v))

        def table(v: Any, key: Any, value: Any) -> bool:
            return isinstance(v, dict) and all(key(k) and value(x) for k, x in v.items())

        def number(v: Any) -> bool:
            return isinstance(v, (int, float)) and not isinstance(v, bool) and v > 0 and v < 86400

        return (
            isinstance(doc, dict)
            and isinstance(doc.get("version"), int)
            and not isinstance(doc["version"], bool)
            and doc["version"] == 1
            and sha(doc.get("head"))
            and table(doc.get("waiting"), rust, lambda e: isinstance(e, dict) and sha(e.get("base")) and names(e.get("done")) and names(e.get("widened")))
            and table(doc.get("last"), package, lambda _: True)
            and all(table(doc["last"].get(p), package, day) for p in ("changed", "security"))
            and table(doc.get("security"), rust, names)
            and table(doc.get("seconds"), package, number)
        )

    def test_corpus(self) -> None:
        kinds = set()
        for path in sorted(CORPUS.iterdir()):
            raw = path.read_bytes()
            kinds.add(path.name.split("__")[0])
            with self.subTest(path.name):
                self.assertEqual(self.read(raw) is not None, path.name.startswith("ok__"))
                self.assertEqual(self.oracle(raw), path.name.startswith("ok__"))
        self.assertEqual(kinds, {"ok", "bad"})
        self.assertIsNone(self.read(b"[" * 200_000))

    def test_mutations_against_an_oracle(self) -> None:
        rng = random.Random(20261226)
        seeds = [path.read_bytes() for path in sorted(CORPUS.iterdir())]
        documents = [json.loads(raw) for raw in seeds if self.oracle(raw)]
        values: list[Any] = [
            None, True, 0, 1, -1, 2.5, 86400, 1e999, "", "x", A, A + "\n", "\u0661" * 40, "2026-12-26", "2026-12-26\n", "\u0662026-12-26",
            [], ["f"], [1], {}, {"a": 1}, {"base": A, "done": [], "widened": []}, {"x.rs": {"base": A, "done": ["f"], "widened": []}}, {"-x.rs": ["f"]}, {"x.rs": ["f"]},
        ]  # fmt: skip
        keys = ["version", "head", "waiting", "last", "security", "seconds", "changed", "a", "crates/a/src/lib.rs", "base", "done", "widened", "../x.rs"]
        accepted = refused = 0
        for turn in range(20_000):
            if turn % 2:
                doc = json.loads(json.dumps(rng.choice(documents)))
                for _ in range(rng.randrange(1, 3)):
                    at = doc
                    while (inner := [v for v in at.values() if isinstance(v, dict) and v]) and rng.random() < 0.6:
                        at = rng.choice(inner)
                    key = rng.choice([*at, *keys])
                    if rng.random() < 0.2:
                        at.pop(key, None)
                    else:
                        at[key] = copy.deepcopy(rng.choice(values))
                raw = json.dumps(doc).encode()
            else:
                data = bytearray(rng.choice(seeds))
                for _ in range(rng.randrange(1, 4)):
                    if data:
                        data[rng.randrange(len(data))] = rng.randrange(256)
                raw = bytes(data)
            state = self.read(raw)
            self.assertEqual(state is not None, self.oracle(raw), raw)
            if state is None:
                refused += 1
                continue
            accepted += 1
            # What was read is what the next run reads.
            again = mp.parse_state(mp.write_state(state).encode())
            self.assertEqual((again.head, again.last, set(again.waiting)), (state.head, state.last, set(state.waiting)))
        self.assertGreater(accepted, 500)
        self.assertGreater(refused, 5_000)

    def test_round_trip(self) -> None:
        state = mp.State(A, {"crates/a/src/lib.rs": mp.Waiting(B, ["f", "g"])}, {"changed": {"a": "2026-12-26"}, "security": {}}, {"x.rs": ["h"]}, {"a": 12.5})
        self.assertEqual(mp.parse_state(mp.write_state(state).encode()), state)


class WaitingTest(unittest.TestCase):
    """Changed code waits until it is tested, and again once it changes again."""

    DIFF = "\n".join(
        [
            "diff --git a/crates/a/src/lib.rs b/crates/a/src/lib.rs", "--- a/crates/a/src/lib.rs", "+++ b/crates/a/src/lib.rs",
            "@@ -3 +3,2 @@", "-a", "+a", "+++ b/crates/fake.rs", "@@ -20,2 +20,0 @@ fn f() {", "-x", "-y",
            "diff --git a/crates/gone.rs b/crates/gone.rs", "--- a/crates/gone.rs", "+++ /dev/null", "@@ -1 +0,0 @@", "-x",
            "diff --git a/docs/x.md b/docs/x.md", "--- a/docs/x.md", "+++ b/docs/x.md", "@@ -1 +1 @@", "-a", "+b", "",
        ]
    )  # fmt: skip

    def test_changed_lines(self) -> None:
        # An added line that looks like a header is not one; a deletion
        # touches the lines around it.
        self.assertEqual(mp.changed_lines(self.DIFF), {"crates/a/src/lib.rs": [(3, 4), (20, 21)]})

    def test_a_file_keeps_its_oldest_base(self) -> None:
        state = mp.State(B, {"old.rs": mp.Waiting(A, ["f"]), "gone.rs": mp.Waiting(A)})
        mp.carry(state, B, C, ["old.rs", "new.rs", "-odd.rs", "new line\n.rs"], {"old.rs", "new.rs"})
        self.assertEqual(state.head, C)
        self.assertEqual(state.waiting, {"old.rs": mp.Waiting(A, ["f"]), "new.rs": mp.Waiting(B)})

    def test_a_tested_function_that_changes_waits_again(self) -> None:
        state = mp.State(C, {"a.rs": mp.Waiting(A, ["f", "g"])})
        mutants = [mutant("a", "a.rs", "f", 5, last=9), mutant("a", "a.rs", "g", 12, last=20)]
        mp.forget_changed(state, mutants, {"a.rs": [(1, 4), (10, 11)]})
        self.assertEqual(state.waiting["a.rs"].done, ["f", "g"])
        mp.forget_changed(state, mutants, {"a.rs": [(20, 25)], "b.rs": [(1, 99)]})
        self.assertEqual(state.waiting["a.rs"].done, ["f"])

    def test_same_named_functions_never_pass_on_their_result(self) -> None:
        first = '{"start": {"line": %d, "column": 1}, "end": {"line": %d}}'

        def listed(*starts: int) -> list[mp.Mutant]:
            """Returns the mutants of one `f` starting at each line."""
            return mp.parse_mutants(
                json.dumps(
                    [
                        {
                            "name": f"a.rs:{at + 1}:5: replace f with ()",
                            "package": "a",
                            "file": "a.rs",
                            "function": {"function_name": "f", "span": json.loads(first % (at, at + 4))},
                            "span": json.loads(first % (at + 1, at + 1)),
                        }
                        for at in starts
                    ]
                )
            )

        def left(before: list[mp.Mutant], after: list[mp.Mutant], lines: list[tuple[int, int]]) -> int:
            """Counts the functions that wait once the first of `before` was tested."""
            state = mp.State(C, {"a.rs": mp.Waiting(A, [before[0].function])})
            mp.forget_changed(state, after, {"a.rs": lines})
            return len([m for m in after if m.function not in state.waiting["a.rs"].done])

        two = listed(10, 20)
        self.assertEqual(left(two, two, []), 1)
        # The tested one is removed: the other still waits.
        self.assertEqual(left(two, listed(13), [(9, 10)]), 1)
        # Another is added, or the tested one moves behind the other.
        self.assertEqual(left(two, listed(10, 20, 30), [(30, 34)]), 3)
        self.assertEqual(left(two, two, [(20, 24)]), 2)

    def test_widening_is_bounded_and_stable(self) -> None:
        mutants = package_mutants("a", 20) + [mutant("b", "b.rs", "only", 1)]
        waiting = {"crates/a/src/lib.rs": mp.Waiting(A), "b.rs": mp.Waiting(A)}
        kept = mp.widen(mutants, copy.deepcopy(waiting))
        self.assertEqual(len({m.function for m in kept if m.package == "a"}), mp.WIDENED_FUNCTIONS)
        self.assertIn(mutants[-1], kept)
        self.assertEqual(kept, mp.widen(list(reversed(mutants)), copy.deepcopy(waiting))[::-1])
        # An earlier choice stands, also when a second `f1` joins the first.
        waiting["crates/a/src/lib.rs"].widened = ["f1", "gone"]
        again = [mutant("a", "crates/a/src/lib.rs", name, 1) for name in ("f1#1/2", "f1#2/2", "f2")]
        self.assertEqual(mp.widen(again, waiting), again[:2])

    def test_a_later_change_keeps_the_widened_functions(self) -> None:
        def entry(line: int, name: str) -> dict[str, Any]:
            """A listed mutant on the second line of a four-line function."""
            span = {"start": {"line": line, "column": 1}, "end": {"line": line + 3}}
            return {"name": f"a.rs:{line + 1}:5: replace {name} with ()", "package": "a", "file": "a.rs", "function": {"function_name": name, "span": span}}

        state = mp.State(C, {"a.rs": mp.Waiting(A)})
        whole = [entry(10 * n, f"f{n}") for n in range(1, 10)]
        in_diff: list[dict[str, Any]] = []

        def run(*args: str) -> str:
            """Stands in for git and cargo-mutants."""
            return "" if args[0] == "git" else json.dumps(in_diff if "--in-diff" in args else whole)

        with mock.patch.object(mp, "_run", run):
            first, outside = mp._waiting_mutants(state)
            self.assertEqual((len(first), outside), (mp.WIDENED_FUNCTIONS, ["a.rs"]))
            state = mp.parse_state(mp.write_state(state).encode())
            chosen = {m.function for m in first}
            changed = next(e for e in whole if e["function"]["function_name"] not in chosen)
            in_diff.append(changed)
            second, outside = mp._waiting_mutants(state)
        self.assertEqual({m.function for m in second}, chosen | {changed["function"]["function_name"]})
        self.assertEqual(outside, [])

    def test_the_security_pass_forgets_same_named_functions_of_changed_files(self) -> None:
        state = mp.State(C, security={"a.rs": ["f#1/2", "g"], "b.rs": ["f#1/2"]})
        mp.forget_same_named(state, ["a.rs", "c.rs"])
        self.assertEqual(state.security, {"a.rs": ["g"], "b.rs": ["f#1/2"]})


class SelectTest(unittest.TestCase):
    """Packages take turns within each job's time."""

    def test_the_longest_waiting_package_goes_first(self) -> None:
        """Regression: in listing order, packages late in the alphabet were never reached."""
        mutants = [m for p in "abcdefgh" for m in package_mutants(p, 400)]
        state = mp.State(A)
        for night in range(1, 9):
            selection = mp.select(mutants, state, mp.CHANGED, jobs=1, seed=night)
            for package in packages_of(selection):
                state.last[mp.CHANGED][package] = f"2026-12-{night:02}"
        self.assertEqual(set(state.last[mp.CHANGED]), set("abcdefgh"))
        self.assertGreaterEqual(min(state.last[mp.CHANGED].values()), "2026-12-06")

    def test_every_function_before_a_second_mutant(self) -> None:
        mutants = package_mutants("a", 20, each=3) + package_mutants("b", 5, each=3)
        selection = mp.select(mutants, mp.State(A), mp.CHANGED, jobs=1, seed=1)
        self.assertEqual(len(selection.jobs), 1)
        # Both packages' first mutants, then both packages' others.
        self.assertEqual([len(b.mutants) for b in selection.jobs[0]], [20, 5, 40, 10] if selection.jobs[0][0].package == "a" else [5, 20, 10, 40])
        owner = {m.name: m.function for m in mutants}
        for batch in selection.jobs[0][:2]:
            self.assertEqual(len({owner[name] for name in batch.mutants}), len(batch.mutants))
        self.assertEqual(sorted(map(len, selection.chosen["crates/a/src/lib.rs"].values())), [3] * 20)

    def test_a_batch_fits_one_regex_set(self) -> None:
        """Regression: cargo-mutants refused a job of 3,200 mutants."""
        state = mp.State(A, seconds={"a": 0.5})
        selection = mp.select(package_mutants("a", 9, each=300), state, mp.CHANGED, jobs=1, seed=1)
        self.assertEqual([len(b.mutants) for b in selection.jobs[0]], [9, 1000, 1000, 691])

    def test_nothing_waits(self) -> None:
        self.assertEqual(mp.select([], mp.State(A), mp.CHANGED, jobs=4, seed=1), mp.Selection([], {}))

    def test_fuzz_limits(self) -> None:
        rng = random.Random(4)
        for seed in range(200):
            packages = [f"p{i}" for i in range(rng.randrange(1, 12))]
            mutants = [m for p in packages for m in package_mutants(p, rng.randrange(1, 60), rng.randrange(1, 4))]
            state = mp.State(A, seconds={p: rng.choice([1.0, 30.0, 200.0, 5000.0]) for p in packages if rng.random() < 0.7})
            jobs = rng.randrange(1, 6)
            selection = mp.select(mutants, state, mp.CHANGED, jobs, seed)
            self.assertLessEqual(len(selection.jobs), jobs)
            owner = {m.name: m for m in mutants}
            chosen = [name for job in selection.jobs for batch in job for name in batch.mutants]
            self.assertEqual(len(chosen), len(set(chosen)))
            homes = [{batch.package for batch in job} for job in selection.jobs]
            # A package is tested in one job only.
            self.assertEqual(sum(map(len, homes)), len(set().union(*homes)))
            for job, found in zip(selection.jobs, homes, strict=True):
                self.assertTrue(job)
                names = [name for batch in job for name in batch.mutants]
                self.assertTrue(all({owner[n].package for n in batch.mutants} == {batch.package} for batch in job))
                cost = sum(min(state.seconds.get(owner[n].package, mp.DEFAULT_MUTANT_SECONDS), mp.SLICE_SECONDS) for n in names)
                self.assertLessEqual(cost + len(found) * mp.PACKAGE_SECONDS, mp.JOB_SECONDS)
            self.assertEqual(sorted(n for fs in selection.chosen.values() for ns in fs.values() for n in ns), sorted(chosen))
            self.assertTrue(all(owner[n].function == f for fs in selection.chosen.values() for f, ns in fs.items() for n in ns))


class FinishTest(unittest.TestCase):
    """A run's results update the waiting list, the rounds and the timings."""

    PATH = "crates/a/src/lib.rs"

    def test_untested_functions_stay(self) -> None:
        mutants = package_mutants("a", 3)
        state = mp.State(B, {self.PATH: mp.Waiting(A)})
        selection = mp.select(mutants, state, mp.CHANGED, 1, 1)
        results = tried(selection)
        for result in results:
            result.tested -= set(selection.chosen[self.PATH]["f1"])
        mp.finish(state, mp.CHANGED, mp.by_file(mutants), selection.chosen, results, "2026-12-26")
        self.assertEqual(state.waiting, {self.PATH: mp.Waiting(A, ["f0", "f2"])})
        self.assertEqual(state.last[mp.CHANGED], {"a": "2026-12-26"})
        # The next night takes the one that is left, and the file is done.
        left = [m for m in mutants if m.function == "f1"]
        selection = mp.select(left, state, mp.CHANGED, 1, 2)
        mp.finish(state, mp.CHANGED, mp.by_file(mutants), selection.chosen, tried(selection), "2026-12-27")
        self.assertEqual(state.waiting, {})

    def test_a_mutant_that_does_not_build_tests_nothing(self) -> None:
        mutants = package_mutants("a", 1, each=3)
        names = [m.name for m in mutants]
        for unviable, tested, waits in ((names[:1], [], True), (names[:1], names[1:2], False), (names, [], False)):
            state = mp.State(B, {self.PATH: mp.Waiting(A)})
            result = mp.BatchResult("a", 0, set(tested), set(unviable), [1.0])
            mp.finish(state, mp.CHANGED, mp.by_file(mutants), {self.PATH: {"f0": unviable + tested}}, [result], "2026-12-26")
            self.assertEqual(self.PATH in state.waiting, waits)

    def test_only_the_failing_package_loses_its_place(self) -> None:
        """One package's failing tests take no other package's turn."""
        mutants = [m for p in "abcd" for m in package_mutants(p, 3)]
        state = mp.State(B, {m.path: mp.Waiting(A) for m in mutants})
        selection = mp.select(mutants, state, mp.CHANGED, 1, 1)
        # a's tests failed, b was tested, c was being built when the job was
        # stopped, and d was never reached.
        results = [mp.BatchResult("a", 4), *(r for r in tried(selection) if r.package == "b"), mp.BatchResult("c", None)]
        mp.finish(state, mp.CHANGED, mp.by_file(mutants), selection.chosen, results, "2026-12-26")
        self.assertEqual(state.last[mp.CHANGED], {"a": "2026-12-26", "b": "2026-12-26"})
        self.assertEqual({path.split("/")[1]: w for path, w in state.waiting.items()}, {p: mp.Waiting(A) for p in "acd"})

    def test_the_security_pass_goes_round(self) -> None:
        mutants = package_mutants("a", 400) + package_mutants("b", 3)
        state, functions = mp.State(A), mp.by_file(mutants)
        seen: set[tuple[str, str]] = set()
        for week in range(1, 20):
            left = [m for m in mutants if m.function not in state.security.get(m.path, [])]
            selection = mp.select(left, state, mp.SECURITY, 1, week)
            chosen = {(path, name) for path, names in selection.chosen.items() for name in names}
            self.assertFalse(chosen & seen)
            seen |= chosen
            mp.finish(state, mp.SECURITY, functions, selection.chosen, tried(selection), f"2026-12-{week:02}")
            if not state.security:
                break
            # A finished package stays on record until the round is over.
            self.assertEqual({(path, name) for path, names in state.security.items() for name in names}, seen)
        self.assertEqual(seen, {(m.path, m.function) for m in mutants})
        self.assertGreater(week, 1)
        # The changed list is another pass's business.
        self.assertEqual(state.last[mp.CHANGED], {})

    def test_a_removed_function_does_not_hold_up_the_round(self) -> None:
        mutants = package_mutants("a", 2)
        state = mp.State(A, security={self.PATH: ["f0", "renamed"], "gone.rs": ["f"]})
        mp.finish(state, mp.SECURITY, mp.by_file(mutants), {}, [], "2026-12-26")
        self.assertEqual(state.security, {self.PATH: ["f0"]})

    def test_outcomes(self) -> None:
        def outcome(name: str, summary: str) -> dict[str, Any]:
            return {"scenario": {"Mutant": {"name": name, "package": "a"}}, "summary": summary, "phase_results": [{"phase": "Build", "duration": 2.0}, {"phase": "Test", "duration": 3.5}]}

        text = json.dumps(
            {
                "outcomes": [
                    {"scenario": "Baseline", "summary": "Success", "phase_results": [{"phase": "Build", "duration": 90.0}, {"phase": "Test", "duration": 7.0}]},
                    *(outcome(s, s) for s in ("CaughtMutant", "MissedMutant", "Timeout", "Unviable", "Failure")),
                ]
            }
        )
        result = mp.parse_outcomes(text, "a", 2)
        self.assertEqual(result, mp.BatchResult("a", 2, {"CaughtMutant", "MissedMutant", "Timeout"}, {"Unviable"}, [5.5] * 4, 7.0))
        for bad in ("", text[:50], "[]", "{}"):
            self.assertEqual(mp.parse_outcomes(bad, "a", None), mp.BatchResult("a", None))


class ListingTest(unittest.TestCase):
    """Pieces of code that share a name stay apart."""

    @staticmethod
    def entry(name: str, start: int, end: int, function: str | None) -> dict[str, Any]:
        """An entry of ``cargo mutants --list --json``."""
        span = {"start": {"line": start, "column": 1}, "end": {"line": end, "column": 2}}
        return {"name": name, "package": "a", "file": "a.rs", "function": {"function_name": function, "span": span} if function else None, "span": span}

    def test_same_named_pieces(self) -> None:
        listing = [
            self.entry("a.rs:20:5: replace f with ()", 20, 25, "f"),
            self.entry("a.rs:3:5: replace f with ()", 3, 9, "f"),
            self.entry("a.rs:4:7: replace + with - in f", 3, 9, "f"),
            self.entry("a.rs:36:9: replace * with +", 36, 36, None),
            self.entry("a.rs:36:15: replace * with /", 36, 36, None),
            self.entry("a.rs:37:9: replace * with +", 37, 37, None),
        ]
        found = {m.name: m.function for m in mp.parse_mutants(json.dumps(listing))}
        self.assertEqual([found[e["name"]] for e in listing], ["f#2/2", "f#1/2", "f#1/2", "replace * with +#1/2", "replace * with /", "replace * with +#2/2"])
        self.assertEqual(mp.parse_mutants(""), [])


class ArgumentsTest(unittest.TestCase):
    """A job's cargo-mutants arguments name exactly its mutants."""

    def test_rust_regex(self) -> None:
        # Python and Rust read these escapes alike.
        name = "a.rs:1:2: replace <impl A for [u8; 2]>::f -> Option<(u8, &'a str)> with Some((0, \"x\\n\")) + 1 ^ {} | a && b ~ # -"
        self.assertTrue(re.search(mp.rust_regex(name), name))
        self.assertFalse(re.search(mp.rust_regex(name), name + "x"))
        self.assertFalse(re.search(mp.rust_regex("a.rs:1"), "aXrs:1"))

    def test_line_hunks(self) -> None:
        source = "a\nb\r\nc\nd\n"
        self.assertEqual(
            mp.line_hunks("x.rs", source, [1, 2, 4, 9]),
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -0,0 +1,2 @@\n+a\n+b\n@@ -3,0 +4,1 @@\n+d\n",
        )
        self.assertEqual(mp.line_hunks("x.rs", "a", [1]).splitlines()[-1], "+a")
        self.assertEqual(mp.line_hunks("x.rs", source, [9]), "")

    def test_line_hunks_apply_with_git(self) -> None:
        """Oracle: git applies each section to an empty file of as many lines."""
        rng = random.Random(573)
        for _ in range(40):
            count = rng.randrange(1, 12)
            text = [f"line {i} {rng.choice(['', 'x', '{ }'])}" for i in range(1, count + 1)]
            picked = sorted(rng.sample(range(1, count + 1), rng.randrange(1, count + 1)))
            section = mp.line_hunks("f.rs", "\n".join(text) + "\n", picked)
            with tempfile.TemporaryDirectory() as tmp:
                # The old side: the file without the picked lines.
                Path(tmp, "f.rs").write_text("".join(t + "\n" for i, t in enumerate(text, 1) if i not in picked), encoding="utf-8")
                subprocess.run(["git", "init", "-q", tmp], check=True)
                Path(tmp, "p.diff").write_text(section, encoding="utf-8")
                subprocess.run(["git", "-C", tmp, "apply", "--unidiff-zero", "--whitespace=nowarn", "p.diff"], check=True)
                self.assertEqual(Path(tmp, "f.rs").read_text(encoding="utf-8"), "\n".join(text) + "\n")

    def test_marking_diff(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "a.rs").write_text("one\ntwo\nthree\n", encoding="utf-8")
            diff = mp.marking_diff(["a.rs:3:1: replace f with ()", "a.rs:1:7: replace a::b with 1", "a.rs:3:9: x"], Path(tmp))
        self.assertEqual(mp.changed_lines(diff), {"a.rs": [(1, 1), (3, 3)]})


class CommandTest(unittest.TestCase):
    """``run`` and ``finish`` read what ``plan`` wrote."""

    def run_job(self, root: Path, codes: dict[str, list[int]], stop_at: int | None = None) -> tuple[int, list[list[str]], mp.State]:
        """Run one job with a stand-in for cargo-mutants, then ``finish``.

        Args:
            root: An empty folder.
            codes: The exit codes of each package's calls.
            stop_at: The call during which the job is stopped.

        Returns:
            The job's exit code, the arguments of each call, and the state.
        """
        mutants = package_mutants("a", 2) + package_mutants("b", 2)
        state = mp.State(B, {m.path: mp.Waiting(A) for m in mutants})
        selection = mp.select(mutants, state, mp.CHANGED, 1, 1)
        document = {
            "pass": mp.CHANGED, "state": json.loads(mp.write_state(state)), "functions": mp.by_file(mutants),
            "jobs": [[mp.asdict(b) for b in job] for job in selection.jobs], "chosen": selection.chosen, "widened": [],
        }  # fmt: skip
        (root / "plan.json").write_text(json.dumps(document), encoding="utf-8")
        results = root / "results" / "mutants-rust-0"
        calls: list[list[str]] = []
        real = subprocess.run

        def cargo(command: list[str], **kwargs: Any) -> Any:
            if command[0] != "cargo":
                return real(command, **kwargs)
            calls.append(command)
            if stop_at == len(calls) - 1:
                signal.raise_signal(signal.SIGINT)
                return subprocess.CompletedProcess(command, 130)
            package = command[command.index("--package") + 1]
            code = codes[package].pop(0)
            names = [b.mutants for b in selection.jobs[0] if b.package == package][1 if "--baseline" in command else 0]
            outcomes = [{"scenario": "Baseline", "summary": "x", "phase_results": [{"phase": "Test", "duration": 200.0}]}]
            if code == 2:
                outcomes += [{"scenario": {"Mutant": {"name": n}}, "summary": "MissedMutant", "phase_results": [{"phase": "Test", "duration": 9.0}]} for n in names]
            out = Path(command[command.index("--output") + 1], "mutants.out")
            out.mkdir()
            (out / "outcomes.json").write_text(json.dumps({"outcomes": outcomes}), encoding="utf-8")
            return subprocess.CompletedProcess(command, code)

        before = signal.getsignal(signal.SIGINT)
        try:
            with mock.patch("sys.stdout"), mock.patch.object(mp, "marking_diff", return_value="diff"), mock.patch.object(subprocess, "run", cargo):
                code = mp.main(["run", "--plan", str(root / "plan.json"), "--job", "0", "--out", str(results)])
        finally:
            signal.signal(signal.SIGINT, before)
        out = root / "state" / "state.json"
        self.assertEqual(mp.main(["finish", "--plan", str(root / "plan.json"), "--results", str(root / "results"), "--state", str(out)]), 0)
        return code, calls, mp.parse_state(out.read_bytes())

    def test_every_batch_runs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            code, calls, state = self.run_job(Path(tmp), {"a": [2, 2], "b": [2, 2]})
        self.assertEqual((code, len(calls), state.waiting), (0, 4, {}))
        self.assertEqual(state.seconds, {"a": 9.0, "b": 9.0})
        # Only a package's first call runs its tests unmutated; the others get
        # a time limit measured there.
        self.assertEqual([call[call.index("--baseline") :][:4] if "--baseline" in call else None for call in calls], [None, None] + [["--baseline", "skip", "--timeout", "1000"]] * 2)

    def test_a_failing_package_is_dropped_alone(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            code, calls, state = self.run_job(Path(tmp), {"a": [4], "b": [2, 2]})
        self.assertEqual((code, len(calls)), (0, 3))
        self.assertEqual(state.waiting, {"crates/a/src/lib.rs": mp.Waiting(A)})

    def test_a_stop_drops_the_rest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            code, calls, state = self.run_job(Path(tmp), {"a": [2], "b": [2]}, stop_at=1)
        self.assertEqual((code, len(calls), len(state.waiting)), (130, 2, 1))
        self.assertEqual(len(state.last[mp.CHANGED]), 1)


class SecurityListTest(unittest.TestCase):
    """The weekly pass covers the packages the repository calls its security surface."""

    LISTED = tomllib.loads((ROOT / "scripts" / "mutation_security.toml").read_text(encoding="utf-8"))["packages"]

    def test_every_name_is_a_package(self) -> None:
        names = set()
        for manifest in (ROOT / "crates").glob("**/Cargo.toml"):
            names.add(tomllib.loads(manifest.read_text(encoding="utf-8")).get("package", {}).get("name"))
        self.assertEqual(self.LISTED, sorted(set(self.LISTED)))
        self.assertLessEqual(set(self.LISTED), names)

    def test_the_security_surface_is_covered(self) -> None:
        text = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
        section = text.split("### Security surface\n", 1)[1].split("\n## ", 1)[0]
        surface = set(re.findall(r"`(bookclerk-[a-z0-9-]+)`", section))
        self.assertGreater(len(surface), 8)
        self.assertLessEqual(surface, set(self.LISTED))


if __name__ == "__main__":
    unittest.main()
