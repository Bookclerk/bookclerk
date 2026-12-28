#!/usr/bin/env python3
"""Tests for scripts/mutation_report.py: list parsing, summary and workflow wiring.

The lists are written by cargo-mutants in the same job, so they are not an
untrusted-input boundary; the parser still keeps every line printable and
bounded, and a seeded fuzz test checks that against an independent reading.
"""

from __future__ import annotations

import importlib.util
import json
import random
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from types import ModuleType
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))


def _load() -> ModuleType:
    spec = importlib.util.spec_from_file_location("mutation_report", ROOT / "scripts" / "mutation_report.py")
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules["mutation_report"] = module
    spec.loader.exec_module(module)
    return module


mr = _load()
Outcome = mr.Outcome

MISSED = "crates/a/src/lib.rs:12:5: replace is_ready -> bool with true"
CAUGHT = "crates/a/src/lib.rs:20:9: replace < with <= in limit"


def results(**counts: int) -> object:
    """Results with ``counts[outcome]`` numbered mutants per outcome."""
    out = mr.Results()
    for name, n in counts.items():
        out.mutants[Outcome[name.upper()]] = [f"crates/a/src/lib.rs:{i}:1: replace f{i}" for i in range(n)]
    return out


class ParseTest(unittest.TestCase):
    """``parse_list`` reads one mutant per line."""

    def test_reads_lines(self) -> None:
        self.assertEqual(mr.parse_list(f"{MISSED}\n\n  {CAUGHT}  \n"), [MISSED, CAUGHT])

    def test_cleans_lines(self) -> None:
        self.assertEqual(mr.parse_list("a\x1b[31mb\tc\r\n"), ["a?[31mb?c"])
        self.assertEqual(len(mr.parse_list("x" * 1000)[0]), mr.MAX_LINE)

    def test_fuzz_matches_an_independent_reading(self) -> None:
        rng = random.Random(568)
        alphabet = ["a", "`", " ", "\n", "\r", "\t", "\x00", "é", " ", ":", "|", "*"]
        for _ in range(500):
            text = "".join(rng.choice(alphabet) for _ in range(rng.randrange(0, 80)))
            parsed = mr.parse_list(text)
            for line in parsed:
                self.assertTrue(line and line.isprintable() and len(line) <= mr.MAX_LINE, repr(line))
            # Oracle: the non-blank lines, in order, each the same length.
            expected = [ln.strip() for ln in text.splitlines() if ln.strip()]
            self.assertEqual([len(p) for p in parsed], [min(len(e), mr.MAX_LINE) for e in expected])


PATH = "crates/a/src/lib.rs"


def plan_of(jobs: int = 1, *, which: str = "changed", widened: list[str] | None = None) -> dict:
    """A run's ``plan.json``: one package per job, ``a`` with two functions."""
    return {
        "pass": which,
        "functions": {"a": {PATH: {"f": 1, "g": 1}}},
        "state": {"security": {}},
        "jobs": [[{"package": "abc"[n], "mutants": ["m"]}] * 2 for n in range(jobs)],
        "widened": widened or [],
    }


#: The state after a run that left ``g`` untested.
WAITING = {"waiting": {PATH: {"base": "a" * 40, "done": ["f"]}}, "security": {}}


def job(found: object, run: object, stopped: object = None, number: int = 0) -> object:
    """One job of a run."""
    return mr.Job(number, ["abc"[number]], found, [("abc"[number], run)] if stopped is None else [], stopped, ended=True)


def render(found: object, run: object, stopped: object = None) -> str:
    """The summary of a run with one job."""
    return mr.render([job(found, run, stopped)], plan_of(), WAITING)


class IssueTest(unittest.TestCase):
    """The issue body is written only when a mutant was missed."""

    def test_write_issue(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            body = Path(tmp, "issue.md")
            for found in (None, results(caught=2), results(timeout=1)):
                mr.write_issue(body, "summary", found)
                self.assertFalse(body.exists())
            mr.write_issue(None, "summary", results(missed=1))
            mr.write_issue(body, "summary", results(caught=1, missed=1))
            self.assertEqual(body.read_text(encoding="utf-8"), "summary")


class ScoreTest(unittest.TestCase):
    """The score counts timeouts as caught and leaves out unviable mutants."""

    def test_score(self) -> None:
        self.assertEqual(results(caught=6, missed=2, timeout=2, unviable=9).score(), 80.0)
        self.assertIsNone(results(unviable=3).score())

    def test_exit_codes(self) -> None:
        self.assertIs(mr.run_state(0), mr.Run.CLEAN)
        self.assertIs(mr.run_state(2), mr.Run.MISSED)
        self.assertIs(mr.run_state(3), mr.Run.TIMEOUTS)
        self.assertIs(mr.run_state(4), mr.Run.BASELINE_FAILED)
        for code in (1, 124, 130, -1):
            self.assertIs(mr.run_state(code), mr.Run.ERROR)


class RenderTest(unittest.TestCase):
    """The summary reports the score, the counts, the missed mutants and what still waits."""

    def test_missed_mutants_are_listed(self) -> None:
        out = mr.Results()
        out.mutants[Outcome.CAUGHT] = [CAUGHT] * 3
        out.mutants[Outcome.MISSED] = [MISSED]
        text = render(out, mr.Run.MISSED)
        self.assertTrue(text.startswith("## Mutation testing (Rust)\n"))
        self.assertIn("**75%** of 4 mutants", text)
        self.assertIn("| 3 | 1 | 0 | 0 |", text)
        self.assertIn(f"- `{MISSED}`", text)
        self.assertIn("Packages given to this run: `a`.", text)
        self.assertNotIn("[!NOTE]", text)

    def test_jobs_are_added_up(self) -> None:
        jobs = [job(results(caught=1, missed=1), mr.Run.MISSED), job(results(caught=2), mr.Run.ERROR, mr.Stop.LOW_DISK, 1), job(mr.Results(), mr.Run.BASELINE_FAILED, None, 2)]
        text = mr.render(jobs, plan_of(3), WAITING)
        self.assertIn("| 3 | 1 | 0 | 0 |", text)
        self.assertIn("Packages given to this run: `a`, `b`, `c`.", text)
        self.assertNotIn("Job 0", text)
        self.assertIn(f"> [!NOTE]\n> Job 1: {mr.STOP_NOTES[mr.Stop.LOW_DISK]}\n>\n> Job 2: Without any mutant, `c` failed to build", text)

    def test_long_lists_are_cut(self) -> None:
        text = render(results(missed=mr.MAX_MISSED + 7), mr.Run.MISSED)
        self.assertEqual(text.count("\n- `"), mr.MAX_MISSED)
        self.assertIn("and 7 more", text)

    def test_widened_files_are_named(self) -> None:
        text = mr.render([job(results(caught=1), mr.Run.CLEAN)], plan_of(widened=[PATH]), WAITING)
        self.assertIn(f"a few of the functions in them were mutated instead:\n\n- `{PATH}`\n", text)
        self.assertNotIn("functions in them", render(results(caught=1), mr.Run.CLEAN))

    def test_other_states(self) -> None:
        self.assertIn("failed to build or its tests failed", render(mr.Results(), mr.Run.BASELINE_FAILED))
        self.assertIn("did not finish", render(mr.Results(), mr.Run.ERROR))
        self.assertIn("No mutants to test", mr.render([], plan_of(0), WAITING))
        only_unviable = render(results(unviable=2), mr.Run.CLEAN)
        self.assertIn("| 0 | 0 | 0 | 2 |", only_unviable)
        self.assertNotIn("%**", only_unviable)

    def test_an_error_after_partial_results_is_flagged(self) -> None:
        self.assertIn("results are incomplete", render(results(caught=1), mr.Run.ERROR))
        self.assertNotIn("results are incomplete", render(results(caught=1), mr.Run.CLEAN))
        # A stop note already explains a stopped run.
        self.assertEqual(set(mr.STOP_NOTES), set(mr.Stop))
        for stop, needle in ((mr.Stop.TIME_LIMIT, "time limit"), (mr.Stop.LOW_DISK, "disk space"), (mr.Stop.LOW_MEMORY, "memory")):
            text = render(results(caught=1), mr.Run.ERROR, stop)
            self.assertIn(f"> Job 0: {mr.STOP_NOTES[stop]}", text)
            self.assertIn(needle, text)
            self.assertNotIn("results are incomplete", text)

    def test_what_still_waits(self) -> None:
        self.assertIn("1 changed functions in 1 files still wait", render(results(caught=1), mr.Run.CLEAN))
        self.assertIn("0 changed functions in 0 files", mr.render([], plan_of(0), {"waiting": {}, "security": {}}))
        security = mr.render([], plan_of(0, which="security"), {"waiting": {}, "security": {PATH: ["f"]}})
        self.assertTrue(security.startswith("## Mutation testing (Rust, security pass)\n"))
        self.assertIn("has tested 1 of 2 functions", security)
        # An empty table is a finished round only when there was one.
        plan, empty = plan_of(which="security"), {"waiting": {}, "security": {}}
        self.assertIn("has tested 0 of 2 functions", mr.render([job(mr.Results(), mr.Run.BASELINE_FAILED)], plan, empty))
        self.assertIn("starts over", mr.render([job(results(caught=1), mr.Run.CLEAN)], plan, empty))
        plan["state"]["security"] = {PATH: ["f"]}
        self.assertIn("starts over", mr.render([], plan, empty))

    def test_backticks_stay_in_code(self) -> None:
        self.assertEqual(mr._code("a"), "`a`")
        self.assertEqual(mr._code("a `b` c"), "`` a `b` c ``")
        self.assertEqual(mr._code("x``y"), "``` x``y ```")


class MainTest(unittest.TestCase):
    """The script reads each job's folder and appends to the summary file."""

    def run_main(self, root: Path, jobs: int, *extra: str) -> tuple[int, str]:
        """Run ``main`` on ``root/results`` and return its exit code and output."""
        (root / "plan.json").write_text(json.dumps(plan_of(jobs)), encoding="utf-8")
        (root / "state.json").write_text(json.dumps(WAITING), encoding="utf-8")
        argv = ["--plan", str(root / "plan.json"), "--results", str(root / "results"), "--state", str(root / "state.json"), "--summary", "", *extra]
        with mock.patch("sys.stdout") as stdout:
            code = mr.main(argv)
        return code, "".join(c.args[0] for c in stdout.write.call_args_list)

    @staticmethod
    def write_job(root: Path, number: int, code: str, batches: list[tuple[int | None, dict[str, str]]], stopped: str = "") -> None:
        """Write a job's folder as the workflow does, from each batch's exit code and lists."""
        folder = root / "results" / f"mutants-rust-{number}"
        folder.mkdir(parents=True)
        (folder / "code").write_text(code + "\n", encoding="utf-8")
        if stopped:
            (folder / "stopped").write_text(stopped + "\n", encoding="utf-8")
        entries = [{"batch": n, "package": "abc"[number], "code": batch} for n, (batch, _) in enumerate(batches)]
        (folder / "batches.json").write_text(json.dumps(entries), encoding="utf-8")
        for n, (_, lists) in enumerate(batches):
            (folder / str(n) / "mutants.out").mkdir(parents=True)
            for name, text in lists.items():
                (folder / str(n) / "mutants.out" / f"{name}.txt").write_text(text + "\n", encoding="utf-8")

    def test_end_to_end(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.write_job(root, 0, "0", [(2, {"missed": MISSED}), (0, {"caught": CAUGHT})])
            self.write_job(root, 1, "0", [(0, {"caught": CAUGHT})])
            summary, issue = root / "summary.md", root / "issue.md"
            summary.write_text("before\n", encoding="utf-8")
            code, text = self.run_main(root, 2, "--summary", str(summary), "--issue", str(issue))
            self.assertEqual(code, 0)
            self.assertIn("**67%** of 3 mutants", text)
            self.assertEqual(summary.read_text(encoding="utf-8"), "before\n" + text)
            self.assertEqual(issue.read_text(encoding="utf-8"), text)

    def test_untested_packages_fail_the_run(self) -> None:
        cases = (("0", 4, "Without any mutant, `b` failed"), ("0", 1, "cargo-mutants did not finish `b`"), ("137", None, "The job did not finish"), ("1", 0, "The job did not finish"))
        for code, batch, note in cases:
            with self.subTest(note), tempfile.TemporaryDirectory() as tmp:
                self.write_job(Path(tmp), 0, "0", [(0, {"caught": CAUGHT})])
                self.write_job(Path(tmp), 1, code, [(batch, {})])
                result, text = self.run_main(Path(tmp), 2)
                self.assertEqual(result, 1)
                self.assertIn(f"> Job 1: {note}", text)
                self.assertIn("| 1 | 0 | 0 | 0 |", text)

    def test_a_job_without_results_fails_the_run(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            result, text = self.run_main(Path(tmp), 1)
        self.assertEqual(result, 1)
        self.assertIn("> Job 0: The job did not finish", text)

    def test_a_stopped_job_does_not(self) -> None:
        for stop in mr.Stop:
            with self.subTest(stop), tempfile.TemporaryDirectory() as tmp:
                self.write_job(Path(tmp), 0, "124", [(0, {"caught": CAUGHT}), (None, {"caught": CAUGHT})], stop.value)
                result, text = self.run_main(Path(tmp), 1)
                self.assertEqual(result, 0)
                self.assertIn("| 2 | 0 | 0 | 0 |", text)

    def test_usable(self) -> None:
        for run in mr.Run:
            self.assertEqual(mr.usable(run, None), run not in (mr.Run.BASELINE_FAILED, mr.Run.ERROR))
            for stop in mr.Stop:
                self.assertTrue(mr.usable(run, stop))


def names_of(job: dict) -> list[str | None]:
    """The job's step names, in order."""
    return [s.get("name") for s in job["steps"]]


class WiringTest(unittest.TestCase):
    """The workflow and cargo-mutants settings stay consistent with the repository."""

    def test_generated_files_are_excluded(self) -> None:
        mutants = tomllib.loads((ROOT / ".cargo" / "mutants.toml").read_text(encoding="utf-8"))
        areas = tomllib.loads((ROOT / "scripts" / "coverage_areas.toml").read_text(encoding="utf-8"))
        generated = sorted(p for p in areas["generated"] if p.endswith(".rs"))
        self.assertEqual(sorted(g for g in mutants["exclude_globs"] if not g.endswith("/**")), generated)
        # The e2e harness needs staged helpers this workflow does not build.
        self.assertIn("crates/bookclerk-plugin-e2e/**", mutants["exclude_globs"])
        self.assertEqual(mutants["test_tool"], "nextest")

    def test_settings_match_ci(self) -> None:
        import yaml

        from ci_plan import execute

        mutants = tomllib.loads((ROOT / ".cargo" / "mutants.toml").read_text(encoding="utf-8"))
        # The custom-harness binaries CI runs with `cargo test` stay out of nextest.
        self.assertEqual(mutants["additional_cargo_test_args"], execute._nextest_filter(execute.CUSTOM_HARNESS_TESTS))
        # Lints are capped for the whole job, so prerequisites and mutants share flags.
        workflow = yaml.safe_load((ROOT / ".github" / "workflows" / "mutation.yml").read_text(encoding="utf-8"))
        self.assertFalse(mutants["cap_lints"])
        self.assertEqual(workflow["env"]["RUSTFLAGS"], "--cap-lints=warn")
        # The same enforcement switches as CI's test job.
        ci = yaml.safe_load((ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8"))
        self.assertEqual(workflow["jobs"]["rust"]["env"], ci["jobs"]["test"]["env"])

    def test_workflow(self) -> None:
        import yaml

        workflow = yaml.safe_load((ROOT / ".github" / "workflows" / "mutation.yml").read_text(encoding="utf-8"))
        triggers = workflow.get("on", workflow.get(True))
        self.assertEqual(sorted(triggers), ["schedule", "workflow_dispatch"])
        self.assertEqual(sorted(triggers["workflow_dispatch"]["inputs"]), ["base", "pass"])
        self.assertEqual(workflow["permissions"], {"contents": "read"})
        # Each run reads the list the one before it wrote.
        self.assertEqual(workflow["concurrency"], {"group": "mutation-rust", "cancel-in-progress": False})
        jobs = workflow["jobs"]
        plan, rust, report = jobs["plan"], jobs["rust"], jobs["report"]
        # Only the job that reads the last run's list may read Actions.
        self.assertEqual(plan["permissions"], {"contents": "read", "actions": "read"})
        self.assertNotIn("permissions", rust)
        for name in ("plan", "rust", "report"):
            self.assertFalse(jobs[name]["steps"][0]["with"]["persist-credentials"])
            self.assertNotIn("ref", jobs[name]["steps"][0]["with"])
        # Waiting files are diffed against old commits.
        self.assertEqual(plan["steps"][0]["with"]["fetch-depth"], 0)
        steps = {s.get("name"): s for s in plan["steps"]}
        self.assertEqual(steps["Choose the mutants"]["env"]["SEED"], "${{ github.run_number }}")
        self.assertIn("scripts/mutation_plan.py plan", steps["Choose the mutants"]["run"])
        # The security pass runs on the second schedule, and only then.
        crons = [entry["cron"] for entry in triggers["schedule"]]
        self.assertEqual(len(crons), 2)
        self.assertTrue(crons[1].endswith("* * 0"))
        self.assertIn(f'[ "$SCHEDULE" = "{crons[1]}" ]', steps["Choose the pass"]["run"])

    def test_the_mutants_job(self) -> None:
        import yaml

        import mutation_plan

        jobs = yaml.safe_load((ROOT / ".github" / "workflows" / "mutation.yml").read_text(encoding="utf-8"))["jobs"]
        rust = jobs["rust"]
        self.assertEqual(rust["strategy"]["matrix"]["job"], "${{ fromJSON(needs.plan.outputs.jobs) }}")
        self.assertFalse(rust["strategy"]["fail-fast"])
        steps = {s.get("name"): s for s in rust["steps"]}
        test = steps["Test the mutants"]
        run = test["run"]
        self.assertIn("python3 scripts/mutation_plan.py run", run)
        self.assertIn("timeout --signal=INT", run)
        # The cache step exports CARGO_INCREMENTAL=0; only a step value wins.
        self.assertEqual(test["env"]["CARGO_INCREMENTAL"], "1")
        prereqs = steps["Build the test prerequisites"]["run"]
        self.assertIn("ci-exec.py resolve --force-full", prereqs)
        self.assertIn("ci-exec.py prereqs rust_test --github-env", prereqs)
        names = names_of(rust)
        self.assertLess(names.index("Build the test prerequisites"), names.index("Test the mutants"))
        # The planned time fits the run's limit, and that fits the job's.
        limit = int(test["env"]["TIME_LIMIT_MIN"])
        self.assertIn('"${TIME_LIMIT_MIN}m"', run)
        self.assertIn("$((TIME_LIMIT_MIN * 60))", run)
        self.assertGreaterEqual(rust["timeout-minutes"], limit + 10)
        self.assertLess(mutation_plan.JOB_SECONDS, limit * 60)
        self.assertEqual(steps["Upload the results"]["with"]["name"], "mutants-rust-${{ matrix.job }}")

    def test_the_report_job(self) -> None:
        import yaml

        import mutation_plan

        workflow = yaml.safe_load((ROOT / ".github" / "workflows" / "mutation.yml").read_text(encoding="utf-8"))
        report = workflow["jobs"]["report"]
        steps = {s.get("name"): s for s in report["steps"]}
        # Only a scheduled run moves the list on, and it does so before the
        # report can fail the job.
        store = steps["Store the waiting list"]
        self.assertEqual(store["if"], "github.event_name == 'schedule'")
        self.assertEqual(store["with"]["name"], mutation_plan.STATE_ARTIFACT)
        self.assertTrue(store["with"]["path"].endswith(f"/{mutation_plan.STATE_FILE}"))
        names = names_of(report)
        self.assertLess(names.index("Store the waiting list"), names.index("Report"))
        # A failed job must not lose what the others tested.
        self.assertIn("!cancelled()", report["if"])
        self.assertIn('--issue "$RUNNER_TEMP/issue/$AREA.md"', steps["Report"]["run"])
        assert_files_issues(self, workflow, "report", "rust")

    def test_issue_workflow(self) -> None:
        import yaml

        workflow = yaml.safe_load((ROOT / ".github" / "workflows" / "mutation-issue.yml").read_text(encoding="utf-8"))
        triggers = workflow.get("on", workflow.get(True))
        self.assertEqual(list(triggers), ["workflow_call"])
        self.assertEqual(workflow["permissions"], {})
        job = workflow["jobs"]["issue"]
        # The only write token: no checkout, so no repository code runs with it.
        self.assertEqual(job["permissions"], {"issues": "write"})
        # Branch runs never write to the shared issues.
        self.assertEqual(job["if"], "${{ github.ref == 'refs/heads/main' }}")
        self.assertIn("--limit 1000", job["steps"][1]["run"])
        self.assertFalse(any("actions/checkout" in s.get("uses", "") for s in job["steps"]))
        self.assertEqual(job["steps"][0]["with"]["pattern"], "mutation-issue-*")
        run = job["steps"][1]["run"]
        self.assertIn("^[a-z][a-z0-9-]{0,30}$", run)
        self.assertIn("--body-file", run)
        self.assertNotIn("--body ", run)


def assert_files_issues(case: unittest.TestCase, workflow: dict, job: str, area: str) -> None:
    """Check that a mutation workflow uploads its issue body and files it.

    Args:
        case: The test asserting.
        workflow: The parsed workflow.
        job: The mutants job's id.
        area: The issue's area (``rust``, a Worker's name or ``python-sdk``);
            a matrix job passes its ``${{ matrix.name }}`` expression.
    """
    steps = {s.get("name"): s for s in workflow["jobs"][job]["steps"]}
    upload = steps["Upload the issue body"]["with"]
    case.assertEqual(upload["name"], f"mutation-issue-{area}")
    case.assertEqual(upload["if-no-files-found"], "ignore")
    issue = workflow["jobs"]["issue"]
    case.assertEqual(issue["needs"], job)
    case.assertEqual(issue["uses"], "./.github/workflows/mutation-issue.yml")
    case.assertEqual(issue["permissions"], {"issues": "write"})


if __name__ == "__main__":
    unittest.main()
