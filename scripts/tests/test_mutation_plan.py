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


def tried(selection: mp.Selection, *, seconds: float = 60.0, stopped: bool = False, packages: dict[str, str] | None = None) -> list[mp.JobResult]:
    """Results of jobs that tried every mutant they were given."""
    results = [mp.JobResult(set(names), {}, stopped) for names in selection.jobs]
    for package, job in selection.homes.items():
        results[job].seconds[package] = [seconds]
    return results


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
            and table(doc.get("waiting"), rust, lambda e: isinstance(e, dict) and sha(e.get("base")) and names(e.get("done")))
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
            [], ["f"], [1], {}, {"a": 1}, {"base": A, "done": []}, {"x.rs": {"base": A, "done": ["f"]}}, {"-x.rs": ["f"]}, {"x.rs": ["f"]},
        ]  # fmt: skip
        keys = ["version", "head", "waiting", "last", "security", "seconds", "changed", "a", "crates/a/src/lib.rs", "base", "done", "../x.rs"]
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

    def test_widening_is_bounded_and_stable(self) -> None:
        mutants = package_mutants("a", 20) + [mutant("b", "b.rs", "only", 1)]
        bases = {"crates/a/src/lib.rs": A, "b.rs": A}
        kept = mp.widen(mutants, bases)
        self.assertEqual(len({m.function for m in kept if m.package == "a"}), mp.WIDENED_FUNCTIONS)
        self.assertIn(mutants[-1], kept)
        self.assertEqual(kept, mp.widen(list(reversed(mutants)), bases)[::-1])


class SelectTest(unittest.TestCase):
    """Packages take turns within each job's time."""

    def test_the_longest_waiting_package_goes_first(self) -> None:
        """Regression: in listing order, packages late in the alphabet were never reached."""
        mutants = [m for p in "abcdefgh" for m in package_mutants(p, 400)]
        state = mp.State(A)
        for night in range(1, 9):
            selection = mp.select(mutants, state, mp.CHANGED, jobs=1, seed=night)
            for package in selection.homes:
                state.last[mp.CHANGED][package] = f"2026-12-{night:02}"
        self.assertEqual(set(state.last[mp.CHANGED]), set("abcdefgh"))
        self.assertGreaterEqual(min(state.last[mp.CHANGED].values()), "2026-12-06")

    def test_every_function_before_a_second_mutant(self) -> None:
        selection = mp.select(package_mutants("a", 20, each=5), mp.State(A), mp.CHANGED, jobs=4, seed=1)
        self.assertEqual(len(selection.jobs), 1)
        first = selection.jobs[0][:20]
        self.assertEqual(sorted(selection.required["crates/a/src/lib.rs"].values()), sorted(first))
        self.assertEqual(len(selection.required["crates/a/src/lib.rs"]), 20)
        # Time was left, so the other mutants run too.
        self.assertEqual(len(selection.jobs[0]), 100)

    def test_nothing_waits(self) -> None:
        self.assertEqual(mp.select([], mp.State(A), mp.CHANGED, jobs=4, seed=1), mp.Selection([], {}, {}))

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
            chosen = [name for names in selection.jobs for name in names]
            self.assertEqual(len(chosen), len(set(chosen)))
            for number, names in enumerate(selection.jobs):
                self.assertTrue(names)
                homes = {p for p, job in selection.homes.items() if job == number}
                self.assertEqual({owner[n].package for n in names}, homes)
                cost = sum(min(state.seconds.get(owner[n].package, mp.DEFAULT_MUTANT_SECONDS), mp.SLICE_SECONDS) for n in names)
                self.assertLessEqual(cost + len(homes) * mp.PACKAGE_SECONDS, mp.JOB_SECONDS)
            # A function is required exactly when one of its mutants runs.
            required = {(path, f) for path, fs in selection.required.items() for f in fs}
            self.assertEqual(required, {(owner[n].path, owner[n].function) for n in chosen})
            self.assertTrue({n for fs in selection.required.values() for n in fs.values()} <= set(chosen))


class FinishTest(unittest.TestCase):
    """A run's results update the waiting list, the rounds and the timings."""

    PATH = "crates/a/src/lib.rs"

    def test_untested_functions_stay(self) -> None:
        mutants = package_mutants("a", 3)
        state = mp.State(B, {self.PATH: mp.Waiting(A)})
        selection = mp.select(mutants, state, mp.CHANGED, 1, 1)
        results = tried(selection)
        results[0].tried.discard(selection.required[self.PATH]["f1"])
        mp.finish(state, mp.CHANGED, mp.by_file(mutants), selection, results, "2026-12-26")
        self.assertEqual(state.waiting, {self.PATH: mp.Waiting(A, ["f0", "f2"])})
        self.assertEqual(state.last[mp.CHANGED], {"a": "2026-12-26"})
        # The next night takes the one that is left, and the file is done.
        left = [m for m in mutants if m.function == "f1"]
        selection = mp.select(left, state, mp.CHANGED, 1, 2)
        mp.finish(state, mp.CHANGED, mp.by_file(mutants), selection, tried(selection), "2026-12-27")
        self.assertEqual(state.waiting, {})

    def test_failed_and_stopped_jobs(self) -> None:
        mutants = package_mutants("a", 3) + package_mutants("b", 3)
        for stopped, last in ((True, {}), (False, {"a": "2026-12-26", "b": "2026-12-26"})):
            state = mp.State(B, {m.path: mp.Waiting(A) for m in mutants})
            selection = mp.select(mutants, state, mp.CHANGED, 2, 1)
            mp.finish(state, mp.CHANGED, mp.by_file(mutants), selection, [mp.JobResult(stopped=stopped)] * 2, "2026-12-26")
            # Nothing is forgotten; a failed package moves to the back of the line.
            self.assertEqual({w.base for w in state.waiting.values()}, {A})
            self.assertEqual([w.done for w in state.waiting.values()], [[], []])
            self.assertEqual(state.last[mp.CHANGED], last)

    def test_the_security_pass_goes_round(self) -> None:
        mutants = package_mutants("a", 400)
        state, functions = mp.State(A), mp.by_file(mutants)
        seen: set[str] = set()
        for week in range(1, 20):
            done = set(state.security.get(self.PATH, []))
            left = [m for m in mutants if m.function not in done]
            selection = mp.select(left, state, mp.SECURITY, 1, week)
            chosen = set(selection.required[self.PATH])
            self.assertFalse(chosen & seen)
            seen |= chosen
            mp.finish(state, mp.SECURITY, functions, selection, tried(selection), f"2026-12-{week:02}")
            if self.PATH not in state.security:
                break
        self.assertEqual(seen, {f"f{i}" for i in range(400)})
        self.assertEqual(state.security, {})
        # The changed list is another pass's business.
        self.assertEqual(state.last[mp.CHANGED], {})

    def test_a_removed_function_does_not_hold_up_the_round(self) -> None:
        mutants = package_mutants("a", 2)
        state = mp.State(A, security={self.PATH: ["f0", "renamed"]})
        selection = mp.Selection([], {}, {})
        mp.finish(state, mp.SECURITY, mp.by_file(mutants), selection, [], "2026-12-26")
        self.assertEqual(state.security, {self.PATH: ["f0"]})

    def test_outcomes(self) -> None:
        def outcome(name: str, summary: str) -> dict[str, Any]:
            return {"scenario": {"Mutant": {"name": name, "package": "a"}}, "summary": summary, "phase_results": [{"duration": 2.0}, {"duration": 3.5}]}

        text = json.dumps(
            {
                "outcomes": [
                    {"scenario": "Baseline", "summary": "Success", "phase_results": []},
                    *(outcome(s, s) for s in ("CaughtMutant", "MissedMutant", "Timeout", "Unviable", "Failure")),
                ]
            }
        )
        result = mp.parse_outcomes(text, stopped=True)
        self.assertEqual(result.tried, {"CaughtMutant", "MissedMutant", "Timeout", "Unviable"})
        self.assertEqual(result.seconds, {"a": [5.5] * 4})
        self.assertTrue(result.stopped)
        for bad in ("", text[:50], "[]", "{}"):
            self.assertEqual(mp.parse_outcomes(bad, stopped=False), mp.JobResult())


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
    """``select`` and ``finish`` read what ``plan`` wrote."""

    def test_select_and_finish(self) -> None:
        mutants = package_mutants("a", 2) + package_mutants("b", 2)
        state = mp.State(B, {m.path: mp.Waiting(A) for m in mutants})
        selection = mp.select(mutants, state, mp.CHANGED, 2, 1)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            plan = root / "plan.json"
            plan.write_text(
                json.dumps(
                    {
                        "pass": mp.CHANGED, "state": json.loads(mp.write_state(state)), "functions": mp.by_file(mutants),
                        "jobs": selection.jobs, "required": selection.required, "homes": selection.homes, "widened": [],
                    }
                ),
                encoding="utf-8",
            )  # fmt: skip
            with mock.patch("sys.stdout") as stdout, mock.patch.object(mp, "marking_diff", return_value="diff"):
                self.assertEqual(mp.main(["select", "--plan", str(plan), "--job", "0", "--diff", str(root / "d")]), 0)
            args = "".join(c.args[0] for c in stdout.write.call_args_list).split("\0")[:-1]
            package = next(p for p, job in selection.homes.items() if job == 0)
            self.assertEqual(args[:4], ["--in-diff", str(root / "d"), "--package", package])
            self.assertEqual(args[5::2], [mp.rust_regex(name) for name in selection.jobs[0]])
            # Job 0 tried everything; job 1 left nothing behind.
            folder = root / "results" / "mutants-rust-0" / "mutants.out"
            folder.mkdir(parents=True)
            outcomes = [
                {"scenario": {"Mutant": {"name": n, "package": package}}, "summary": "MissedMutant", "phase_results": [{"duration": 9.0}]}
                for n in selection.jobs[0]
            ]
            (folder / "outcomes.json").write_text(json.dumps({"outcomes": outcomes}), encoding="utf-8")
            out = root / "state" / "state.json"
            self.assertEqual(mp.main(["finish", "--plan", str(plan), "--results", str(root / "results"), "--state", str(out)]), 0)
            after = mp.parse_state(out.read_bytes())
        self.assertEqual(len(after.waiting), 1)
        self.assertNotIn(f"crates/{package}/src/lib.rs", after.waiting)
        self.assertEqual(after.seconds, {package: 9.0})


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
