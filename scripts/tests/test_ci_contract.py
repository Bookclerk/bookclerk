#!/usr/bin/env python3
"""Contract between .github/workflows/ci.yml and the planner/executor.

Parses the workflow with PyYAML (scripts/tests/requirements.txt) so job and
step structure is read, not pattern-matched. Fails when the workflow and the
planner could diverge: an output one side does not know, a check with no
step (or two), a job the gate does not see, a job that skips validation,
or a step that could hide a failure. Also fails when a Postgres-gated Rust
test is not selected by any ``postgres`` step filter in ci_plan.execute.
"""

from __future__ import annotations

import bisect
import functools
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock
from pathlib import Path

import yaml

SCRIPTS = Path(__file__).resolve().parents[1]
REPO = SCRIPTS.parent
sys.path.insert(0, str(SCRIPTS))

from ci_plan.execute import BUILD_ONLY_HOSTED_CHECKS, BUILD_PLAN_ENV, NEXTEST_ARCHIVE_FILE, OS_ARCHIVE_PARTS, OS_TEST_PARTS  # noqa: E402
from ci_plan.plan import CHECK_JOB, JOB_CHECKS, OS_LEG_JOBS, OS_LEG_TEST_ONLY_JOBS, REPORT_JOBS, STEP_GATED_JOBS  # noqa: E402

import cargo_cache  # noqa: E402

WORKFLOW = REPO / ".github" / "workflows" / "ci.yml"
OUTPUT_REF = re.compile(r"needs\.plan\.outputs\.([A-Za-z0-9_]+)")
RUN_CHECK = re.compile(r"ci-exec\.py run ([a-z0-9_]+)\b")
# The plan output that maps each pull request job leg to its lane.
LANES_OUTPUT = "lanes"
# Watches a merge-group run and cancels it on the first failed job.
FAIL_FAST_JOB = "merge-queue-fail-fast"
# Checks out the OSV remediation workflow's sealed lockfile bump.
PRIVATE_HEAD_ACTION = "./.github/actions/osv-remediation-head"
# The dependency cache actions (scripts/cargo_cache.py).
CACHE_ACTION = "./.github/actions/cargo-cache"
SAVE_ACTION = "./.github/actions/cargo-cache-save"
CAPNPROTO_ACTION = "./.github/actions/install-capnproto"
# Installs apt packages (or fetches them for an image) from main's cached
# .deb files when Ubuntu's archive is down; install-capnproto wraps it.
APT_DEBS_ACTION = "./.github/actions/apt-debs"
# The gate of a step that compiles another job's check on a build-only push.
HOSTED_BUILD_IF = "env.CI_BUILD_ONLY == 'true' && runner.os == 'Windows' && needs.plan.outputs.check_%s == 'true'"
# Caches only report-only jobs save, each keyed by the build plan digest of
# the cache whose checks it compiles (`test-os` builds `rust_test`, a `debug`
# check, on Windows and macOS).
REPORT_CACHES = {"debug-tests": "debug"}
# The macOS job's display name, which CI Gate's stranded-job step names.
MACOS_JOB_NAME = "macOS (sandbox, gateway, tray)"


def _load() -> dict:
    # PyYAML (YAML 1.1) reads a bare `on:` key as boolean True.
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def _emitted_keys() -> set[str]:
    keys = {"mode", "check_needs_cargo", "check_needs_node", "check_needs_uv", "release_mode", "os_matrix", "os_legs", "test_parts", "os_test_matrix"}
    keys |= {"os_archive_runners", "os_archive_matrix"}
    keys |= {f"job_{j.replace('-', '_')}" for j in JOB_CHECKS}
    keys |= {f"check_{c}" for j in STEP_GATED_JOBS for c in JOB_CHECKS[j]}
    keys |= {f"check_{c}" for c in BUILD_ONLY_HOSTED_CHECKS}
    return keys


def _strings(node) -> list[str]:
    if isinstance(node, str):
        return [node]
    if isinstance(node, dict):
        return [s for v in node.values() for s in _strings(v)]
    if isinstance(node, list):
        return [s for v in node for s in _strings(v)]
    return []


class WorkflowContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.wf = _load()
        cls.jobs = cls.wf["jobs"]

    def test_macos_runs_on_one_job_that_covers_every_macos_leg(self) -> None:
        macos = {
            name
            for name, job in self.jobs.items()
            for label in [job.get("runs-on", ""), *job.get("strategy", {}).get("matrix", {}).get("os", [])]
            if isinstance(label, str) and label.startswith("macos")
        }
        self.assertEqual(macos, {"macos"})
        job = self.jobs["macos"]
        self.assertEqual(job["name"], MACOS_JOB_NAME)
        self.assertEqual(job["runs-on"], "macos-latest")
        self.assertEqual(job["needs"], "plan")
        owners = OS_LEG_JOBS["macos"]
        # Never on a pull request (`os_legs`), only where any owner runs.
        prefix = "needs.plan.outputs.os_legs == 'true' && ( "
        self.assertTrue(job["if"].startswith(prefix), job["if"])
        self.assertTrue(job["if"].endswith(")"), job["if"])
        self.assertEqual(
            job["if"][len(prefix) : -1].split(" || "),
            [f"needs.plan.outputs.job_{o.replace('-', '_')} == 'true'" for o in owners],
        )
        runs = [s for s in job["steps"] if RUN_CHECK.search(s.get("run", ""))]
        self.assertEqual([RUN_CHECK.search(s["run"]).group(1) for s in runs], [c for o in owners for c in JOB_CHECKS[o]])
        for step in runs:
            owner = CHECK_JOB[RUN_CHECK.search(step["run"]).group(1)]
            # Each leg runs when its owner is planned, after a failed leg too.
            want = f"!cancelled() && steps.setup.outcome == 'success' && needs.plan.outputs.job_{owner.replace('-', '_')} == 'true'"
            self.assertEqual(step["if"], "${{ " + want + " }}")
        # The setup marker follows every setup step and precedes every leg.
        ids = [s.get("id") for s in job["steps"]]
        setup = ids.index("setup")
        self.assertNotIn("if", job["steps"][setup])
        self.assertEqual(job["steps"].index(runs[0]), setup + 1)

    def test_gate_names_the_macos_job_for_its_stranded_step(self) -> None:
        steps = self.jobs["ci-gate"]["steps"]
        stranded = next(s for s in steps if s.get("id") == "stranded")
        self.assertEqual(
            stranded["if"],
            """contains(fromJSON('["cancelled", "abandoned"]'), needs.macos.result) && !inputs.private-head""",
        )
        self.assertIn(f'--stranded-job "{MACOS_JOB_NAME}"', stranded["run"])
        self.assertNotIn("uses", stranded)
        gate = next(s for s in steps if "ci-exec.py gate" in s.get("run", ""))
        self.assertEqual(gate["env"]["CI_GATE_STRANDED"], "${{ steps.stranded.outputs.stranded == 'true' && 'macos' || '' }}")
        checkout = next(s for s in steps if str(s.get("uses", "")).startswith("actions/checkout@"))
        self.assertIs(checkout["with"]["persist-credentials"], False)

    def test_emitted_outputs_match_plan_job_outputs(self) -> None:
        from ci_plan.execute import job_outputs
        from ci_plan.plan import load_relations, package_index_from_metadata, plan_to_dict
        import json

        meta = json.loads((SCRIPTS / "tests/ci_plan_fixtures/workspace_metadata.json").read_text())
        from ci_plan.plan import build_plan, discover_guests

        index = package_index_from_metadata(meta)
        plan = build_plan(["docs/x.md"], index, load_relations(), guests=discover_guests(REPO, index))
        art = {"mode": "selective", "execution": plan_to_dict(plan)}
        self.assertEqual(set(job_outputs(art)), _emitted_keys())

        # `lanes` comes from the lane step, not from ci-exec resolve.
        declared = {k: v for k, v in self.jobs["plan"]["outputs"].items() if k != LANES_OUTPUT}
        self.assertEqual(set(declared), _emitted_keys(), "plan job outputs != ci-exec resolve outputs")
        for key, expr in declared.items():
            self.assertEqual(expr, "${{ steps.resolve.outputs.%s }}" % key)

    def test_every_referenced_output_is_emitted_and_every_output_is_used(self) -> None:
        used: set[str] = set()
        for name, job in self.jobs.items():
            if name == "plan":
                continue
            for s in _strings(job):
                used |= set(OUTPUT_REF.findall(s))
        known = _emitted_keys() | {LANES_OUTPUT}
        self.assertLessEqual(used, known, f"unknown outputs: {used - known}")
        # `mode` is for humans (summary / logs); everything else gates work.
        self.assertEqual(known - used, {"mode"})

    def test_jobs_match_planner(self) -> None:
        gated = [j for j in self.jobs if j not in ("plan", "ci-gate", FAIL_FAST_JOB, *OS_LEG_JOBS, *REPORT_JOBS)]
        self.assertEqual(set(gated), set(JOB_CHECKS))
        for job in gated:
            self.assertEqual(
                self.jobs[job].get("if"),
                f"needs.plan.outputs.job_{job.replace('-', '_')} == 'true'",
                job,
            )
            self.assertEqual(self.jobs[job].get("needs"), "plan", job)

    def test_each_check_has_exactly_one_step_in_its_job(self) -> None:
        seen: dict[str, str] = {}
        for job_name, job in self.jobs.items():
            for step in job.get("steps", []):
                for check in RUN_CHECK.findall(step.get("run", "")):
                    if job_name in OS_LEG_JOBS or job_name in REPORT_JOBS:
                        continue
                    if BUILD_ONLY_HOSTED_CHECKS.get(check) == job_name:
                        # Compiled on build-only pushes only; its own job runs it.
                        self.assertEqual(step.get("if"), HOSTED_BUILD_IF % check, step.get("name"))
                        continue
                    self.assertNotIn(check, seen, f"{check} run in {seen.get(check)} and {job_name}")
                    self.assertEqual(CHECK_JOB.get(check), job_name, f"{check} runs in wrong job {job_name}")
                    seen[check] = job_name
                    if job_name in STEP_GATED_JOBS:
                        self.assertEqual(step.get("if"), f"needs.plan.outputs.check_{check} == 'true'")
        self.assertEqual(set(seen), set(CHECK_JOB))

    def test_every_downstream_job_downloads_and_validates_first(self) -> None:
        for name, job in self.jobs.items():
            if name in ("plan", FAIL_FAST_JOB):
                continue
            steps = job["steps"]
            downloads = [i for i, s in enumerate(steps) if str(s.get("uses", "")).startswith("actions/download-artifact@")]
            download = [i for i in downloads if steps[i]["with"].get("name") == "ci-plan"]
            self.assertEqual(len(download), 1, name)
            self.assertEqual(downloads[0], download[0], f"{name}: the plan comes first")
            # Only CI Gate downloads more (the coverage reports and the
            # diff), and the shared OS test parts their build's archive.
            for i in downloads[1:]:
                if name == "test-os-shared":
                    self.assertEqual(steps[i]["with"]["name"], "test-archive-${{ matrix.os }}")
                    continue
                self.assertEqual(name, "ci-gate")
                self.assertIn(steps[i]["with"].get("name", steps[i]["with"].get("pattern")), ("ci-patch", "coverage-*"))
            self.assertEqual(steps[download[0]]["with"]["path"], "${{ runner.temp }}/ci-plan", name)
            execs = [i for i, s in enumerate(steps) if "ci-exec.py" in s.get("run", "")]
            self.assertTrue(execs, name)
            self.assertIn("ci-exec.py validate", steps[execs[0]]["run"], f"{name}: validate must be the first ci-exec call")
            self.assertLess(download[0], execs[0], name)

    def test_plan_job_uploads_the_resolved_artifact(self) -> None:
        steps = self.jobs["plan"]["steps"]
        resolve = [s for s in steps if "ci-exec.py resolve" in s.get("run", "")]
        self.assertEqual(len(resolve), 1)
        self.assertEqual(resolve[0].get("id"), "resolve")
        self.assertIn('--selective "$SELECTIVE_CI"', resolve[0]["run"])
        upload = [
            s for s in steps if str(s.get("uses", "")).startswith("actions/upload-artifact@") and s["with"]["name"] == "ci-plan"
        ]
        self.assertEqual(len(upload), 1)
        self.assertEqual(upload[0]["with"]["path"], "${{ runner.temp }}/ci-plan/ci-plan.json")
        self.assertEqual(upload[0]["with"]["if-no-files-found"], "error")

    def test_full_suite_forced_on_main_and_merge_group(self) -> None:
        run = next(s["run"] for s in self.jobs["plan"]["steps"] if "ci-exec.py resolve" in s.get("run", ""))
        self.assertIn('"${{ github.event_name }}" = "merge_group"', run)
        self.assertIn('"$GITHUB_REF" = "refs/heads/main"', run)
        self.assertIn("--force-full", run)
        triggers = self.wf.get("on", self.wf.get(True))
        self.assertIn("merge_group", triggers)
        self.assertEqual(triggers["push"]["branches"], ["main"])

    def test_draft_pull_requests_run_the_fast_jobs_and_ready_runs_the_rest(self) -> None:
        triggers = self.wf.get("on", self.wf.get(True))
        self.assertEqual(
            triggers["pull_request"]["types"], ["opened", "synchronize", "reopened", "ready_for_review"]
        )
        step = next(s for s in self.jobs["plan"]["steps"] if "ci-exec.py resolve" in s.get("run", ""))
        self.assertIn('[ "$PR_DRAFT" = "true" ]', step["run"])
        self.assertIn("--draft", step["run"])
        # Pull request events only, never a called OSV remediation run.
        self.assertEqual(
            step["env"]["PR_DRAFT"],
            "${{ github.event_name == 'pull_request' && github.event.pull_request.draft == true"
            " && !inputs.private-head }}",
        )

    def test_pull_requests_leave_windows_and_macos_to_the_merge_queue(self) -> None:
        step = next(s for s in self.jobs["plan"]["steps"] if "ci-exec.py resolve" in s.get("run", ""))
        self.assertIn('[ "$PR_RUN" = "true" ]', step["run"])
        self.assertIn("--linux-only", step["run"])
        self.assertEqual(step["env"]["PR_RUN"], "${{ github.event_name == 'pull_request' && !inputs.private-head }}")
        # Dependency bumps run every platform on the pull request: tray-icon
        # 0.27 broke only the Windows tray build, which surfaced in the queue.
        self.assertIn('[ "$PR_RUN" = "true" ] && [ "$BUMP_PR" != "true" ]', step["run"])
        bump = " ".join(step["env"]["BUMP_PR"].split())
        self.assertIn("github.event_name == 'pull_request' && !github.event.pull_request.draft", bump)
        self.assertIn("github.event.pull_request.user.login == 'dependabot[bot]'", bump)
        # deps/ branches count only from this repository, never a fork's.
        self.assertIn(
            "(github.event.pull_request.head.repo.full_name == github.repository"
            " && startsWith(github.event.pull_request.head.ref, 'deps/'))",
            bump,
        )
        for name in ("confinement", "native-gateway", "tray"):
            with self.subTest(job=name):
                self.assertEqual(
                    self.jobs[name]["strategy"]["matrix"]["os"], "${{ fromJSON(needs.plan.outputs.os_matrix) }}"
                )

    def test_full_suite_on_windows_and_macos_gates(self) -> None:
        """`test-os` runs `rust_test` on each OS_TEST_PARTS leg, outside pull requests, and CI Gate needs it."""
        self.assertEqual(OS_LEG_JOBS["test-os"], ("test",))
        self.assertEqual(REPORT_JOBS, {})
        job = self.jobs["test-os"]
        self.assertEqual(job["needs"], "plan")
        self.assertEqual(job["if"], "needs.plan.outputs.os_legs == 'true' && needs.plan.outputs.job_test == 'true'")
        self.assertNotIn("continue-on-error", job)
        self.assertNotIn("report only", job["name"])
        self.assertIn("test-os", self.jobs["ci-gate"]["needs"])
        self.assertEqual(job["strategy"]["matrix"], {"include": "${{ fromJSON(needs.plan.outputs.os_test_matrix) }}"})
        self.assertEqual(job["runs-on"], "${{ matrix.os }}")
        self.assertEqual(job["env"]["CI_OS_SUITE"], "1")
        # Windows builds in each part; macOS shares one build (below).
        self.assertEqual({runner for runner, _ in OS_TEST_PARTS}, {"windows-latest"})
        self.assertEqual({runner for runner, _ in OS_ARCHIVE_PARTS}, {"macos-latest"})
        runs = [RUN_CHECK.search(s["run"]).group(1) for s in job["steps"] if RUN_CHECK.search(s.get("run", ""))]
        self.assertEqual(runs, ["rust_test"])
        test = next(s for s in job["steps"] if RUN_CHECK.search(s.get("run", "")))
        self.assertEqual(test["env"]["CI_TEST_PART"], "${{ format('{0}/{1}', matrix.part, matrix.parts) }}")
        # Its own cache, so it never changes what the gating OS jobs restore.
        keys = {s["with"]["name"] for s in job["steps"] if s.get("uses") == CACHE_ACTION}
        self.assertEqual(keys, {"debug-tests"})

    def test_macos_parts_share_one_test_build(self) -> None:
        """`test-os-build` compiles once and archives; `test-os-shared` runs each part from it; CI Gate needs both."""
        self.assertEqual(OS_LEG_JOBS["test-os-build"], ("test",))
        self.assertEqual(OS_LEG_JOBS["test-os-shared"], ("test",))
        self.assertEqual(OS_LEG_TEST_ONLY_JOBS, frozenset({"test-os-shared"}))
        build, shared = self.jobs["test-os-build"], self.jobs["test-os-shared"]
        for name in ("test-os-build", "test-os-shared"):
            self.assertIn(name, self.jobs["ci-gate"]["needs"])
            self.assertEqual(self.jobs[name]["env"]["CI_OS_SUITE"], "1")
            self.assertEqual(self.jobs[name]["runs-on"], "${{ matrix.os }}")
        self.assertEqual(build["needs"], "plan")
        self.assertEqual(build["strategy"]["matrix"], {"os": "${{ fromJSON(needs.plan.outputs.os_archive_runners) }}"})
        self.assertIn("needs.plan.outputs.os_archive_runners != '[]'", build["if"])
        self.assertEqual(shared["needs"], ["plan", "test-os-build"])
        # Parts run whenever the archive was shared, even if the extras
        # after the upload failed, so one run reports every failure.
        self.assertEqual(
            shared["if"],
            "${{ !cancelled() && needs.plan.outputs.os_archive_matrix != '[]' && needs.test-os-build.outputs.archive-id != '' }}",
        )
        self.assertEqual(shared["strategy"]["matrix"], {"include": "${{ fromJSON(needs.plan.outputs.os_archive_matrix) }}"})

        # The build: archive (only where parts run from it), upload, then the extras.
        runs = [s for s in build["steps"] if RUN_CHECK.search(s.get("run", ""))]
        self.assertEqual([RUN_CHECK.search(s["run"]).group(1) for s in runs], ["rust_test", "rust_test"])
        self.assertEqual(runs[0]["env"]["CI_TEST_ARCHIVE"], "${{ needs.plan.outputs.os_archive_matrix != '[]' && 'build' || '' }}")
        self.assertEqual(runs[1]["env"]["CI_TEST_ARCHIVE"], "extras")
        self.assertEqual(runs[1]["if"], "needs.plan.outputs.os_archive_matrix != '[]'")
        upload = next(s for s in build["steps"] if str(s.get("uses", "")).startswith("actions/upload-artifact@"))
        self.assertEqual(upload["if"], "needs.plan.outputs.os_archive_matrix != '[]'")
        self.assertEqual(build["outputs"]["archive-id"], "${{ steps.%s.outputs.artifact-id }}" % upload["id"])
        steps = build["steps"]
        self.assertLess(steps.index(runs[0]), steps.index(upload))
        self.assertLess(steps.index(upload), steps.index(runs[1]))
        self.assertEqual(upload["with"]["name"], "test-archive-${{ matrix.os }}")
        self.assertEqual(upload["with"]["path"], "${{ runner.temp }}/" + NEXTEST_ARCHIVE_FILE.as_posix())
        keys = {s["with"]["name"] for s in steps if s.get("uses") == CACHE_ACTION}
        self.assertEqual(keys, {"debug-tests"})
        # Two compiles at a time on macOS, set after the cache step so the
        # key (which hashes CARGO* variables) is the one main saved.
        jobs = next(s for s in steps if "CARGO_BUILD_JOBS" in s.get("run", ""))
        self.assertEqual(jobs["if"], "runner.os == 'macOS'")
        self.assertEqual(jobs["run"].strip(), 'echo "CARGO_BUILD_JOBS=2" >> "$GITHUB_ENV"')
        cache = next(s for s in steps if s.get("uses") == CACHE_ACTION)
        self.assertLess(steps.index(cache), steps.index(jobs))
        self.assertLess(steps.index(jobs), steps.index(runs[0]))

        # The parts: no cache, no compile, the archive where ci-exec reads it.
        self.assertFalse([s for s in shared["steps"] if s.get("uses") in (CACHE_ACTION, SAVE_ACTION)])
        fetch = next(s for s in shared["steps"] if s.get("with", {}).get("name") == "test-archive-${{ matrix.os }}")
        self.assertEqual(fetch["with"]["path"], "${{ runner.temp }}/" + NEXTEST_ARCHIVE_FILE.parent.as_posix())
        test = next(s for s in shared["steps"] if RUN_CHECK.search(s.get("run", "")))
        self.assertEqual(test["env"]["CI_TEST_ARCHIVE"], "run")
        self.assertEqual(test["env"]["CI_TEST_PART"], "${{ format('{0}/{1}', matrix.part, matrix.parts) }}")

    def test_gate_sees_every_job_and_runs_always(self) -> None:
        gate = self.jobs["ci-gate"]
        self.assertEqual(gate["name"], "CI Gate")
        self.assertEqual(gate["if"], "always()")
        self.assertEqual(set(gate["needs"]), {"plan", *JOB_CHECKS, *OS_LEG_JOBS})
        run = next(s for s in gate["steps"] if "ci-exec.py gate" in s.get("run", ""))
        self.assertEqual(run["env"]["NEEDS_JSON"], "${{ toJSON(needs) }}")

    def test_native_gateway_runs_on_the_planned_os(self) -> None:
        job = self.jobs["native-gateway"]
        self.assertEqual(job["runs-on"], "${{ matrix.os }}")
        self.assertIs(job["strategy"]["fail-fast"], False)
        self.assertEqual(job["strategy"]["matrix"], {"os": "${{ fromJSON(needs.plan.outputs.os_matrix) }}"})
        steps = job["steps"]
        capnp = {
            s.get("if")
            for s in steps
            if s.get("uses") == CAPNPROTO_ACTION or ("capnp" in s.get("run", "") and "ci-exec.py" not in s.get("run", ""))
        }
        self.assertEqual(
            capnp,
            {f"runner.os == '{os}' && env.CI_SAVED_CACHE_CURRENT != 'true'" for os in ("Linux", "Windows")},
        )
        run = [s for s in steps if "ci-exec.py run native_gateway" in s.get("run", "")]
        self.assertEqual(len(run), 1)
        self.assertNotIn("if", run[0], "the smoke must run on every matrix child")
        text = WORKFLOW.read_text(encoding="utf-8")
        self.assertNotIn("windows_gateway", text)
        self.assertNotIn("windows-gateway", text)

    def test_windows_cluster_runs_on_windows_only(self) -> None:
        job = self.jobs["windows-cluster"]
        self.assertEqual(job["runs-on"], "windows-latest")
        self.assertNotIn("strategy", job)
        self.assertEqual(job["timeout-minutes"], 45)
        steps = job["steps"]
        capnp = [s for s in steps if "capnproto" in s.get("run", "") and "ci-exec.py" not in s.get("run", "")]
        self.assertEqual(len(capnp), 1)
        self.assertEqual(capnp[0].get("shell"), "pwsh")
        run = [s for s in steps if "ci-exec.py run windows_cluster" in s.get("run", "")]
        self.assertEqual(len(run), 1)
        self.assertNotIn("if", run[0])
        # The other is the build-only compile in the Windows gateway leg.
        text = WORKFLOW.read_text(encoding="utf-8")
        self.assertEqual(text.count("ci-exec.py run windows_cluster"), 2)
        hosted = [s for s in self.jobs["native-gateway"]["steps"] if "ci-exec.py run windows_cluster" in s.get("run", "")]
        self.assertEqual(len(hosted), 1)
        self.assertEqual(hosted[0]["if"], HOSTED_BUILD_IF % "windows_cluster")

    def test_envelope_builds_on_the_runner(self) -> None:
        job = self.jobs["release"]
        self.assertEqual(job["runs-on"], "ubuntu-latest")
        # A cold fat-LTO build and the envelope together.
        self.assertEqual(job["timeout-minutes"], 240)
        self.assertNotIn("container", job)
        self.assertNotIn("CARGO_BUILD_JOBS", job.get("env") or {})
        for step in job["steps"]:
            script = step.get("run", "")
            self.assertNotIn("pipefail", script, step.get("name"))
        runs = [s for s in job["steps"] if "ci-exec.py run envelope" in s.get("run", "")]
        self.assertEqual(len(runs), 1)
        # The envelope measures the binaries the release step built: it runs
        # after that step, in the same job, with the same environment.
        build = next(i for i, s in enumerate(job["steps"]) if "ci-exec.py run release" in s.get("run", ""))
        self.assertLess(build, job["steps"].index(runs[0]))
        self.assertNotIn("env", job["steps"][build])
        # Only the container's fetched apt packages, which Cargo never reads.
        self.assertEqual(set(runs[0].get("env", {})), {"ENVELOPE_DEBS"})

    def test_only_pull_requests_relax_release_lto(self) -> None:
        """The merge queue, main and OSV remediation keep the shipping profile."""
        job = self.jobs["release"]
        self.assertEqual(job["env"]["CARGO_PROFILE_RELEASE_LTO"], "${{ matrix.lto }}")
        self.assertIs(job["strategy"]["fail-fast"], False)
        # Pull requests build thin, a build-only main push seeds both caches,
        # everything else (merge queue, OSV remediation) builds fat.
        self.assertEqual(
            job["strategy"]["matrix"]["lto"],
            "${{ fromJSON(github.event_name == 'push' && github.ref == 'refs/heads/main' && !inputs.private-head"
            " && '[\"fat\",\"thin\"]' || github.event_name == 'pull_request' && !inputs.private-head"
            " && '[\"thin\"]' || '[\"fat\"]') }}",
        )
        self.assertIn("${{ matrix.lto }}", job["name"])
        # The LTO mode reaches the cache key through the CARGO* variables
        # every key hashes, so each mode keeps its own `release` cache.
        self.assertIn("CARGO", cargo_cache.ENV_PREFIXES)
        caches = [s for s in job["steps"] if s.get("uses") == CACHE_ACTION]
        self.assertEqual(len(caches), 1)
        self.assertEqual(caches[0]["with"]["name"], "release")
        cargo = tomllib.loads((REPO / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertIs(cargo["profile"]["release"]["lto"], True)
        self.assertEqual(cargo["profile"]["release"]["codegen-units"], 1)
        # No other job may override the release profile.
        for name, job in self.jobs.items():
            if name == "release":
                continue
            keys = set(job.get("env") or {}) | {k for s in job.get("steps", []) for k in (s.get("env") or {})}
            self.assertFalse({k for k in keys if k.startswith("CARGO_PROFILE_RELEASE")}, name)

    def test_native_gateway_smoke_inputs_exist(self) -> None:
        from ci_plan.plan import load_relations

        for pattern in load_relations().native_gateway_paths:
            if "*" not in pattern:
                self.assertTrue((REPO / pattern).is_file(), pattern)

    def test_nothing_can_hide_a_failure(self) -> None:
        for name, job in self.jobs.items():
            # A report-only job says so in its name and never reaches CI Gate
            # (REPORT_JOBS).
            if name in REPORT_JOBS:
                self.assertIs(job["continue-on-error"], True, name)
                self.assertIn("report only", job["name"], name)
            else:
                self.assertNotIn("continue-on-error", job, name)
            for step in job.get("steps", []):
                self.assertNotIn("continue-on-error", step, f"{name}: {step.get('name')}")

    def test_selective_ci_default_is_explicit(self) -> None:
        self.assertIn(self.wf["env"]["SELECTIVE_CI"], ("0", "1"))

    def test_build_only_is_limited_to_main_pushes(self) -> None:
        run = next(s["run"] for s in self.jobs["plan"]["steps"] if "ci-exec.py resolve" in s.get("run", ""))
        guard = '"${{ github.event_name }}" = "push" ] && [ "$GITHUB_REF" = "refs/heads/main" ]'
        self.assertIn(guard, run)
        self.assertEqual(run.count("--build-only"), 1)
        self.assertLess(run.index(guard), run.index("--build-only"))

    def test_only_build_only_jobs_save_caches(self) -> None:
        """A job that saves a cache must still run on the build-only main push."""
        from ci_plan.execute import BUILD_ONLY_JOBS

        savers: set[str] = set()
        for name, job in self.jobs.items():
            steps = job.get("steps", [])
            self.assertFalse([s for s in steps if str(s.get("uses", "")).startswith("Swatinem/rust-cache@")], name)
            caches = [s for s in steps if s.get("uses") == CACHE_ACTION]
            saves = [i for i, s in enumerate(steps) if s.get("uses") == SAVE_ACTION]
            for step in caches:
                with self.subTest(job=name):
                    self.assertIn(step["with"].get("name"), {"lint", "debug", "release", *REPORT_CACHES})
                    self.assertIn("CARGO_PROFILE_DEV_DEBUG", step["with"]["env-vars"].split())
                    listed = step["with"]["env-vars"].split()
                    key = step["with"]["name"]
                    own = BUILD_PLAN_ENV[REPORT_CACHES.get(key, key)]
                    self.assertIn(own, listed)
                    self.assertEqual([v for v in listed if v.startswith("CI_BUILD_PLAN_")], [own])
                    if "save" not in step["with"]:
                        self.assertFalse(saves, "a job that never saves has no save step")
                        continue
                    self.assertTrue(step["with"]["save"].startswith("${{ env.CI_BUILD_ONLY == 'true' && "))
                    savers.add(name)
                    # One save, the job's last step, for this restore's key.
                    self.assertEqual(len(caches), 1)
                    self.assertEqual(saves, [len(steps) - 1])
                    save = steps[saves[0]]
                    sid = step["id"]
                    self.assertEqual(save["if"], f"${{{{ !cancelled() && steps.{sid}.outputs.save == 'true' }}}}")
                    self.assertEqual(save["with"]["key"], f"${{{{ steps.{sid}.outputs.key }}}}")
                    self.assertEqual(save["with"]["paths"], f"${{{{ steps.{sid}.outputs.paths }}}}")
        # The shared OS test parts compile nothing, so they have no cache.
        self.assertEqual(savers, set(BUILD_ONLY_JOBS) | (set(OS_LEG_JOBS) - OS_LEG_TEST_ONLY_JOBS) | set(REPORT_JOBS))

    def test_cache_keys_cover_the_manifests_and_toolchain(self) -> None:
        """Every Cargo.toml (its `[profile]` tables too), lockfile and toolchain file is in the key."""
        tracked = subprocess.run(
            ["git", "ls-files", "--", *cargo_cache.KEY_FILE_PATHSPECS], cwd=REPO, capture_output=True, text=True, check=True
        ).stdout.split()
        for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "fuzz/Cargo.toml"):
            self.assertIn(name, tracked)

    def test_cache_keys_follow_the_build_only_plan(self) -> None:
        """Each CI_BUILD_PLAN_* is the digest of what the build-only push compiles into that cache.

        Without it, a change to those builds keeps the old key: the
        build-only push skips the build and later runs compile cold.
        """
        import json

        from ci_plan.execute import build_plan_digests, resolve

        meta = json.loads((SCRIPTS / "tests/ci_plan_fixtures/workspace_metadata.json").read_text())
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="1",
            checkout_sha="x",
            event="push",
            force_full=True,
            build_only=True,
            paths=["Cargo.lock"],
            metadata=meta,
            workspace=REPO,
        )
        for key, digest in build_plan_digests(art, REPO).items():
            var = BUILD_PLAN_ENV[key]
            with self.subTest(cache=key):
                self.assertEqual(
                    self.wf["env"].get(var),
                    digest,
                    f"the build-only builds for the `{key}` cache changed: set {var} to \"{digest}\" in ci.yml",
                )

    def test_cached_jobs_install_the_pin_before_the_key(self) -> None:
        """The key hashes the toolchain the checkout resolves, so the pin is installed first."""
        for name, job in self.jobs.items():
            steps = job.get("steps", [])
            caches = [i for i, s in enumerate(steps) if s.get("uses") == CACHE_ACTION]
            if not caches:
                continue
            with self.subTest(job=name):
                install = [i for i, s in enumerate(steps) if str(s.get("uses", "")).startswith("dtolnay/rust-toolchain@")]
                self.assertEqual(len(install), 1)
                self.assertLess(install[0], caches[0])

    def test_build_only_jobs_skip_when_their_saved_cache_is_current(self) -> None:
        """Each cache-saving job looks its own key up first and skips the build on a hit."""
        from ci_plan.execute import BUILD_ONLY_JOBS, SAVED_CACHE_CURRENT_ENV

        self.assertEqual(
            self.wf["env"]["CI_BUILD_ONLY"],
            "${{ github.event_name == 'push' && github.ref == 'refs/heads/main' }}",
        )
        for name in (*BUILD_ONLY_JOBS, "macos"):
            with self.subTest(job=name):
                steps = self.jobs[name]["steps"]
                caches = [i for i, s in enumerate(steps) if s.get("uses") == CACHE_ACTION]
                self.assertEqual(len(caches), 1)
                cache = steps[caches[0]]
                self.assertIn("save", cache["with"])
                if name == "native-gateway":
                    # Linux never saves here, so a build-only Linux leg always skips.
                    skip = steps[caches[0] - 1]
                    self.assertEqual(skip["if"], "env.CI_BUILD_ONLY == 'true' && runner.os == 'Linux'")
                    self.assertIn(f'echo "{SAVED_CACHE_CURRENT_ENV}=true" >> "$GITHUB_ENV"', skip["run"])
                    self.assertEqual(cache["if"], f"env.{SAVED_CACHE_CURRENT_ENV} != 'true'")
                    self.assertIn("matrix.os != 'ubuntu-latest'", cache["with"]["save"])
        # The action looks the exact key up only when the job saves, and then
        # skips the build instead of restoring.
        action = yaml.safe_load((REPO / ".github/actions/cargo-cache/action.yml").read_text(encoding="utf-8"))
        steps = {s.get("id") or s["name"]: s for s in action["runs"]["steps"]}
        lookup = steps["current"]
        self.assertEqual(lookup["if"], "inputs.save == 'true' && inputs.build-only == 'true'")
        self.assertEqual(action["inputs"]["build-only"]["default"], "true")
        self.assertIs(lookup["with"]["lookup-only"], True)
        self.assertNotIn("restore-keys", lookup["with"])
        self.assertEqual(lookup["with"]["key"], "${{ steps.key.outputs.key }}")
        skip = steps["Skip the build when the saved cache is current"]
        self.assertEqual(skip["if"], "steps.current.outputs.cache-hit == 'true'")
        self.assertIn(f'echo "{SAVED_CACHE_CURRENT_ENV}=true" >> "$GITHUB_ENV"', skip["run"])
        self.assertEqual(steps["restore"]["if"], "steps.current.outputs.cache-hit != 'true'")
        units = steps["units"]
        # Nothing to record when the exact key is saved: neither looked up
        # (a build-only job) nor restored (a job that builds anyway).
        self.assertEqual(
            units["if"],
            "inputs.save == 'true' && steps.current.outputs.cache-hit != 'true' && steps.restore.outputs.cache-hit != 'true'",
        )
        self.assertIn(cargo_cache.UNITS_DIR_ENV, units["run"])

    def test_every_workflow_uses_the_cache_actions(self) -> None:
        """Outside CI, a job restores a cache CI saves, under CI's environment, or saves its own."""
        ci_env = {k: v for k, v in self.wf["env"].items() if k.startswith(cargo_cache.ENV_PREFIXES)}
        # Set only for an unpublished OSV remediation bump; "false" otherwise.
        ci_env["CARGO_TERM_QUIET"] = "false"
        own: dict[str, str] = {}
        restoring: set[str] = set()
        for path in sorted((REPO / ".github/workflows").glob("*.yml")):
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("Swatinem/rust-cache", text, path.name)
            if path == WORKFLOW:
                continue
            workflow = yaml.safe_load(text)
            for name, job in workflow["jobs"].items():
                steps = job.get("steps", [])
                saves = [i for i, s in enumerate(steps) if s.get("uses") == SAVE_ACTION]
                for i, step in enumerate(steps):
                    if step.get("uses") != CACHE_ACTION:
                        continue
                    where = f"{path.name}: {name}"
                    with self.subTest(where):
                        given = step["with"]
                        if "save" not in given:
                            # A cache no job saves for this environment is never found.
                            self.assertEqual(saves, [])
                            restoring.add(path.name)
                            self.assertIn(given["name"], {"debug", "release"})
                            env = {**(workflow.get("env") or {}), **(job.get("env") or {})}
                            env = {k: v for k, v in env.items() if k.startswith(cargo_cache.ENV_PREFIXES)}
                            lto = {"CARGO_PROFILE_RELEASE_LTO": "fat"} if given["name"] == "release" else {}
                            self.assertEqual(env, {**ci_env, **lto})
                            continue
                        # Its own cache, which no other workflow saves, keyed by
                        # what the job builds, since no build plan digest covers it.
                        self.assertNotIn(given["name"], {"lint", "debug", "release", *REPORT_CACHES})
                        self.assertNotIn(given["name"], own)
                        own[given["name"]] = path.name
                        self.assertEqual(given["build-only"], "false")
                        self.assertIn(f".github/workflows/{path.name}", given["plan-files"].split())
                        for plan_file in given["plan-files"].split():
                            self.assertTrue((REPO / plan_file).is_file(), plan_file)
                        # Saved last (saving prunes `target/`), only when the job passed: an
                        # exact key is never saved again, so a partial build must not take it.
                        self.assertEqual(saves, [len(steps) - 1])
                        self.assertGreater(saves[0], i)
                        save = steps[saves[0]]
                        self.assertEqual(save["if"], f"steps.{step['id']}.outputs.save == 'true'")
                        self.assertEqual(save["with"].get("target-dir"), given.get("target-dir"))
                        # Something in the job reports its units (scripts/cargo_cache.py run,
                        # or ci-exec.py, which runs every command that way).
                        runs = " ".join(s.get("run", "") for s in steps[i:])
                        self.assertRegex(runs, r"cargo_cache\.py run -- |ci-exec\.py prereqs ")
        self.assertEqual(
            own, {"docs-markdown": "docs-publish.yml", "model-packs": "model-packs.yml", "mutants": "mutation.yml"}
        )
        self.assertEqual(
            restoring,
            {"envelope-calibration.yml", "sql-v1-proptest.yml", "storage-bounds.yml", "workerd-pin-bump.yml"},
        )

    def test_cache_actions_never_delete_on_restore(self) -> None:
        """Restoring runs no cleanup: only the save action prunes, from Cargo's reports."""
        restore = yaml.safe_load((REPO / ".github/actions/cargo-cache/action.yml").read_text(encoding="utf-8"))
        runs = " ".join(s.get("run", "") for s in restore["runs"]["steps"])
        self.assertNotIn("prune", runs)
        self.assertNotIn("rm ", runs)
        save = yaml.safe_load((REPO / ".github/actions/cargo-cache-save/action.yml").read_text(encoding="utf-8"))
        prune, store = save["runs"]["steps"]
        self.assertIn("scripts/cargo_cache.py prune", prune["run"])
        self.assertTrue(store["uses"].startswith("actions/cache/save@"))

    def test_site_job_needs_no_rust_and_keeps_private_reports(self) -> None:
        job = self.jobs["site"]
        self.assertEqual(job["runs-on"], "ubuntu-latest")
        uses = [str(s.get("uses", "")) for s in job["steps"]]
        self.assertFalse([u for u in uses if u.startswith(("dtolnay/", CACHE_ACTION))], "the site job runs no cargo")
        upload = [s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/upload-artifact@")]
        # Lighthouse reports, coverage and the Worker bundles.
        self.assertEqual(len(upload), 3)
        for step in upload:
            self.assertIn("!inputs.private-head", step["if"], step["with"]["name"])
        node = next(s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/setup-node@"))
        for lock in ("tools/site/package-lock.json", "tools/site/audit/package-lock.json", "tools/diagnostics-collector/package-lock.json", "tools/demo/package-lock.json", "tools/catalog/package-lock.json", "tools/link/package-lock.json", "tools/discord/package-lock.json", "tools/search-words/package-lock.json"):
            self.assertIn(lock, node["with"]["cache-dependency-path"])

    def test_fail_fast_job_is_merge_group_only_and_alone_can_cancel(self) -> None:
        job = self.jobs[FAIL_FAST_JOB]
        self.assertEqual(job["if"], "github.event_name == 'merge_group' || inputs.private-head")
        self.assertEqual(job["permissions"], {"actions": "write"})
        # Outlasts the queue's 300-minute status check timeout
        # (docs/contributing/ci.md#branch-protection-and-the-merge-queue).
        self.assertGreater(job["timeout-minutes"], 300)
        self.assertNotIn("needs", job, "must watch from the start of the run")
        for step in job["steps"]:
            self.assertNotIn("uses", step, "must not check out or run repository code")
        self.assertIn('gh run cancel "$RUN_ID"', job["steps"][0]["run"])
        # A report-only job's failure never cancels the run (REPORT_JOBS).
        self.assertIn('(.name | contains("report only"))', job["steps"][0]["run"])
        # A group the queue dropped (its branch deleted) is cancelled too,
        # checked only after the CI Gate test, since a merged group's branch
        # is deleted as well.
        watch = job["steps"][0]
        self.assertEqual(watch["env"]["QUEUE_REF"], "${{ github.event.merge_group.head_ref }}")
        script = watch["run"]
        self.assertIn('git ls-remote --exit-code "https://github.com/$GH_REPO.git" "$QUEUE_REF"', script)
        self.assertLess(script.index("CI Gate$' <<<\"$jobs\""), script.index("git ls-remote"))
        self.assertNotIn(FAIL_FAST_JOB, self.jobs["ci-gate"]["needs"])
        for name, other in self.jobs.items():
            if name == "ci-gate":
                # Read-only, for the stranded-job step.
                self.assertEqual(
                    other["permissions"],
                    {"contents": "read", "actions": "read", "checks": "read", "issues": "read"},
                )
            elif name == "plan":
                # Read-only, for the lane step.
                self.assertEqual(other["permissions"], {"contents": "read", "actions": "read"})
            elif name != FAIL_FAST_JOB:
                self.assertNotIn("permissions", other, name)
        self.assertEqual(self.wf["permissions"], {"contents": "read"})

    def _run_fail_fast(self, *, jobs: str, started: str, ls_remote_status: int) -> tuple[int, str, list[str]]:
        """Runs the fail-fast watch script once under the step shell's ``bash -e``.

        ``gh`` and ``git`` are stubs on ``PATH``: ``gh api`` prints the
        already-filtered job lines (``started`` for the started-jobs query,
        ``jobs`` otherwise), ``gh run cancel`` records its arguments, and
        ``git ls-remote`` exits with ``ls_remote_status``. ``sleep`` exits 99,
        so a script that would wait for another poll stops at once.

        Args:
            jobs: Lines ``status|conclusion|name`` for the jobs query.
            started: Job names for the started-jobs query.
            ls_remote_status: Exit status of ``git ls-remote --exit-code``.

        Returns:
            The script's exit status, its combined output, and the argument
            lines of every ``gh run cancel`` call.
        """
        script = self.jobs[FAIL_FAST_JOB]["steps"][0]["run"]
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = Path(tmp)
            cancels = bin_dir / "cancels"
            stubs = {
                "gh": (
                    '#!/bin/sh\n'
                    'if [ "$1" = run ] && [ "$2" = cancel ]; then echo "$@" >> "$CANCELS"; exit 0; fi\n'
                    'case "$*" in *\'.status != "queued"\'*) printf "%s\\n" "$STARTED" ;; *) printf "%s\\n" "$JOBS" ;; esac\n'
                ),
                "git": '#!/bin/sh\nexit "$LS_REMOTE_STATUS"\n',
                "sleep": "#!/bin/sh\nexit 99\n",
            }
            for name, body in stubs.items():
                (bin_dir / name).write_text(body, encoding="utf-8")
                (bin_dir / name).chmod(0o755)
            env = {
                "PATH": f"{bin_dir}:{os.environ['PATH']}",
                "CANCELS": str(cancels),
                "JOBS": jobs,
                "STARTED": started,
                "LS_REMOTE_STATUS": str(ls_remote_status),
                "GH_REPO": "Bookclerk/bookclerk",
                "RUN_ID": "1",
                "QUEUE_REF": "refs/heads/gh-readonly-queue/main/pr-1-abc",
            }
            done = subprocess.run(
                ["bash", "-e", "-c", script], env=env, capture_output=True, text=True, timeout=30, check=False
            )
            calls = cancels.read_text(encoding="utf-8").splitlines() if cancels.exists() else []
        return done.returncode, done.stdout + done.stderr, calls

    def test_fail_fast_cancels_a_dropped_group_under_bash_e(self) -> None:
        # The step shell is `bash -e`: a missing queue branch (ls-remote exit
        # 2) must reach the cancel instead of ending the step with status 2.
        status, output, calls = self._run_fail_fast(
            jobs="in_progress||plan\nqueued||CI Gate", started="plan", ls_remote_status=2
        )
        self.assertEqual(status, 0, output)
        self.assertEqual(calls, ["run cancel 1"])
        self.assertIn("no longer exists", output)

    def test_fail_fast_keeps_a_merged_group_whose_gate_started(self) -> None:
        # A merged group's branch is deleted too; with CI Gate started the
        # watch ends without cancelling.
        status, output, calls = self._run_fail_fast(
            jobs="completed|success|plan\nin_progress||CI Gate", started="plan\nCI Gate", ls_remote_status=2
        )
        self.assertEqual(status, 0, output)
        self.assertEqual(calls, [])

    def test_fail_fast_cancels_on_a_failed_job_and_waits_otherwise(self) -> None:
        status, output, calls = self._run_fail_fast(
            jobs="completed|failure|fmt / clippy / docs\nin_progress||tray\nqueued||CI Gate",
            started="fmt / clippy / docs\ntray",
            ls_remote_status=0,
        )
        self.assertEqual(status, 0, output)
        self.assertEqual(calls, ["run cancel 1"])
        self.assertIn("fmt / clippy / docs", output)
        # A live group with nothing failed polls again (the stub sleep exits 99).
        status, output, calls = self._run_fail_fast(
            jobs="in_progress||tray\nqueued||CI Gate", started="tray", ls_remote_status=0
        )
        self.assertEqual(status, 99, output)
        self.assertEqual(calls, [])

    def test_test_job_installs_pinned_nextest(self) -> None:
        steps = self.jobs["test"]["steps"]
        install = [s for s in steps if str(s.get("uses", "")).startswith("taiki-e/install-action@")]
        self.assertEqual(len(install), 2)
        # The nextest pin lives in .tool-versions (test_dev_env.py checks it).
        self.assertEqual(install[0]["with"]["tool"], "cargo-nextest@${{ steps.pins.outputs.cargo-nextest }}")
        pins = [s for s in steps if s.get("id") == "pins"]
        self.assertEqual(len(pins), 1)
        self.assertIn('python3 scripts/tool_versions.py github-output >> "$GITHUB_OUTPUT"', pins[0]["run"])
        self.assertLess(steps.index(pins[0]), steps.index(install[0]))
        self.assertRegex(install[1]["with"]["tool"], r"^cargo-llvm-cov@\d+\.\d+\.\d+$")

    def test_test_job_splits_into_parts(self) -> None:
        """Each `test` leg runs one part and keeps its reports apart from the others'."""
        job = self.jobs["test"]
        self.assertEqual(job["strategy"], {"fail-fast": False, "matrix": {"part": "${{ fromJSON(needs.plan.outputs.test_parts) }}"}})
        # On the step, not the job: the job env matches mutation.yml's.
        test = [s for s in job["steps"] if s.get("name") == "Test"]
        self.assertEqual(len(test), 1)
        self.assertEqual(test[0]["env"]["CI_TEST_PART"], "${{ format('{0}/{1}', matrix.part, strategy.job-total) }}")
        self.assertNotIn("CI_TEST_PART", job["env"])
        keep = {s["name"]: s for s in job["steps"] if s.get("name", "").startswith("Keep the ")}
        self.assertIn('"$CI_COVERAGE_DIR/rust/part-$PART/junit.xml"', keep["Keep the Rust test results"]["run"])
        self.assertIn('"$CI_COVERAGE_DIR/contract/part-$PART/"', keep["Keep the Web API contract report"]["run"])
        for step in keep.values():
            self.assertEqual(step["env"]["PART"], "${{ matrix.part }}")

    def test_coverage_reports_flow_to_the_gate(self) -> None:
        """Test jobs upload `coverage-*` reports; CI Gate judges them after the job comparison."""
        uploads = {
            s["with"]["name"]: (name, s)
            for name, job in self.jobs.items()
            for s in job["steps"]
            if str(s.get("uses", "")).startswith("actions/upload-artifact@") and s["with"]["name"].startswith("coverage-")
        }
        self.assertEqual(set(uploads), {"coverage-rust-${{ matrix.part }}", "coverage-check", "coverage-workers"})
        for artifact, (job, step) in uploads.items():
            self.assertEqual(step["with"]["path"], "${{ runner.temp }}/coverage", artifact)
            # Not for an unpublished OSV remediation bump (see the plan job).
            self.assertIn("!inputs.private-head", step["if"], artifact)
            # A build-only main push runs no tests: a step that requires
            # files must skip it (a missing report failed every main push).
            if "error" in str(step["with"].get("if-no-files-found")):
                self.assertIn("env.CI_BUILD_ONLY != 'true'", step["if"], artifact)
        patch = next(s for s in self.jobs["plan"]["steps"] if s.get("with", {}).get("name") == "ci-patch")
        self.assertIn("!inputs.private-head", patch["if"])
        # Instrumentation is exported after the cache step, so the cache key
        # (which hashes CARGO*/RUST* variables) stays the uninstrumented one.
        steps = self.jobs["test"]["steps"]
        names = [s.get("name") for s in steps]
        self.assertLess(names.index("Cache cargo"), names.index("Instrument the build for coverage"))
        self.assertLess(names.index("Instrument the build for coverage"), names.index("Test"))
        gate = self.jobs["ci-gate"]["steps"]
        compare = next(i for i, s in enumerate(gate) if "ci-exec.py gate" in s.get("run", ""))
        coverage = next(i for i, s in enumerate(gate) if "coverage_gate.py" in s.get("run", ""))
        self.assertLess(compare, coverage)
        self.assertIn("!inputs.private-head", gate[coverage]["if"])

    def test_custom_harness_targets_are_listed(self) -> None:
        """Every `harness = false` test target runs outside nextest (see CUSTOM_HARNESS_TESTS)."""
        from ci_plan.execute import CUSTOM_HARNESS_TESTS

        found = set()
        for manifest in REPO.glob("**/Cargo.toml"):
            # .cargo-home is the Dev Container's CARGO_HOME, inside the
            # checkout: its registry sources are not workspace packages.
            if {"target", "node_modules", ".cargo-home"} & set(manifest.parts):
                continue
            data = tomllib.loads(manifest.read_text(encoding="utf-8"))
            for test in data.get("test", []):
                if test.get("harness") is False:
                    found.add((data["package"]["name"], test["name"]))
        self.assertEqual(found, set(CUSTOM_HARNESS_TESTS))

    def test_fuzz_targets_are_wired_end_to_end(self) -> None:
        """Every fuzz target has a seed corpus, a planner route and a replay test,
        and every fuzzed crate is on the ClusterFuzzLite PR path filter
        (docs/adr/untrusted-input-fuzzing.md)."""
        fuzz = tomllib.loads((REPO / "fuzz" / "Cargo.toml").read_text(encoding="utf-8"))
        targets = sorted(b["name"] for b in fuzz.get("bin", []))
        self.assertTrue(targets)
        relations = tomllib.loads(
            (REPO / "scripts" / "ci_plan" / "relations.toml").read_text(encoding="utf-8")
        )
        corpus_owner: dict[str, str] = {}
        for ti in relations.get("test_input", []):
            for pattern in ti["paths"]:
                if pattern.startswith("fuzz/corpus/"):
                    corpus_owner[pattern.split("/")[2]] = ti["package"]
        packages = {
            tomllib.loads(m.read_text(encoding="utf-8"))["package"]["name"]: m.parent
            for m in (REPO / "crates").glob("**/Cargo.toml")
            if "target" not in m.parts and "node_modules" not in m.parts
        }
        for target in targets:
            with self.subTest(target=target):
                corpus = REPO / "fuzz" / "corpus" / target
                self.assertTrue(
                    any(p.is_file() for p in corpus.iterdir()) if corpus.is_dir() else False,
                    f"fuzz/corpus/{target}/ needs at least one seed",
                )
                owner = corpus_owner.get(target)
                self.assertIsNotNone(owner, f"relations.toml has no test_input for fuzz/corpus/{target}/**")
                replay = packages[owner] / "tests" / "fuzz_corpus.rs"
                self.assertTrue(replay.is_file(), f"{owner} has no tests/fuzz_corpus.rs")
                self.assertIn(target, replay.read_text(encoding="utf-8"), f"{replay} does not replay {target}")
        for name in (REPO / "fuzz" / "dictionaries").iterdir():
            with self.subTest(dictionary=name.name):
                self.assertIn(name.stem, targets, f"{name.name} names no fuzz target")
                self.assertIn(name.suffix, {".dict", ".options"})
        pr = yaml.safe_load(
            (REPO / ".github" / "workflows" / "cflite-pr.yml").read_text(encoding="utf-8")
        )
        on = pr.get("on") or pr.get(True)
        filter_paths = set(on["pull_request"]["paths"])
        for name, dep in fuzz["dependencies"].items():
            if isinstance(dep, dict) and "path" in dep:
                # Relative to the repository, so nested crates such as
                # crates/bookclerk-plugins/optional/<plugin> match too.
                crate_dir = Path(dep["path"]).relative_to("..").as_posix()
                with self.subTest(dependency=name):
                    self.assertIn(
                        f"{crate_dir}/**",
                        filter_paths,
                        f"cflite-pr.yml must fuzz on changes to {crate_dir}",
                    )

    def test_actions_are_pinned(self) -> None:
        local = (PRIVATE_HEAD_ACTION, CAPNPROTO_ACTION, APT_DEBS_ACTION, CACHE_ACTION, SAVE_ACTION)
        for name, job in self.jobs.items():
            for step in job.get("steps", []):
                uses = step.get("uses")
                if uses in local:
                    continue
                if uses:
                    self.assertRegex(uses, r"@[0-9a-f]{40}$", f"{name}: {uses}")
        for path in local:
            action = yaml.safe_load((REPO / path / "action.yml").read_text(encoding="utf-8"))
            for step in action["runs"]["steps"]:
                if "uses" in step and step["uses"] not in local:
                    self.assertRegex(step["uses"], r"@[0-9a-f]{40}$", path)

    def test_apt_packages_come_from_the_shared_action(self) -> None:
        """An Ubuntu archive outage must not fail a job that main's cached packages can serve."""
        for workflow in sorted((REPO / ".github" / "workflows").glob("*.yml")):
            text = workflow.read_text(encoding="utf-8")
            self.assertIsNone(
                re.search(r"\bapt(?:-get)?\s+(?:-\S+\s+)*install\b", text),
                f"{workflow.name}: install apt packages through {APT_DEBS_ACTION}",
            )
        action = yaml.safe_load((REPO / APT_DEBS_ACTION / "action.yml").read_text(encoding="utf-8"))
        steps = {step["name"]: step for step in action["runs"]["steps"]}
        save = steps["Save the packages for this week"]
        self.assertIn("github.ref == 'refs/heads/main'", save["if"])
        self.assertIn("github.event_name != 'pull_request'", save["if"])
        self.assertIn("github.event_name != 'pull_request_target'", save["if"])
        install = steps["Install the packages"]
        self.assertIn("Acquire::Retries=", install["run"])
        # Cached files go through the script that never reaches a mirror:
        # `apt-get install ./x.deb` still prefers the mirrors' copy.
        self.assertEqual(install["env"]["INSTALL_DEBS"], "${{ github.workspace }}/scripts/ci/install-debs.sh")
        self.assertIn('bash "$INSTALL_DEBS"', install["run"])

    def test_cflite_image_installs_from_several_mirrors(self) -> None:
        """build_fuzzers clones the repository afresh, so the image build must survive an archive outage itself."""
        dockerfile = (REPO / ".clusterfuzzlite" / "Dockerfile").read_text(encoding="utf-8")
        self.assertNotIn("apt-get", dockerfile, "install through .clusterfuzzlite/install-packages.sh")
        self.assertIn("RUN /tmp/cflite/install-packages.sh", dockerfile)
        script = (REPO / ".clusterfuzzlite" / "install-packages.sh").read_text(encoding="utf-8")
        self.assertIn("mirror+file:", script)
        self.assertIn("Acquire::Retries=", script)
        self.assertRegex(script, r"timeout [^\n]*\d+m \"\$@\"", "each apt-get attempt has a wall-clock bound")
        listed = re.findall(r"^http://\S+/ubuntu/$", script, re.MULTILINE)
        self.assertGreaterEqual(len({u.split("/")[2] for u in listed}), 3, listed)

    # --- OSV remediation runs (workflow_call with private-head) -------------

    def test_private_head_follows_every_checkout(self) -> None:
        """Every job tests the sealed bump, not main, when private-head is set."""
        for name, job in self.jobs.items():
            if name == FAIL_FAST_JOB:
                continue
            steps = job["steps"]
            # Checkouts of this repository; another repository's (the public
            # visual baselines) holds no code the sealed bump changes.
            checkout = [
                i
                for i, s in enumerate(steps)
                if str(s.get("uses", "")).startswith("actions/checkout@") and "repository" not in s.get("with", {})
            ]
            self.assertEqual(len(checkout), 1, name)
            # The plan job first refuses a private-head call without a commit id.
            offset = 2 if name == "plan" else 1
            head = steps[checkout[0] + offset]
            self.assertEqual(head.get("uses"), PRIVATE_HEAD_ACTION, name)
            self.assertEqual(head.get("if"), "inputs.private-head", name)
            self.assertEqual(head["with"]["key"], "${{ secrets.OSV_REMEDIATION_BUNDLE_KEY }}", name)
            self.assertEqual(head["with"]["sha"], "${{ inputs.private-sha }}", name)

    def test_private_head_saves_no_caches_and_runs_everything(self) -> None:
        triggers = self.wf.get("on", self.wf.get(True))
        self.assertEqual(triggers["workflow_call"]["inputs"]["private-head"]["default"], False)
        self.assertEqual(self.wf["env"]["CARGO_TERM_QUIET"], "${{ inputs.private-head && 'true' || 'false' }}")
        for name, job in self.jobs.items():
            for step in job.get("steps", []):
                uses = str(step.get("uses", ""))
                with self.subTest(job=name, step=step.get("name", uses)):
                    save = step.get("with", {}).get("save")
                    if uses == CACHE_ACTION and save is not None:
                        # Any build-only/matrix condition, always ANDed with the private-head veto.
                        self.assertRegex(save, r"^\$\{\{ [^|]+ && !inputs\.private-head \}\}$")
                    if uses.startswith("actions/setup-node@") and "cache" in step.get("with", {}):
                        self.assertEqual(step["with"]["cache"], "${{ !inputs.private-head && 'npm' || '' }}")
                    if uses.startswith("astral-sh/setup-uv@"):
                        self.assertIs(step.get("with", {}).get("enable-cache"), False)
        run = next(s["run"] for s in self.jobs["plan"]["steps"] if "ci-exec.py resolve" in s.get("run", ""))
        force = next(line for line in run.splitlines() if "--force-full" not in line and "merge_group\"" in line)
        self.assertEqual(
            force.strip(),
            'if [ "${{ github.event_name }}" = "merge_group" ] || [ "$GITHUB_REF" = "refs/heads/main" ]'
            ' || [ "${{ inputs.private-head }}" = "true" ]; then',
        )
        steps = self.jobs["plan"]["steps"]
        guard = next(i for i, s in enumerate(steps) if s.get("name") == "Require the sealed commit id")
        self.assertEqual(steps[guard]["if"], "inputs.private-head && inputs.private-sha == ''")
        self.assertIn("exit 1", steps[guard]["run"])
        head = next(i for i, s in enumerate(steps) if s.get("uses") == PRIVATE_HEAD_ACTION)
        self.assertLess(guard, head)
        shas = next(s["run"] for s in self.jobs["plan"]["steps"] if s.get("id") == "shas")
        self.assertLess(shas.index("inputs.private-head"), shas.index("pull_request"))


class DraftDeferredWorkflowTests(unittest.TestCase):
    """Heavy pull request workflows wait for `ready_for_review` on a draft."""

    DEFERRED = {
        "codeql.yml": "languages",
        "cflite-pr.yml": "pr",
        "docker-image.yml": "image",
        "devcontainer-image.yml": "image",
        "images-publish.yml": "plan",
        "abs-integration.yml": "abs-smoke",
        "model-packs.yml": "build",
    }
    GATE = "github.event_name != 'pull_request' || !github.event.pull_request.draft"
    # Workflows whose gated job also skips for a visual approval commit
    # carried over (scripts/ci_carry.py), found by their `carry` job.
    CARRIED = frozenset({"cflite-pr.yml", "docker-image.yml", "images-publish.yml", "model-packs.yml"})
    CARRIED_GATE = f"!cancelled() && ({GATE}) && needs.carry.outputs.run-id == ''"

    def test_heavy_workflows_skip_drafts_and_run_when_ready(self) -> None:
        for name, root in self.DEFERRED.items():
            with self.subTest(workflow=name):
                wf = yaml.safe_load((REPO / ".github" / "workflows" / name).read_text(encoding="utf-8"))
                on = wf.get("on", wf.get(True))
                self.assertEqual(
                    on["pull_request"]["types"], ["opened", "synchronize", "reopened", "ready_for_review"]
                )
                if name in self.CARRIED:
                    self.assertEqual(wf["jobs"][root]["if"], self.CARRIED_GATE)
                    self.assertEqual(wf["jobs"][root]["needs"], "carry")
                    self.assertIn("!github.event.pull_request.draft", wf["jobs"]["carry"]["if"])
                else:
                    self.assertEqual(wf["jobs"][root]["if"], self.GATE)
                # Every other job depends on the gated one, so none starts on a draft
                # (one that only the schedule starts never sees a pull request).
                for job, body in wf["jobs"].items():
                    if body.get("if", "").startswith("github.event_name == 'schedule' && "):
                        continue
                    if job not in (root, "carry"):
                        needs = body.get("needs", [])
                        self.assertIn(root, [needs] if isinstance(needs, str) else needs, job)

    def test_visual_approval_commits_look_for_their_parent_run(self) -> None:
        """Each carried workflow asks ci_carry.py about its own runs only."""
        wf_dir = REPO / ".github" / "workflows"
        for name in sorted(self.CARRIED):
            with self.subTest(workflow=name):
                wf = yaml.safe_load((wf_dir / name).read_text(encoding="utf-8"))
                carry = wf["jobs"]["carry"]
                self.assertEqual(carry["permissions"], {"contents": "read", "actions": "read"})
                outputs = {"run-id": "${{ steps.carry.outputs.run-id }}"}
                if name == "cflite-pr.yml":
                    # It also picks the slot the fuzzing waits in.
                    outputs["slots"] = carry["outputs"]["slots"]
                self.assertEqual(carry["outputs"], outputs)
                step = next(s for s in carry["steps"] if s.get("id") == "carry")
                self.assertIn(f"scripts/ci_carry.py find --repo \"$REPO\" --workflow {name}", step["run"])
                self.assertIn("--kind run", step["run"])
        codeql = yaml.safe_load((wf_dir / "codeql.yml").read_text(encoding="utf-8"))
        step = next(s for s in codeql["jobs"]["languages"]["steps"] if s.get("id") == "carry")
        self.assertIn("--workflow codeql.yml", step["run"])
        self.assertIn("--kind run", step["run"])
        ci = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
        plan_steps = ci["jobs"]["plan"]["steps"]
        ids = [s.get("id") for s in plan_steps]
        # The parent is found before the base is chosen and the plan resolved.
        self.assertLess(ids.index("carry"), ids.index("shas"))
        self.assertLess(ids.index("shas"), ids.index("resolve"))
        step = plan_steps[ids.index("carry")]
        self.assertIn("--workflow ci.yml", step["run"])
        self.assertIn("--kind ci", step["run"])
        self.assertIn("!github.event.pull_request.draft", step["if"])
        self.assertIn("!inputs.private-head", step["if"])
        gate_steps = ci["jobs"]["ci-gate"]["steps"]
        keep = next(s for s in gate_steps if s.get("name") == "Keep the gate verdict")
        self.assertEqual(keep["with"]["name"], "ci-gate-verdict-${{ github.run_attempt }}")
        write = next(s for s in gate_steps if s.get("name") == "Write the gate verdict")
        self.assertEqual(write["env"]["COVERAGE_OUTCOME"], "${{ steps.coverage.outcome }}")
        self.assertEqual(write["env"]["CONTRACT_OUTCOME"], "${{ steps.contract.outcome }}")

    def test_jobs_after_carry_still_run_when_it_is_skipped(self) -> None:
        """Every job downstream of `carry` survives `carry` being skipped.

        `carry` is skipped on every event but a pull request. A job whose
        `if` has no status function gets an implicit `success()`, which a
        skipped ancestor fails, so the image and model pack publishing on
        main was silently skipped. Each later job must start with
        `!cancelled()` or `always()` and check its own needs' results.
        """
        wf_dir = REPO / ".github" / "workflows"
        for name in sorted(self.CARRIED):
            wf = yaml.safe_load((wf_dir / name).read_text(encoding="utf-8"))
            jobs = wf["jobs"]
            self.assertIn("pull_request", jobs["carry"]["if"])

            def needs_of(job: str) -> list[str]:
                raw = jobs[job].get("needs", [])
                return [raw] if isinstance(raw, str) else list(raw)

            downstream: set[str] = set()
            changed = True
            while changed:
                changed = False
                for job in jobs:
                    if job not in downstream and any(n == "carry" or n in downstream for n in needs_of(job)):
                        downstream.add(job)
                        changed = True
            self.assertTrue(downstream, name)
            for job in sorted(downstream):
                with self.subTest(workflow=name, job=job):
                    cond = " ".join(str(jobs[job].get("if", "")).split())
                    self.assertTrue(
                        cond.startswith("!cancelled() &&") or cond.startswith("always() &&"),
                        f"{name}: job {job!r} would be skipped whenever carry is: {cond!r}",
                    )
                    for need in needs_of(job):
                        if need != "carry":
                            self.assertIn(f"needs.{need}.result == 'success'", cond)

    def test_superseded_pull_request_runs_are_cancelled(self) -> None:
        wf_dir = REPO / ".github" / "workflows"
        osv = yaml.safe_load((wf_dir / "osv-scanner.yml").read_text(encoding="utf-8"))
        self.assertEqual(osv["concurrency"]["cancel-in-progress"], "${{ github.event_name == 'pull_request' }}")
        self.assertIn("github.event.pull_request.number", osv["concurrency"]["group"])
        trigger = yaml.safe_load((wf_dir / "cla-trigger.yml").read_text(encoding="utf-8"))
        conc = trigger["jobs"]["trigger"]["concurrency"]
        self.assertIs(conc["cancel-in-progress"], True)
        self.assertIn("github.event.pull_request.number", conc["group"])
        # The CLA check ignores a superseded trigger run, never a skipped-only filter.
        cla = yaml.safe_load((wf_dir / "cla.yml").read_text(encoding="utf-8"))
        self.assertIn("github.event.workflow_run.conclusion != 'cancelled'", cla["jobs"]["cla"]["if"])
        upload = yaml.safe_load((wf_dir / "coverage-upload.yml").read_text(encoding="utf-8"))
        conc = upload["jobs"]["upload"]["concurrency"]
        self.assertEqual(conc["cancel-in-progress"], "${{ github.event.workflow_run.event == 'pull_request' }}")
        self.assertIn("github.event.workflow_run.id", conc["group"])


    # Jobs that never run on a pull request, or hold a runner only briefly.
    UNSLOTTED_CI_JOBS = {
        "plan",
        "macos",
        "windows-cluster",
        "test-os",
        "test-os-build",
        "test-os-shared",
        "merge-queue-fail-fast",
        "ci-gate",
    }
    def test_pull_request_macos_jobs_share_one_runner(self) -> None:
        """Dependency bumps, published or not, take turns on one Mac; the merge queue never waits for them."""
        wf = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
        for job in ("macos", "test-os-build", "test-os-shared"):
            with self.subTest(job=job):
                conc = wf["jobs"][job]["concurrency"]
                self.assertEqual(conc["queue"], "max")
                self.assertNotIn("cancel-in-progress", conc)
                pull, other = conc["group"].split(" && 'ci-pr-macos' || ")
                self.assertEqual(pull, "${{ (github.event_name == 'pull_request' || inputs.private-head)")
                self.assertIn(f"-{job}", other)
                self.assertIn("github.run_id, github.run_attempt", other)
                if "strategy" in wf["jobs"][job]:
                    self.assertIn("strategy.job-index", other)

    # Pull request jobs may always hold at most this many runners at once, so
    # the merge queue keeps the rest of the organization's runners.
    PR_SLOT_BUDGET = 36
    # The organization's concurrent hosted runners (GitHub Team).
    RUNNER_CAP = 60

    @staticmethod
    def _lanes() -> object:
        spec = importlib.util.spec_from_file_location("ci_lanes", SCRIPTS / "ci_lanes.py")
        assert spec and spec.loader
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

    def test_pull_request_ci_jobs_wait_in_lanes(self) -> None:
        """Heavy pull request CI jobs wait in the lane the plan picked, never in a group of their own."""
        lanes = self._lanes()
        wf = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
        laned = set()
        for job, body in wf["jobs"].items():
            if job in self.UNSLOTTED_CI_JOBS:
                continue
            laned.add(job)
            with self.subTest(job=job):
                key = f"fromJSON(needs.plan.outputs.lanes || '{{}}')[format('{job}-{{0}}', strategy.job-index)]"
                conc = body.get("concurrency")
                self.assertIsInstance(conc, dict, "pull request job without a lane")
                # `queue: max` keeps up to 100 waiting jobs; the default keeps one
                # and cancels the rest. It can't be combined with cancel-in-progress.
                self.assertEqual(conc.get("queue"), "max")
                self.assertNotIn("cancel-in-progress", conc)
                group = conc["group"]
                # A missing lane falls back to lane 0, never to an unthrottled group.
                self.assertTrue(
                    group.startswith(f"${{{{ github.event_name == 'pull_request' && ({key}.group || 'ci-pr-lane-0') || "),
                    group,
                )
                # Every other event gets a group of its own, so it never waits.
                self.assertIn("github.run_id", group)
                self.assertIn("github.run_attempt", group)
                # The lane shows in the job name, which is how other plans count it.
                self.assertTrue(body["name"].endswith(f"${{{{ {key}.label }}}}"), body["name"])
                # The plan knows how many legs the job has on a pull request.
                matrix = body.get("strategy", {}).get("matrix", {})
                if job in lanes.MATRIX_OUTPUTS:
                    legs = [v for k, v in matrix.items() if k not in ("include", "exclude")]
                    self.assertEqual(legs, [f"${{{{ fromJSON(needs.plan.outputs.{lanes.MATRIX_OUTPUTS[job]}) }}}}"], job)
                elif job in lanes.FIXED_LEGS:
                    legs = [v for k, v in matrix.items() if k not in ("include", "exclude")]
                    self.assertEqual(len(legs), 1, job)
                    self.assertEqual(len(legs[0]), lanes.FIXED_LEGS[job], job)
                elif job == "release":
                    self.assertIn("github.event_name == 'pull_request' && !inputs.private-head && '[\"thin\"]'", matrix["lto"])
                else:
                    self.assertEqual(matrix, {}, job)
        self.assertEqual(laned, set(lanes.LANE_JOBS))
        plan = wf["jobs"]["plan"]
        self.assertEqual(plan["outputs"]["lanes"], "${{ steps.lanes.outputs.lanes || '{}' }}")
        self.assertEqual(plan["permissions"], {"contents": "read", "actions": "read"})
        step = next(s for s in plan["steps"] if s.get("id") == "lanes")
        self.assertIn("scripts/ci_lanes.py", step["run"])
        self.assertEqual(step["if"], "github.event_name == 'pull_request' && !inputs.private-head")

    def test_codeql_leaves_out_only_its_own_diagnostics(self) -> None:
        """The Rust analysis skips CodeQL's five checks of itself and no security query."""
        workflow = yaml.safe_load((REPO / ".github" / "workflows" / "codeql.yml").read_text(encoding="utf-8"))
        job = workflow["jobs"]["analyze"]
        counts = ("ast", "cfg", "data-flow", "ssa", "type-inference")
        self.assertEqual(
            yaml.safe_load(job["env"]["RUST_CONFIG"]),
            {"query-filters": [{"exclude": {"id": [f"rust/diagnostics/{kind}-consistency-counts" for kind in counts]}}]},
        )
        init = next(step for step in job["steps"] if "codeql-action/init@" in step.get("uses", ""))
        self.assertEqual(init["with"]["config"], "${{ matrix.language == 'rust' && env.RUST_CONFIG || '' }}")
        self.assertNotIn("config-file", init["with"])
        self.assertNotIn("queries", init["with"])

    def test_other_pull_request_jobs_take_turns_in_slots(self) -> None:
        """CodeQL and ClusterFuzzLite wait in slots of their own; with the base lanes they fit the budget."""
        lanes = self._lanes()
        wf_dir = REPO / ".github" / "workflows"
        slots: set[str] = set()
        for name, extra in (("codeql.yml", {"languages"}), ("cflite-pr.yml", {"carry"})):
            wf = yaml.safe_load((wf_dir / name).read_text(encoding="utf-8"))
            for job, body in wf["jobs"].items():
                if job in extra:
                    continue
                with self.subTest(workflow=name, job=job):
                    conc = body.get("concurrency")
                    self.assertIsInstance(conc, dict, "pull request job without a slot")
                    self.assertEqual(conc.get("queue"), "max")
                    self.assertNotIn("cancel-in-progress", conc)
                    group = conc["group"]
                    self.assertTrue(group.startswith("${{ github.event_name == 'pull_request' && "), group)
                    self.assertIn("github.run_id", group)
                    self.assertIn("github.run_attempt", group)
                    # The first job picks the slot; when it couldn't, the
                    # job waits in its pool's first one.
                    chooser = "carry" if name == "cflite-pr.yml" else "languages"
                    leg = "matrix.sanitizer" if name == "cflite-pr.yml" else "matrix.language"
                    picked = f"fromJSON(needs.{chooser}.outputs.slots || '{{}}')[{leg}]"
                    self.assertIn(f"{picked}.group || ", group)
                    self.assertTrue(body["name"].endswith(f"${{{{ {picked}.label }}}}"), body["name"])
                    self.assertEqual(wf["jobs"][chooser]["outputs"]["slots"], "${{ steps.slots.outputs.slots || '{}' }}")
                    self.assertEqual(wf["jobs"][chooser]["permissions"], {"contents": "read", "actions": "read"})
                    step = next(s for s in wf["jobs"][chooser]["steps"] if s.get("id") == "slots")
                    self.assertIn(f"--slots {name}", step["run"])
                    for pool in lanes.SLOT_WORKFLOWS[name].values():
                        prefix, size = lanes.SLOT_POOLS[pool]
                        self.assertIn(f"'{prefix}0'", group)
                        slots.update(f"{prefix}{n}" for n in range(size))
        # Base lanes plus these slots are what pull requests may always hold;
        # lent lanes take them to every runner, and only while the queue is idle.
        self.assertEqual(lanes.BASE_LANES + len(slots), self.PR_SLOT_BUDGET, sorted(slots))
        self.assertEqual(lanes.ALL_LANES + len(slots), self.RUNNER_CAP, sorted(slots))


class OsvRemediationWorkflowTest(unittest.TestCase):
    """`osv-remediate.yml` never rebuilds a remediation PR that is already open."""

    def setUp(self) -> None:
        path = REPO / ".github" / "workflows" / "osv-remediate.yml"
        self.jobs = yaml.safe_load(path.read_text(encoding="utf-8"))["jobs"]

    def test_open_pull_request_stops_the_run(self) -> None:
        self.assertEqual(self.jobs["alerts"]["needs"], "pending")
        self.assertEqual(self.jobs["alerts"]["if"], "needs.pending.outputs.open == 'false'")
        self.assertEqual(self.jobs["bump"]["needs"], "alerts")
        self.assertNotIn("if", self.jobs["bump"])
        # The branch `pending` looks for is the one `publish` creates.
        find = next(s["run"] for s in self.jobs["pending"]["steps"] if s.get("id") == "find")
        cpr = next(s for s in self.jobs["publish"]["steps"] if s.get("id") == "cpr")
        self.assertIn(f"&base={cpr['with']['base']}&", find)
        # Same-repository branch only; a fork PR from a same-named branch never counts.
        self.assertIn(f"&head=$GITHUB_REPOSITORY_OWNER:{cpr['with']['branch']}\"", find)
        self.assertIn('select(.head.repo.full_name == \\"$GITHUB_REPOSITORY\\")', find)
        self.assertEqual(self.jobs["pending"]["permissions"], {"pull-requests": "read"})

    def test_publish_commits_every_lockfile_the_script_updates(self) -> None:
        spec = importlib.util.spec_from_file_location("osv_remediate", REPO / "scripts" / "osv-remediate.py")
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        # dataclasses resolves annotations through sys.modules.
        with mock.patch.dict(sys.modules, {"osv_remediate": module}):
            spec.loader.exec_module(module)
        cpr = next(s for s in self.jobs["publish"]["steps"] if s.get("id") == "cpr")
        paths = set(cpr["with"]["add-paths"].split())
        self.assertEqual(paths, {f"*{name}" for name in module.LOCKFILE_ECOSYSTEMS})

    def test_unpublished_bump_saves_no_uv_cache(self) -> None:
        setup = [s for s in self.jobs["bump"]["steps"] if str(s.get("uses", "")).startswith("astral-sh/setup-uv@")]
        self.assertEqual(len(setup), 1)
        self.assertIs(setup[0]["with"]["enable-cache"], False)

    def test_publish_needs_a_verified_bump(self) -> None:
        self.assertEqual(
            self.jobs["publish"]["if"],
            "needs.bump.outputs.changed == 'true' && needs.verify.result == 'success'",
        )


class DependabotAutoMergeTest(unittest.TestCase):
    """`dependabot-auto-merge.yml` arms every Dependabot PR, whatever its commit message holds."""

    def setUp(self) -> None:
        path = REPO / ".github" / "workflows" / "dependabot-auto-merge.yml"
        self.job = yaml.safe_load(path.read_text(encoding="utf-8"))["jobs"]["enable-auto-merge"]

    def test_only_dependabots_own_pushes_are_armed(self) -> None:
        self.assertIn("github.actor == 'dependabot[bot]'", self.job["if"])
        self.assertIn("github.event.pull_request.user.login == 'dependabot[bot]'", self.job["if"])

    def test_no_step_depends_on_the_commit_metadata(self) -> None:
        # GitHub truncates a long commit message, and the metadata is at its end.
        uses = [s["uses"].split("@")[0] for s in self.job["steps"] if "uses" in s]
        self.assertEqual(uses, ["actions/create-github-app-token"])

    def test_a_bundle_commit_does_not_stop_arming(self) -> None:
        # The notifier bundle's push skips this job, so the run for
        # Dependabot's own push must arm the PR even when the head has moved.
        step = self.job["steps"][-1]
        self.assertEqual(step["if"], "steps.hold.outputs.held != 'true'")
        self.assertIn('commit_id="$HEAD_SHA"', step["run"])
        self.assertIn("--auto --squash", step["run"])
        self.assertNotIn("--match-head-commit", step["run"])


class DependabotNotifierBundleTest(unittest.TestCase):
    """`dependabot-notifier-bundle.yml` keeps package code away from the App token."""

    GUEST = "crates/bookclerk-plugins/optional/notifier-email"

    def setUp(self) -> None:
        path = REPO / ".github" / "workflows" / "dependabot-notifier-bundle.yml"
        self.workflow = yaml.safe_load(path.read_text(encoding="utf-8"))
        self.jobs = self.workflow["jobs"]

    def test_only_dependabot_starts_a_rebuild(self) -> None:
        condition = self.jobs["build"]["if"]
        self.assertIn("github.actor == 'dependabot[bot]'", condition)
        self.assertIn("github.event.pull_request.user.login == 'dependabot[bot]'", condition)
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", condition)
        self.assertEqual(self.jobs["push"]["needs"], "build")
        self.assertEqual(self.jobs["push"]["if"], "needs.build.outputs.changed == 'true'")

    def test_package_code_runs_without_secrets_or_write_access(self) -> None:
        build = self.jobs["build"]
        self.assertEqual(self.workflow["permissions"], {})
        self.assertEqual(build["permissions"], {"contents": "read"})
        self.assertNotIn("secrets.", yaml.safe_dump(build))
        self.assertNotIn("secrets.", yaml.safe_dump(self.workflow.get("env", {})))
        checkout = next(s for s in build["steps"] if s.get("uses", "").startswith("actions/checkout@"))
        self.assertIs(checkout["with"]["persist-credentials"], False)

    def test_the_job_with_the_token_never_checks_out_or_builds(self) -> None:
        push = self.jobs["push"]
        self.assertEqual(push["permissions"], {})
        for step in push["steps"]:
            self.assertNotIn("actions/checkout@", step.get("uses", ""))
            self.assertNotRegex(step.get("run", ""), r"\b(npm|node|npx)\b")
        commit = push["steps"][-1]["run"]
        self.assertIn("expectedHeadOid: $head", commit)
        self.assertIn("[dependabot skip]", commit)

    def test_paths_are_the_guests(self) -> None:
        # PyYAML reads the `on` key as True.
        paths = self.workflow[True]["pull_request"]["paths"]
        self.assertEqual(paths, [f"{self.GUEST}/package.json", f"{self.GUEST}/package-lock.json"])
        self.assertEqual(self.workflow["env"]["GUEST"], self.GUEST)
        committed = [f"{self.GUEST}/{name}" for name in ("modules/index.js", "third-party-licenses.json")]
        for path in [*paths, *committed]:
            self.assertTrue((REPO / path).is_file(), path)

    def test_the_bundle_and_its_license_list_are_committed(self) -> None:
        commit = self.jobs["push"]["steps"][-1]["run"]
        upload = next(s for s in self.jobs["build"]["steps"] if s.get("uses", "").startswith("actions/upload-artifact@"))
        for name in ("modules/index.js", "third-party-licenses.json"):
            self.assertIn(f"${{{{ env.GUEST }}}}/{name}", upload["with"]["path"].split("\n"))
            self.assertIn(f'"$BUNDLE/{name}"', commit)
            self.assertIn(f'"/{name}"', commit)

    def test_actions_are_pinned(self) -> None:
        for name, job in self.jobs.items():
            for step in job["steps"]:
                if "uses" in step:
                    self.assertRegex(step["uses"], r"@[0-9a-f]{40}$", name)


# --- Postgres-gated Rust tests vs the executor's `postgres` steps ----------
#
# Postgres tests skip (or are `#[ignore]`d) without BOOKCLERK_TEST_POSTGRES_URL,
# so ordinary `cargo test` passes whether or not they work. Only the
# `postgres` check runs them, through name filters in ci_plan.execute
# POSTGRES_STEPS. A test those filters miss never runs anywhere.

PG_ENV = "BOOKCLERK_TEST_POSTGRES_URL"
TEST_ATTR = re.compile(r"#\[(?:tokio::)?test(?:\([^\]]*\))?\]")
IGNORE_ATTR = re.compile(r'#\[ignore(?:\s*=\s*"((?:[^"\\]|\\.)*)")?\]')
PG_IGNORE_HINT = re.compile(r'#\[ignore\s*=\s*"[^"]*postgres', re.I)
FN_DECL = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\b")
CALL = re.compile(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*(?:::<[^>]*>)?\s*\(")
# Cargo options that take a value (the value is not a test-name filter).
CARGO_VALUE_FLAGS = {
    "-p", "--package", "--test", "--bin", "--example", "--bench", "--features",
    "-F", "--target", "--profile", "-j", "--jobs", "--manifest-path", "--exclude",
}


RUST_TOKEN = re.compile(r"""//|/\*|\bb?r(#*)"|"|'""")
RUST_CHAR = re.compile(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'])'")
RUST_BLOCK_COMMENT = re.compile(r"/\*|\*/")
RUST_STRING_END = re.compile(r'\\.|"', re.S)


def _mask_rust(text: str) -> str:
    """``text`` with comments and string/char literal bodies blanked.

    Offsets are preserved so matches in the masked copy index the original.
    """
    parts: list[str] = []
    i, n = 0, len(text)

    def keep(a: int, b: int) -> None:
        parts.append(text[a:b])

    def blank(a: int, b: int) -> None:
        parts.append(re.sub(r"[^\n]", " ", text[a:b]))

    while i < n:
        m = RUST_TOKEN.search(text, i)
        if m is None:
            keep(i, n)
            break
        keep(i, m.start())
        tok, start = m.group(0), m.start()
        if tok == "//":
            end = text.find("\n", start)
            end = n if end < 0 else end
            blank(start, end)
        elif tok == "/*":
            depth, end = 1, m.end()
            while depth and (c := RUST_BLOCK_COMMENT.search(text, end)):
                depth += 1 if c.group(0) == "/*" else -1
                end = c.end()
            end = end if not depth else n
            blank(start, end)
        elif tok.endswith('"') and tok != '"':  # raw string r#"…"#
            close = '"' + m.group(1)
            end = text.find(close, m.end())
            end = n if end < 0 else end + len(close)
            keep(start, m.end())
            blank(m.end(), max(m.end(), end - len(close)))
            keep(max(m.end(), end - len(close)), end)
        elif tok == '"':
            end = m.end()
            while (c := RUST_STRING_END.search(text, end)) and c.group(0) != '"':
                end = c.end()
            end = c.end() if c else n
            keep(start, start + 1)
            blank(start + 1, end - 1)
            keep(end - 1, end)
        elif ch := RUST_CHAR.match(text, start):
            end = ch.end()
            keep(start, start + 1)
            blank(start + 1, end - 1)
            keep(end - 1, end)
        else:  # lifetime or label
            end = start + 1
            keep(start, end)
        i = end
    return "".join(parts)


@functools.cache
def _manifest_package(directory: Path) -> str | None:
    manifest = directory / "Cargo.toml"
    if not manifest.is_file():
        return None
    return tomllib.loads(manifest.read_text(encoding="utf-8")).get("package", {}).get("name")


def _package_of(path: Path) -> tuple[str, Path] | None:
    """Name and directory of the Cargo package that owns ``path``."""
    for parent in path.parents:
        if (parent / "Cargo.toml").is_file():
            name = _manifest_package(parent)
            return (name, parent) if name else None
        if parent == REPO:
            return None
    return None


def _target_of(path: Path, package_dir: Path) -> str:
    """``lib``, ``test:<stem>``, or ``other`` for a source file of a package."""
    rel = path.relative_to(package_dir).parts
    if rel[0] == "src":
        return "other" if rel[1:2] in (("main.rs",), ("bin",)) else "lib"
    if rel[0] == "tests" and len(rel) == 2:
        return f"test:{Path(rel[1]).stem}"
    # A multi-file target: `tests/<name>/main.rs` and every module beside it.
    if rel[0] == "tests" and len(rel) >= 3 and (package_dir / "tests" / rel[1] / "main.rs").is_file():
        return f"test:{rel[1]}"
    return "other"


SIGNATURE_END = re.compile(r"[()\[\]{;]")
BRACE = re.compile(r"[{}]")


def _rust_fns(text: str) -> list[dict]:
    """Every ``fn`` with a body: name, test/ignore attributes, env use, calls."""
    masked = _mask_rust(text)
    newlines = [m.start() for m in re.finditer("\n", text)]
    fns = []
    for m in FN_DECL.finditer(masked):
        depth, body_start = 0, None
        for tok in SIGNATURE_END.finditer(masked, m.end()):
            ch = tok.group(0)
            if ch in "([":
                depth += 1
            elif ch in ")]":
                depth -= 1
            elif depth == 0:
                body_start = tok.start() if ch == "{" else None
                break
        if body_start is None:
            continue
        depth, body_end = 0, len(masked)
        for tok in BRACE.finditer(masked, body_start):
            depth += 1 if tok.group(0) == "{" else -1
            if depth == 0:
                body_end = tok.end()
                break
        head_start = max(masked.rfind(t, 0, m.start()) for t in "{};") + 1
        ignore = IGNORE_ATTR.search(text, head_start, m.start())
        fns.append(
            {
                "name": m.group(1),
                "line": bisect.bisect_left(newlines, m.start()) + 1,
                "test": bool(TEST_ATTR.search(masked, head_start, m.start())),
                "ignored": ignore is not None,
                "reason": (ignore.group(1) or "") if ignore else "",
                "env": PG_ENV in text[body_start:body_end],
                "calls": set(CALL.findall(masked, body_start, body_end)),
            }
        )
    return fns


def postgres_gated_tests(root: Path = REPO, files: dict[Path, str] | None = None) -> list[dict]:
    """Tests that need ``BOOKCLERK_TEST_POSTGRES_URL`` to actually run.

    A test is gated when its ``#[ignore]`` reason names Postgres, or its body
    reads the variable or (transitively, within its package) calls a helper
    that does.
    """
    if files is None:
        files = {}
        for top in ("crates", "examples"):
            for dirpath, dirnames, filenames in os.walk(root / top):
                dirnames[:] = sorted(
                    d for d in dirnames if d not in ("target", "node_modules") and not d.startswith(".")
                )
                for f in sorted(filenames):
                    if f.endswith(".rs"):
                        p = Path(dirpath) / f
                        files[p] = p.read_text(encoding="utf-8", errors="replace")
    sources: dict[tuple[str, Path], list[tuple[Path, str]]] = {}
    for path, text in files.items():
        found = _package_of(path)
        if found is not None:
            sources.setdefault(found, []).append((path, text))
    gated = []
    for (pkg, pkg_dir), pkg_files in sources.items():
        # Neither the variable nor a Postgres ignore reason anywhere: nothing gated.
        if not any(PG_ENV in text or PG_IGNORE_HINT.search(text) for _, text in pkg_files):
            continue
        fns = []
        for path, text in pkg_files:
            target, rel = _target_of(path, pkg_dir), path.relative_to(root)
            for fn in _rust_fns(text):
                fn.update(package=pkg, target=target, path=rel)
                fns.append(fn)
        helpers = {f["name"] for f in fns if not f["test"] and f["env"]}
        while True:
            more = {f["name"] for f in fns if not f["test"] and f["calls"] & helpers} - helpers
            if not more:
                break
            helpers |= more
        for f in fns:
            if f["test"] and (
                "postgres" in f["reason"].lower() or f["env"] or f["calls"] & helpers
            ):
                gated.append(f)
    return gated


def parse_cargo_test(argv: list[str]) -> dict:
    """Package, targets, filters and ignore mode of one ``cargo test`` argv."""
    assert argv[:2] == ["cargo", "test"], argv
    args = argv[2:]
    sep = args.index("--") if "--" in args else len(args)
    cargo, harness = args[:sep], args[sep + 1 :]
    step = {"package": None, "targets": [], "filters": [], "ignored": "skip", "exact": False}
    i = 0
    while i < len(cargo):
        a = cargo[i]
        if a in ("-p", "--package"):
            step["package"] = cargo[i + 1]
        elif a == "--lib":
            step["targets"].append("lib")
        elif a == "--test":
            step["targets"].append(f"test:{cargo[i + 1]}")
        if a in CARGO_VALUE_FLAGS:
            i += 2
            continue
        if not a.startswith("-"):
            step["filters"].append(a)
        i += 1
    i = 0
    while i < len(harness):
        a = harness[i]
        if a == "--ignored":
            step["ignored"] = "only"
        elif a == "--include-ignored":
            step["ignored"] = "include"
        elif a == "--exact":
            step["exact"] = True
        elif a == "--skip":
            i += 1
        elif not a.startswith("-"):
            step["filters"].append(a)
        i += 1
    return step


def step_selects(step: dict, test: dict) -> bool:
    """True when ``step`` runs ``test``, judged by the function name only.

    libtest filters match the full ``module::path::name``; requiring the
    filter to match the function name keeps a module rename from silently
    dropping a test.
    """
    if step["package"] != test["package"]:
        return False
    if step["targets"] and test["target"] not in step["targets"]:
        return False
    if step["ignored"] == "only" and not test["ignored"]:
        return False
    if step["ignored"] == "skip" and test["ignored"]:
        return False
    name = test["name"]
    if not step["filters"]:
        return True
    if step["exact"]:
        return any(f == name or f.endswith("::" + name) for f in step["filters"])
    return any(f in name for f in step["filters"])


class SupersededPushRunsTest(unittest.TestCase):
    """Runs that only the newest push needs end early instead of being cancelled.

    GitHub shows a commit as failed when a run on it was cancelled, so a
    burst of merges would leave red marks on main with nothing wrong.
    """

    WORKFLOWS = ("docs-publish.yml", "visual-recheck.yml", "site-deploy.yml")

    def _load(self, name: str) -> dict:
        return yaml.safe_load((REPO / ".github" / "workflows" / name).read_text(encoding="utf-8"))

    def test_runs_wait_their_turn(self) -> None:
        for name in self.WORKFLOWS:
            with self.subTest(workflow=name):
                conc = self._load(name)["concurrency"]
                # The default queue keeps one waiting run and cancels the rest.
                self.assertEqual(conc.get("queue"), "max")
                self.assertNotIn("cancel-in-progress", conc)

    def test_docs_build_only_for_the_newest_commit(self) -> None:
        jobs = self._load("docs-publish.yml")["jobs"]
        self.assertEqual(jobs["build"]["needs"], "current")
        self.assertEqual(jobs["build"]["if"], "needs.current.outputs.build == 'true'")
        self.assertEqual(jobs["publish"]["needs"], "build")
        self.assertNotIn("secrets.", str(jobs["current"]))

    def test_the_site_is_not_deployed_for_docs_that_were_not_published(self) -> None:
        jobs = self._load("site-deploy.yml")["jobs"]
        self.assertEqual(jobs["deploy"]["needs"], "published")
        self.assertEqual(jobs["deploy"]["if"], "needs.published.outputs.deploy == 'true'")
        self.assertNotIn("secrets.", str(jobs["published"]))
        # The check finds the docs run's publish job by its name.
        publish = self._load("docs-publish.yml")["jobs"]["publish"]
        self.assertIn(f'.name == "{publish["name"]}"', jobs["published"]["steps"][0]["run"])
        self.assertIn("Publish", [step.get("name") for step in publish["steps"]])

    def test_a_docs_run_overtaken_during_its_build_deploys_nothing(self) -> None:
        """The deploy gate, run on what GitHub answers for each way a docs run can end."""
        script = self._load("site-deploy.yml")["jobs"]["published"]["steps"][0]["run"]
        name = self._load("docs-publish.yml")["jobs"]["publish"]["name"]

        def job(conclusion: str, publish_step: str | None) -> str:
            steps = [{"name": "Set up job", "conclusion": "success"}]
            if publish_step:
                steps.append({"name": "Publish", "conclusion": publish_step})
            other = {"name": "build Markdown docs", "conclusion": "success", "steps": []}
            return json.dumps({"jobs": [other, {"name": name, "conclusion": conclusion, "steps": steps}]})

        cases = [
            ("published", "workflow_run", job("success", "success"), "true"),
            ("overtaken before its build", "workflow_run", job("skipped", None), "false"),
            ("overtaken during its build", "workflow_run", job("success", "skipped"), "false"),
            ("unreadable", "workflow_run", None, "true"),
            ("a release", "release", None, "true"),
            ("a manual run", "workflow_dispatch", None, "true"),
        ]
        for what, event, answer, deploy in cases:
            with self.subTest(what), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                # Stands in for `gh api <path> --jq <filter>`.
                gh = root / "gh"
                gh.write_text('#!/bin/sh\n[ -f "$ANSWER" ] || exit 1\nexec jq -r "$4" "$ANSWER"\n', encoding="utf-8")
                gh.chmod(0o755)
                if answer is not None:
                    (root / "answer.json").write_text(answer, encoding="utf-8")
                env = {
                    "PATH": f"{root}:{os.environ['PATH']}",
                    "ANSWER": str(root / "answer.json"),
                    "EVENT": event,
                    "REPO": "o/r",
                    "RUN": "1",
                    "GITHUB_OUTPUT": str(root / "output"),
                    "GITHUB_STEP_SUMMARY": str(root / "summary"),
                }
                subprocess.run(["bash", "-c", script], env=env, check=True, capture_output=True)
                self.assertEqual((root / "output").read_text(encoding="utf-8"), f"deploy={deploy}\n")


class VisualRecheckWorkflowTests(unittest.TestCase):
    """`visual-recheck.yml` runs CI's visual check and keeps pull request code unprivileged."""

    @classmethod
    def setUpClass(cls) -> None:
        wf_dir = REPO / ".github" / "workflows"
        cls.ci = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]["ui-visual"]
        cls.recheck = yaml.safe_load((wf_dir / "visual-recheck.yml").read_text(encoding="utf-8"))
        cls.baselines = yaml.safe_load((wf_dir / "visual-baselines.yml").read_text(encoding="utf-8"))

    @staticmethod
    def _shape(steps: list[dict]) -> list[tuple]:
        """Each step's name or action and command, without the inputs that name artifacts or refs."""
        return [(s.get("name"), (s.get("uses") or "").split("@")[0], s.get("run"), s.get("env")) for s in steps]

    def test_visual_job_mirrors_ci(self) -> None:
        visual = self.recheck["jobs"]["visual"]
        # CI's OSV remediation step only applies to a called remediation run.
        ci_steps = [s for s in self.ci["steps"] if s.get("uses") != PRIVATE_HEAD_ACTION]
        # The recheck's own first step ends the job early once main has moved.
        tip, *visual_steps = visual["steps"]
        self.assertEqual(tip["id"], "tip")
        self.assertEqual(self._shape(visual_steps), self._shape(ci_steps))
        self.assertEqual(visual["container"], self.ci["container"])
        self.assertEqual(visual["timeout-minutes"], self.ci["timeout-minutes"])
        for step, ci_step in zip(visual_steps, ci_steps):
            self.assertEqual(step.get("uses"), ci_step.get("uses"), step.get("name"))

    def test_pull_request_code_runs_without_secrets_or_write_access(self) -> None:
        jobs = self.recheck["jobs"]
        self.assertEqual(self.recheck["permissions"], {})
        for name in ("plan", "visual"):
            with self.subTest(job=name):
                self.assertEqual(jobs[name]["permissions"], {"contents": "read"})
                self.assertNotIn("secrets.", str(jobs[name]))
                checkout = next(s for s in jobs[name]["steps"] if "actions/checkout" in s.get("uses", ""))
                self.assertEqual(checkout["with"]["ref"], "${{ matrix.target.merge }}")
                self.assertIs(checkout["with"]["persist-credentials"], False)
        # Targets come from main's code, uploaded before any pull request code runs.
        targets = jobs["targets"]
        checkout = next(s for s in targets["steps"] if "actions/checkout" in s.get("uses", ""))
        self.assertNotIn("ref", checkout["with"])
        self.assertEqual(jobs["plan"]["needs"], "targets")
        self.assertEqual(jobs["visual"]["needs"], ["targets", "plan"])
        upload = next(s for s in targets["steps"] if "upload-artifact" in s.get("uses", ""))
        self.assertEqual(upload["with"]["name"], "recheck-targets")

    def test_a_superseded_recheck_ends_early(self) -> None:
        """Every step after a tip check waits for it, and a run that stops there counts no targets."""
        for name in ("targets", "visual"):
            first, *rest = self.recheck["jobs"][name]["steps"]
            self.assertEqual(first["id"], "tip")
            for step in rest:
                with self.subTest(job=name, step=step.get("name") or step.get("uses")):
                    self.assertIn("steps.tip.outputs.current == 'true'", step["if"])
        targets = self.recheck["jobs"]["targets"]
        self.assertEqual(targets["outputs"]["count"], "${{ steps.pick.outputs.count || '0' }}")

    def test_bot_proposes_only_for_rechecks_of_the_default_branch(self) -> None:
        on = self.baselines.get("on", self.baselines.get(True))
        self.assertIn(self.recheck["name"], on["workflow_run"]["workflows"])
        job = self.baselines["jobs"]["propose-recheck"]
        self.assertIn("github.event.workflow_run.path == '.github/workflows/visual-recheck.yml'", job["if"])
        self.assertIn("github.event.workflow_run.head_branch == github.event.repository.default_branch", job["if"])
        checkout = job["steps"][0]
        self.assertEqual(checkout["with"]["ref"], "${{ github.event.repository.default_branch }}")
        # The CI proposal job still only takes pull request runs.
        self.assertIn("github.event.workflow_run.event == 'pull_request'", self.baselines["jobs"]["propose"]["if"])


class DiagnosticsReportKeyTests(unittest.TestCase):
    """The collector's report key must never reach a Bookclerk build.

    Releases bake only the collector URL. ``REPORT_API_KEY`` (Worker) /
    ``DIAGNOSTICS_REPORT_API_KEY`` (Actions) authorizes reading and triaging
    every report, so no crate may name it and no build step may receive it.
    """

    KEY_NAMES = ("REPORT_API_KEY", "DIAGNOSTICS_REPORT_API_KEY")

    # Everything a Bookclerk build or package draws on.
    BUILD_ROOTS = ("crates", "ui", "packages", "examples")
    SOURCE_SUFFIXES = {".rs", ".toml", ".ts", ".tsx", ".js", ".mjs", ".json", ".py", ".capnp"}
    SKIP_DIRS = {"node_modules", "dist", "target"}

    def test_no_build_source_names_the_report_key(self) -> None:
        for root in self.BUILD_ROOTS:
            for path in (REPO / root).rglob("*"):
                if path.suffix not in self.SOURCE_SUFFIXES or self.SKIP_DIRS & set(path.parts):
                    continue
                text = path.read_text(encoding="utf-8", errors="replace")
                for name in self.KEY_NAMES:
                    self.assertNotIn(name, text, f"{path} names {name}")

    def test_only_diagnostics_workflows_receive_the_report_key(self) -> None:
        allowed = {"diagnostics-collector-deploy.yml", "diagnostics-ingest.yml"}
        workflows = REPO / ".github" / "workflows"
        for path in [*workflows.glob("*.yml"), *workflows.glob("*.yaml")]:
            text = path.read_text(encoding="utf-8")
            # Either would hand every secret, this key included, onward.
            # Expression functions are case-insensitive and YAML reads a
            # quoted "inherit" as the same value.
            self.assertNotRegex(text, r"(?m)^\s*secrets\s*:\s*[\"']?inherit\b", path.name)
            self.assertNotRegex(text, r"(?i)tojson\(\s*secrets\s*\)", path.name)
            if path.name not in allowed:
                self.assertNotIn("DIAGNOSTICS_REPORT_API_KEY", text, path.name)


class DiagnosticsDashboardSecretTests(unittest.TestCase):
    """The dashboard's GitHub App credentials stay in the collector deploy.

    The Worker receives a client secret and private key for member sign-in;
    no Bookclerk build may name them, only the collector deploy may hand
    them on, and they are never the automation App's, whose key can write to
    the repository.
    """

    WORKER_NAMES = ("GITHUB_APP_CLIENT_SECRET", "GITHUB_APP_PRIVATE_KEY")

    def test_no_build_source_names_the_dashboard_secrets(self) -> None:
        keys = DiagnosticsReportKeyTests
        for root in keys.BUILD_ROOTS:
            for path in (REPO / root).rglob("*"):
                if path.suffix not in keys.SOURCE_SUFFIXES or keys.SKIP_DIRS & set(path.parts):
                    continue
                text = path.read_text(encoding="utf-8", errors="replace")
                for name in self.WORKER_NAMES:
                    self.assertNotIn(name, text, f"{path} names {name}")

    def test_only_the_collector_deploy_receives_the_dashboard_app(self) -> None:
        workflows = REPO / ".github" / "workflows"
        for path in [*workflows.glob("*.yml"), *workflows.glob("*.yaml")]:
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("AUTOMATION_APP_CLIENT_SECRET", text, path.name)
            if path.name == "diagnostics-collector-deploy.yml":
                continue
            for name in (*self.WORKER_NAMES, "DASHBOARD_APP_"):
                self.assertNotIn(name, text, path.name)


class DiscordBotSecretTests(unittest.TestCase):
    """The Discord application's credentials stay in the bot's deploy.

    Discord's developer terms forbid embedding them in an open source
    project, and count the application's id and public key among them.
    """

    DEPLOY = REPO / ".github" / "workflows" / "discord-deploy.yml"

    def test_only_the_bot_deploy_receives_them(self) -> None:
        workflows = REPO / ".github" / "workflows"
        for path in [*workflows.glob("*.yml"), *workflows.glob("*.yaml")]:
            if path != self.DEPLOY:
                self.assertNotIn("DISCORD_BOT_", path.read_text(encoding="utf-8"), path.name)

    def test_the_deploy_takes_them_from_secrets_and_prints_none(self) -> None:
        text = self.DEPLOY.read_text(encoding="utf-8")
        secrets = {
            name: f"${{{{ secrets.{name} }}}}"
            for name in ("DISCORD_BOT_ID", "DISCORD_BOT_KEY", "DISCORD_BOT_TOKEN")
        }
        given = 0
        for step in yaml.safe_load(text)["jobs"]["deploy"]["steps"]:
            env = {k: v for k, v in step.get("env", {}).items() if "DISCORD" in f"{k}{v}"}
            if env:
                self.assertEqual(env, secrets, step.get("name"))
                given += 1
            for value in (step.get("run", ""), str(step.get("with", {}))):
                self.assertNotRegex(value, r"\b(secrets|vars)(\.|\[\W*)DISCORD_", step.get("name"))
        # The settings check, the application check, the deploy and the setup.
        self.assertEqual(given, 4)

    def test_the_optional_books_key_only_reaches_the_worker_upload(self) -> None:
        """Keep public price lookups separate from Discord credentials and the replay."""
        jobs = yaml.safe_load(self.DEPLOY.read_text(encoding="utf-8"))["jobs"]
        steps = [
            (job, step) for job, config in jobs.items()
            for step in config["steps"] if "GOOGLE_BOOKS_KEY" in str(step)
        ]
        self.assertEqual(len(steps), 1)
        job, step = steps[0]
        self.assertEqual((job, step["id"]), ("deploy", "deploy"))
        self.assertEqual(step["env"]["GOOGLE_BOOKS_KEY"], "${{ secrets.GOOGLE_BOOKS_KEY }}")
        self.assertIn(
            "${{ secrets.GOOGLE_BOOKS_KEY && 'GOOGLE_BOOKS_KEY' || '' }}",
            step["with"]["secrets"].splitlines(),
        )

    def test_the_worker_configuration_names_no_value(self) -> None:
        config = tomllib.loads((REPO / "tools/discord/wrangler.toml").read_text(encoding="utf-8"))
        self.assertNotIn("vars", config)


class CiTrustTests(unittest.TestCase):
    """What a job may touch follows from what it runs.

    A run on main can write the cache every later run restores, and a job
    that names the automation App's key has it in memory from its first
    step. So writing the cache is a listed exception
    (docs/contributing/ci.md#who-may-write-the-cache), and the App key is
    only given to jobs that run this repository's own scripts
    (docs/contributing/automation.md#where-the-app-key-may-be-used).
    """

    # Jobs that keep GitHub's default, which writes on main: they build what
    # main holds and nothing they make is published or signed.
    DEFAULT_CACHE = frozenset({
        ("codeql.yml", "analyze"),
        ("docs-publish.yml", "build"),
        ("model-packs.yml", "build"),
    })
    DEFAULT_CACHE_WORKFLOWS = frozenset({"ci.yml", "mutation.yml"})
    # Scheduled on main, and runs only apt.
    WRITES_CACHE = frozenset({("images-publish.yml", "desktop-debs")})
    # Third-party actions next to the App key: all pinned, none installs a tool.
    APP_ACTIONS = frozenset({
        "actions/checkout",
        "actions/create-github-app-token",
        "actions/download-artifact",
        "actions/github-script",
        "actions/upload-artifact",
        "peter-evans/create-pull-request",
        "./.github/actions/api-drift-report",
        "./.github/actions/osv-remediation-head",
    })
    # Commands that fetch or run other people's code.
    INSTALLERS = re.compile(
        r"(?<![\w./-])(?:npm|npx|node|corepack|yarn|pnpm|pip3?|pipx|uvx?|venv|cargo|rustup|docker|podman"
        r"|apt|apt-get|brew|make|wrangler|wget)(?=\s+[\w.-])|\bcurl\b[^\n]*\|"
    )
    # Expressions whose value is a commit id, a number or a fixed word, so
    # pasting it into a script can't change the script.
    SAFE_EXPRESSIONS = frozenset({
        "github.event_name", "github.sha", "github.run_id", "github.repository", "runner.os", "runner.arch",
        "inputs.private-head",
        "github.event.pull_request.head.sha", "github.event.pull_request.base.sha",
        "github.event.merge_group.base_sha",
        "steps.shas.outputs.base", "steps.shas.outputs.head",
    })

    @classmethod
    def setUpClass(cls) -> None:
        cls.workflows = {
            path.name: yaml.safe_load(path.read_text(encoding="utf-8"))
            for path in sorted((REPO / ".github" / "workflows").glob("*.y*ml"))
        }
        cls.actions = {
            str(path.parent.relative_to(REPO)): yaml.safe_load(path.read_text(encoding="utf-8"))
            for root in (".github/actions", ".clusterfuzzlite/actions")
            for path in sorted((REPO / root).glob("*/action.yml"))
        }

    def each_job(self) -> list[tuple[str, str, dict]]:
        return [(name, job, body) for name, wf in self.workflows.items() for job, body in wf["jobs"].items()]

    def each_script(self) -> list[tuple[str, str]]:
        jobs = [(f"{name} {job}", body) for name, job, body in self.each_job()]
        jobs += [(name, action["runs"]) for name, action in self.actions.items()]
        return [(where, step["run"]) for where, body in jobs for step in body.get("steps", []) if "run" in step]

    def test_writing_the_cache_is_a_listed_exception(self) -> None:
        seen = set()
        for name, job, body in self.each_job():
            mode = body.get("cache-mode", self.workflows[name].get("cache-mode"))
            with self.subTest(workflow=name, job=job):
                if name in self.DEFAULT_CACHE_WORKFLOWS or (name, job) in self.DEFAULT_CACHE:
                    self.assertIn(mode, (None, "none"))
                    seen.add((name, job))
                elif (name, job) in self.WRITES_CACHE:
                    self.assertEqual(mode, "write")
                    seen.add((name, job))
                else:
                    self.assertIn(mode, ("none", "read"))
        self.assertLessEqual(self.DEFAULT_CACHE | self.WRITES_CACHE, seen)

    def test_a_job_that_publishes_or_signs_restores_no_cache(self) -> None:
        """A cache can hold a file for any path, so it decides what the job runs."""
        for name, job, body in self.each_job():
            if name == "ci.yml":
                continue
            granted = body.get("permissions", self.workflows[name].get("permissions")) or {}
            self.assertIsInstance(granted, dict, f"{name} {job}")
            writes = {scope for scope, level in granted.items() if level == "write"}
            if (name, job) == ("osv-remediate.yml", "verify"):
                writes.discard("actions")  # ci.yml's fail-fast cancels the run.
            if (name, job) == ("codeql.yml", "analyze"):
                writes.discard("security-events")  # Uploads its own findings.
            text = yaml.safe_dump({k: v for k, v in body.items() if k != "secrets"})
            secrets = set(re.findall(r"secrets\.(\w+)", text)) - {"GITHUB_TOKEN"}
            if writes or secrets:
                with self.subTest(workflow=name, job=job, writes=sorted(writes), secrets=sorted(secrets)):
                    self.assertEqual(body.get("cache-mode", self.workflows[name].get("cache-mode")), "none")

    def test_a_job_without_a_cache_does_not_ask_for_one(self) -> None:
        """GitHub refuses the request with a warning on every run."""
        for name, job, body in self.each_job():
            if body.get("cache-mode", self.workflows[name].get("cache-mode")) != "none":
                continue
            for step in body.get("steps", []):
                uses = str(step.get("uses", "")).split("@")[0]
                with self.subTest(workflow=name, job=job, uses=uses):
                    self.assertNotRegex(uses, r"^actions/cache|/cargo-cache|/install-capnproto$")
                    if uses == APT_DEBS_ACTION:
                        self.assertEqual(step["with"].get("cache"), "false")

    def test_the_app_key_sits_next_to_our_own_scripts_only(self) -> None:
        found = 0
        for name, job, body in self.each_job():
            if "AUTOMATION_APP_" not in yaml.safe_dump(body):
                continue
            found += 1
            with self.subTest(workflow=name, job=job):
                self.assertNotIn("container", body)
                self.assertNotIn("services", body)
                for step in body["steps"]:
                    uses = str(step.get("uses", "")).split("@")[0]
                    if uses:
                        self.assertIn(uses, self.APP_ACTIONS)
                    if uses == "actions/checkout":
                        self.assertNotIn("pull_request", str(step["with"].get("ref", "")))
                    for line in step.get("run", "").splitlines():
                        if not line.lstrip().startswith("#"):
                            self.assertNotRegex(line, self.INSTALLERS)
        self.assertGreater(found, 10)
        for action in ("api-drift-report", "osv-remediation-head"):
            for step in self.actions[f".github/actions/{action}"]["runs"]["steps"]:
                if "uses" in step:
                    self.assertIn(step["uses"].split("@")[0], self.APP_ACTIONS)
                self.assertNotRegex(step.get("run", ""), self.INSTALLERS)

    def test_the_installer_pattern_sees_installers(self) -> None:
        for line in ("npm ci", "  npx wrangler deploy", "python3 -m venv x", '"$V/bin/pip" install y; uv lock', "curl -s x | sh"):
            self.assertRegex(line, self.INSTALLERS)
        for line in ("python3 scripts/tool_versions.py npm-dirs x", "curl -fsS -X DELETE \\", "echo no-npm"):
            self.assertNotRegex(line, self.INSTALLERS)

    def test_scripts_take_values_from_the_environment(self) -> None:
        """Text pasted into a script by an expression is run as part of it."""
        for where, run in self.each_script():
            for expression in re.findall(r"\$\{\{\s*(.*?)\s*\}\}", run, re.DOTALL):
                self.assertIn(expression, self.SAFE_EXPRESSIONS, where)

    def test_no_checkout_leaves_its_token_behind(self) -> None:
        for name, job, body in self.each_job():
            for step in body.get("steps", []):
                if str(step.get("uses", "")).startswith("actions/checkout@"):
                    self.assertIs((step.get("with") or {}).get("persist-credentials"), False, f"{name} {job}")


class ScriptTestAnnotationTests(unittest.TestCase):
    """CI script tests run with workflow commands stopped.

    The scripts under ``scripts/tests`` print ``::error::`` and ``::notice::``
    lines while they exercise failure paths. Without ``::stop-commands::`` the
    runner turns that test output into annotations on the run, which then
    lists failures that never happened.
    """

    STOP = re.compile(r'echo "::stop-commands::\$(\w+)"')

    def test_every_step_running_script_tests_stops_workflow_commands(self) -> None:
        found = 0
        for path in sorted((REPO / ".github" / "workflows").glob("*.yml")):
            wf = yaml.safe_load(path.read_text(encoding="utf-8"))
            for job_name, job in (wf.get("jobs") or {}).items():
                for step in job.get("steps", []):
                    run = step.get("run", "")
                    lines = run.splitlines()
                    tests = [i for i, line in enumerate(lines) if re.search(r"scripts/tests/test_\w+\.py", line)]
                    if not tests:
                        continue
                    found += 1
                    with self.subTest(workflow=path.name, job=job_name, step=step.get("name")):
                        stops = [(i, m.group(1)) for i, line in enumerate(lines) if (m := self.STOP.search(line))]
                        self.assertEqual(len(stops), 1, "one ::stop-commands:: before the tests")
                        stop_at, var = stops[0]
                        self.assertLess(stop_at, tests[0], "commands stop before the first test")
                        self.assertIn(f"{var}=", "\n".join(lines[:stop_at]), "a fresh token, set before use")
                        resume = [i for i, line in enumerate(lines) if line.strip() == f'echo "::${var}::"']
                        self.assertEqual(len(resume), 1, "commands resume once")
                        self.assertGreater(resume[0], tests[-1], "commands resume after the last test")
        self.assertGreater(found, 0)


class AppTokenInputTests(unittest.TestCase):
    """App token steps pass only inputs the pinned action declares.

    The runner annotates a run with "Unexpected input(s)" for any ``with:``
    key an action does not declare. The token action reads every
    ``INPUT_PERMISSION-*`` variable, so a permission it does not declare
    goes in through ``env:`` instead.
    """

    TOKEN_ACTION = "actions/create-github-app-token@"
    # Permissions the pinned action has no input for.
    UNDECLARED = {"repository-advisories"}

    def test_undeclared_permissions_go_through_env(self) -> None:
        found = 0
        for path in sorted((REPO / ".github" / "workflows").glob("*.yml")):
            wf = yaml.safe_load(path.read_text(encoding="utf-8"))
            for job_name, job in (wf.get("jobs") or {}).items():
                for step in job.get("steps", []):
                    inputs = [k for k in (step.get("env") or {}) if k.startswith("INPUT_")]
                    if not str(step.get("uses", "")).startswith(self.TOKEN_ACTION):
                        with self.subTest(workflow=path.name, job=job_name, step=step.get("name")):
                            self.assertEqual(inputs, [], "INPUT_* variables only on the token action")
                        continue
                    with self.subTest(workflow=path.name, job=job_name, step=step.get("name")):
                        for key in step.get("with") or {}:
                            if key.startswith("permission-"):
                                self.assertNotIn(key.removeprefix("permission-"), self.UNDECLARED)
                        for key in inputs:
                            found += 1
                            self.assertTrue(key.startswith("INPUT_PERMISSION-"), key)
                            name = key.removeprefix("INPUT_PERMISSION-").lower()
                            self.assertIn(name, self.UNDECLARED, "a declared permission belongs in with:")
        self.assertGreater(found, 0)


class AttestStorageRecordTests(unittest.TestCase):
    """Registry attestations create no storage record.

    The storage-record API refused every image and model pack with "no
    artifacts found", and the attest action turned that into two warnings
    per job. Nothing reads the records, so the steps opt out.
    """

    def test_registry_attestations_skip_storage_records(self) -> None:
        found = 0
        for path in sorted((REPO / ".github" / "workflows").glob("*.yml")):
            wf = yaml.safe_load(path.read_text(encoding="utf-8"))
            for job_name, job in (wf.get("jobs") or {}).items():
                for step in job.get("steps", []):
                    if not str(step.get("uses", "")).startswith("actions/attest@"):
                        continue
                    args = step.get("with") or {}
                    if args.get("push-to-registry") is not True:
                        continue
                    found += 1
                    with self.subTest(workflow=path.name, job=job_name):
                        self.assertIs(args.get("create-storage-record"), False)
        self.assertGreater(found, 0)


class PostgresTestSelectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        from ci_plan.execute import POSTGRES_STEPS

        cls.steps = {key: parse_cargo_test(argv) for key, (_, argv) in POSTGRES_STEPS.items()}
        cls.gated = postgres_gated_tests()

    def test_every_postgres_gated_test_runs_in_the_postgres_check(self) -> None:
        missed = [
            f"{t['path']}:{t['line']} {t['name']} ({t['package']}, "
            f"{'ignored' if t['ignored'] else 'env-gated'})"
            for t in self.gated
            if not any(step_selects(s, t) for s in self.steps.values())
        ]
        self.assertEqual(
            missed,
            [],
            "Postgres-gated tests no POSTGRES_STEPS filter selects (they never run in CI); "
            "prefix them `postgres_` or add a step in scripts/ci_plan/execute.py",
        )

    def test_every_postgres_step_selects_a_gated_test(self) -> None:
        for key, step in self.steps.items():
            with self.subTest(step=key):
                self.assertTrue(
                    any(step_selects(step, t) for t in self.gated),
                    f"postgres step `{key}` selects no Postgres-gated test (stale name filter?)",
                )

    def test_scan_sees_ignored_and_env_gated_tests(self) -> None:
        ignored = [t for t in self.gated if t["ignored"]]
        env_gated = [t for t in self.gated if not t["ignored"]]
        self.assertGreater(len(ignored), 50, "scanner lost the #[ignore]d Postgres tests")
        self.assertTrue(
            any(t["name"].startswith("postgres_totp") for t in env_gated),
            "scanner lost the env-gated (non-ignored) Postgres tests",
        )

    def test_scan_flags_a_test_the_filters_miss(self) -> None:
        pkg = REPO / "crates" / "bookclerk-library"
        src = r'''
fn pg_url() -> Option<String> { std::env::var("BOOKCLERK_TEST_POSTGRES_URL").ok() }
fn pg_db() -> Option<String> { pg_url() }
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn apply_is_idempotent_on_postgres() { let s = "}"; let _ = s; }
#[tokio::test]
async fn env_gated_helper_user() { if pg_db().is_none() { return; } }
#[test]
fn sqlite_only() { let c = '{'; let _ = c; }
'''
        gated = postgres_gated_tests(REPO, {pkg / "src" / "fake.rs": src})
        self.assertEqual(
            sorted((t["name"], t["ignored"], t["target"]) for t in gated),
            [("apply_is_idempotent_on_postgres", True, "lib"), ("env_gated_helper_user", False, "lib")],
        )
        selected = {t["name"] for t in gated if any(step_selects(s, t) for s in self.steps.values())}
        self.assertEqual(selected, set())


if __name__ == "__main__":
    unittest.main()
