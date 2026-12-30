#!/usr/bin/env python3
"""Fuzz-crash triage: stack parsing, classification, routing and filing (offline)."""

from __future__ import annotations

import fnmatch
import http.server
import importlib.util
import json
import random
import re
import subprocess
import sys
import tempfile
import threading
import types
import contextlib
import io
import os
import unittest
import urllib.error
from unittest import mock
from pathlib import Path
from types import ModuleType
from typing import Any, ClassVar

import tomllib

import yaml

ROOT = Path(__file__).resolve().parents[2]
# The two ClusterFuzzLite run actions: outside .github/, where Dependabot
# can bump the run image their Dockerfiles pin.
CFLITE_ACTIONS = ROOT / ".clusterfuzzlite" / "actions"
FIXTURES = Path(__file__).resolve().parent / "fuzz_crash_fixtures"
# findings.json files, named `ok__<case>` or `bad__<case>`.
FINDINGS_CORPUS = Path(__file__).resolve().parent / "fuzz_findings_corpus"


def _load() -> ModuleType:
    path = ROOT / "scripts" / "fuzz-crash-triage.py"
    spec = importlib.util.spec_from_file_location("fuzz_crash_triage", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules["fuzz_crash_triage"] = module
    spec.loader.exec_module(module)
    return module


triage = _load()
sys.path.insert(0, str(ROOT / "scripts"))
import fuzz_shard  # noqa: E402

# A real libFuzzer + AddressSanitizer report of a Rust panic raised from a
# fuzz target (an oracle failure), recorded from the run-fuzzers image.
ORACLE_PANIC = (FIXTURES / "oracle_panic.txt").read_text(encoding="utf-8")
# The same report with the panic moved into a workspace crate.
HOST_PANIC = ORACLE_PANIC.replace(
    "sample_target::parse /src/bookclerk/fuzz/fuzz_targets/sample_target.rs:7:17",
    "bookclerk_workerd::granted_http::parse_head::h0123456789abcdef "
    "/src/bookclerk/crates/bookclerk-workerd/src/granted_http.rs:120:9",
).replace(
    "panicked at fuzz_targets/sample_target.rs:7:17",
    "panicked at /src/bookclerk/crates/bookclerk-workerd/src/granted_http.rs:120:9",
)
# A real AddressSanitizer heap-buffer-overflow report.
HEAP_OVERFLOW = (FIXTURES / "heap_overflow.txt").read_text(encoding="utf-8")


def _boundaries() -> dict[str, Any]:
    return triage.load_boundaries(ROOT / "fuzz" / "boundaries.toml")


def _finding(**overrides: Any) -> Any:
    base = {
        "target": "granted_http",
        "sanitizer": "address",
        "kind": "panic",
        "signature": "a" * 64,
        "oracle": False,
        "summary": "panic at crates/x.rs:1:1: boom",
        "panic_location": "crates/x.rs:1:1",
        "frames": ["bookclerk_workerd::granted_http::parse_head @ crates/bookclerk-workerd/src/granted_http.rs:120:9"],
        "reproducer": "a.bin",
        "reproducer_size": 4,
        "minimized": True,
        "top_function": "bookclerk_workerd::granted_http::parse_head",
    }
    base.update(overrides)
    return triage.Finding(**base)


class ParseFindingsTests(unittest.TestCase):
    """The job with the App key checks what the fuzzing job wrote."""

    SIG = "ab" * 32

    def item(self, **changes: Any) -> dict[str, Any]:
        base = json.loads(json.dumps(triage.asdict(_finding())))
        return {**base, "signature": self.SIG, "reproducer": f"{self.SIG}.bin", **changes}

    def test_what_reproduce_writes_is_read(self) -> None:
        found = triage.parse_findings(json.dumps([self.item()]).encode())
        self.assertEqual([f.signature for f in found], [self.SIG])
        self.assertEqual(triage.parse_findings(b"[]"), [])

    # The oracle's own reading of the format, written out from the docs of
    # `Finding` rather than taken from the class: field -> (type, required).
    FORMAT: ClassVar[dict[str, tuple[type, bool]]] = {
        "target": (str, True),
        "sanitizer": (str, True),
        "kind": (str, True),
        "signature": (str, True),
        "oracle": (bool, True),
        "summary": (str, True),
        "panic_location": (str, True),
        "frames": (list, True),
        "reproducer": (str, True),
        "reproducer_size": (int, True),
        "minimized": (bool, True),
        "top_function": (str, False),
        "duplicates": (int, False),
    }
    HEX = frozenset("0123456789abcdef")
    NAME = frozenset("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")

    def oracle(self, raw: bytes) -> list[dict[str, Any]] | None:
        """The findings ``raw`` holds, or ``None`` when it must be refused."""
        try:
            items = json.loads(raw)
        except (ValueError, RecursionError):
            return None
        if type(items) is not list:
            return None
        for item in items:
            if type(item) is not dict or any(key not in self.FORMAT for key in item):
                return None
            for name, (kind, required) in self.FORMAT.items():
                if name not in item:
                    if required:
                        return None
                elif type(item[name]) is not kind:
                    return None
            if any(type(frame) is not str for frame in item["frames"]):
                return None
            signature, target = item["signature"], item["target"]
            if len(signature) != 64 or set(signature) - self.HEX:
                return None
            if not 1 <= len(target) <= 100 or set(target) - self.NAME:
                return None
            if item["reproducer"] != signature + ".bin":
                return None
        return [{"top_function": "", "duplicates": 0, **item} for item in items]

    def read(self, raw: bytes) -> list[dict[str, Any]] | None:
        """What ``parse_findings`` makes of ``raw``; any other error escapes."""
        try:
            return [triage.asdict(finding) for finding in triage.parse_findings(raw)]
        except ValueError:
            return None

    def test_corpus(self) -> None:
        names = set()
        for path in sorted(FINDINGS_CORPUS.iterdir()):
            raw = path.read_bytes()
            names.add(path.name.split("__")[0])
            with self.subTest(path.name):
                self.assertEqual(self.read(raw) is not None, path.name.startswith("ok__"))
                self.assertEqual(self.read(raw), self.oracle(raw))
        self.assertEqual(names, {"ok", "bad"})
        self.assertIsNone(self.read(b"[" * 200_000))

    def test_mutations_against_an_oracle(self) -> None:
        rng = random.Random(20261225)
        seeds = [path.read_bytes() for path in sorted(FINDINGS_CORPUS.iterdir())]
        documents = [json.loads(raw) for raw in seeds if self.oracle(raw)]
        values: list[Any] = [
            None, True, 0, -1, 1.5, "", "x", "../x", "a\n", "\u0661", [], ["f"], [1], {},
            self.SIG, self.SIG + ".bin", "0" * 64, "0" * 64 + ".bin", "\uff10" * 64, "t" * 100, "t" * 101,
        ]
        accepted = refused = 0
        for turn in range(20_000):
            if turn % 2:
                items = json.loads(json.dumps(rng.choice(documents)))
                for _ in range(rng.randrange(1, 4)):
                    item = rng.choice(items)
                    name = rng.choice([*self.FORMAT, "extra"])
                    if rng.random() < 0.2:
                        item.pop(name, None)
                    elif rng.random() < 0.3:
                        # A consistent pair, so more than the seeds is accepted.
                        item["signature"] = "".join(rng.choices("0123456789abcdef", k=64))
                        item["reproducer"] = item["signature"] + ".bin"
                    else:
                        item[name] = rng.choice(values)
                raw = json.dumps(items).encode()
            else:
                data = bytearray(rng.choice(seeds))
                for _ in range(rng.randrange(1, 4)):
                    at = rng.randrange(len(data) + 1)
                    data[at : at + rng.randrange(3)] = bytes(rng.choices(b'{}[]",:\\0a.\xff\n', k=rng.randrange(3)))
                raw = bytes(data)
            expected = self.oracle(raw)
            self.assertEqual(self.read(raw), expected, raw)
            accepted += expected is not None
            refused += expected is None
        self.assertGreater(accepted, 1_000)
        self.assertGreater(refused, 1_000)


class ClassifyTest(unittest.TestCase):
    def test_panic_in_fuzz_target_is_an_oracle_failure(self) -> None:
        report = triage.classify(ORACLE_PANIC)
        self.assertEqual(report.kind, "panic")
        self.assertEqual(report.panic_location, "fuzz_targets/sample_target.rs:7:17")
        self.assertIn("index out of bounds", report.summary)
        self.assertTrue(triage.is_oracle_failure(report))
        top = triage.code_frames(report.frames)[0]
        self.assertEqual(top.function, "sample_target::parse")
        self.assertEqual(top.location, "fuzz/fuzz_targets/sample_target.rs:7:17")

    def test_panic_in_crate_is_a_product_bug(self) -> None:
        report = triage.classify(HOST_PANIC)
        self.assertEqual(report.kind, "panic")
        self.assertFalse(triage.is_oracle_failure(report))
        top = triage.code_frames(report.frames)[0]
        # Hash suffix stripped, path made repository-relative.
        self.assertEqual(top.function, "bookclerk_workerd::granted_http::parse_head")
        self.assertEqual(top.location, "crates/bookclerk-workerd/src/granted_http.rs:120:9")

    def test_heap_overflow(self) -> None:
        report = triage.classify(HEAP_OVERFLOW)
        self.assertEqual(report.kind, "asan:heap-buffer-overflow")
        self.assertFalse(triage.is_oracle_failure(report))
        self.assertEqual(triage.code_frames(report.frames)[0].function, "sample_target::read_past")
        self.assertTrue(report.summary.startswith("AddressSanitizer: heap-buffer-overflow"))

    def test_libfuzzer_verdicts(self) -> None:
        self.assertEqual(triage.classify("==1== ERROR: libFuzzer: out-of-memory (used: 3000Mb)").kind, "oom")
        self.assertEqual(triage.classify("==1== ERROR: libFuzzer: timeout after 25 seconds").kind, "timeout")
        self.assertEqual(triage.classify("==1== ERROR: libFuzzer: deadly signal").kind, "signal")
        self.assertEqual(triage.classify("==1==ERROR: LeakSanitizer: detected memory leaks").kind, "leak")
        self.assertEqual(
            triage.classify(
                "==1==ERROR: LeakSanitizer: detected memory leaks\n"
                "SUMMARY: AddressSanitizer: 4 byte(s) leaked in 1 allocation(s).\n"
            ).kind,
            "leak",
        )
        self.assertEqual(
            triage.classify("==1==ERROR: AddressSanitizer: stack-overflow on address 0x1").kind,
            "stack-overflow",
        )
        self.assertEqual(triage.classify("==1==ERROR: AddressSanitizer: ABRT on unknown address").kind, "signal")
        self.assertEqual(triage.classify("something else").kind, "unknown")

    def test_allocation_failures_are_denial_of_service(self) -> None:
        too_big = (
            "==1==ERROR: AddressSanitizer: requested allocation size 0xffffffff exceeds maximum\n"
            "SUMMARY: AddressSanitizer: allocation-size-too-big in malloc\n"
        )
        self.assertEqual(triage.classify(too_big).kind, "asan:allocation-size-too-big")
        oom = (
            "==1==ERROR: AddressSanitizer: out of memory: allocator is trying to allocate 0x1 bytes\n"
            "SUMMARY: AddressSanitizer: out-of-memory\n"
        )
        self.assertEqual(triage.classify(oom).kind, "oom")
        rust_alloc = (
            "memory allocation of 18446744073709551615 bytes failed\n"
            "==1==ERROR: AddressSanitizer: ABRT on unknown address 0x1\n"
            "SUMMARY: AddressSanitizer: ABRT (/lib/x86_64-linux-gnu/libc.so.6+0x4300b) in raise\n"
        )
        self.assertEqual(triage.classify(rust_alloc).kind, "oom")
        double_free = (
            "==1==ERROR: AddressSanitizer: attempting double-free on 0x1\n"
            "SUMMARY: AddressSanitizer: double-free in free\n"
        )
        self.assertEqual(triage.classify(double_free).kind, "asan:double-free")

    def test_generated_code_under_fuzz_target_dir_is_not_an_oracle(self) -> None:
        generated = HOST_PANIC.replace(
            "/src/bookclerk/crates/bookclerk-workerd/src/granted_http.rs:120:9",
            "/src/bookclerk/fuzz/target/x86_64-unknown-linux-gnu/release/build/"
            "bookclerk-plugin-abi-0123/out/plugin_capnp.rs:120:9",
        )
        self.assertFalse(triage.is_oracle_failure(triage.classify(generated)))

    def test_unsymbolized_frames_do_not_shape_signatures(self) -> None:
        a = "    #0 0x5 (/out/t+0x1234) (BuildId: abc)\n    #1 0x6 (/out/t+0x5678)\n"
        b = "    #0 0x9 (/out/t+0x4321) (BuildId: abd)\n    #1 0xa (/out/t+0x8765)\n"
        ra, rb = (
            triage.classify("ERROR: libFuzzer: deadly signal\n" + a),
            triage.classify("ERROR: libFuzzer: deadly signal\n" + b),
        )
        self.assertEqual(triage.code_frames(ra.frames), [])
        self.assertEqual(triage.signature("t", ra, b"x"), triage.signature("t", rb, b"x"))


class SignatureTest(unittest.TestCase):
    def test_ignores_addresses_lines_and_plumbing(self) -> None:
        moved = HOST_PANIC.replace("granted_http.rs:120:9", "granted_http.rs:131:13").replace(
            "0x55eb81493150", "0x5600deadbeef"
        )
        a = triage.signature("granted_http", triage.classify(HOST_PANIC), b"x")
        b = triage.signature("granted_http", triage.classify(moved), b"x")
        self.assertEqual(a, b)
        self.assertRegex(a, r"^[0-9a-f]{64}$")

    def test_differs_by_target_kind_and_function(self) -> None:
        report = triage.classify(HOST_PANIC)
        base = triage.signature("granted_http", report, b"x")
        self.assertNotEqual(base, triage.signature("egress_policy", report, b"x"))
        other_kind = triage.CrashReport("oom", report.frames, report.panic_location, "")
        self.assertNotEqual(base, triage.signature("granted_http", other_kind, b"x"))
        renamed = triage.classify(HOST_PANIC.replace("parse_head", "parse_body"))
        self.assertNotEqual(base, triage.signature("granted_http", renamed, b"x"))

    def test_falls_back_to_panic_file(self) -> None:
        report = triage.CrashReport("panic", [], "crates/x/src/a.rs:1:2", "")
        self.assertEqual(
            triage.signature("t", report, b"x"),
            triage.signature("t", triage.CrashReport("panic", [], "crates/x/src/a.rs:9:9", ""), b"x"),
        )

    def test_frameless_crashes_stay_distinct(self) -> None:
        """Without frames or a panic file, the input keeps crashes apart."""
        report = triage.CrashReport("timeout", [], "", "")
        a = triage.signature("t", report, b"one")
        self.assertEqual(a, triage.signature("t", report, b"one"))
        self.assertNotEqual(a, triage.signature("t", report, b"two"))
        framed = triage.classify(HOST_PANIC)
        self.assertEqual(triage.signature("t", framed, b"one"), triage.signature("t", framed, b"two"))


class SeverityTest(unittest.TestCase):
    def test_defaults(self) -> None:
        bounds = _boundaries()
        host = bounds["granted_http"]
        guest = triage.Boundary("t", "c", "d", "host", "guest", host.artifacts)
        self.assertEqual(triage.default_severity("asan:heap-buffer-overflow", host), "high")
        self.assertEqual(triage.default_severity("asan:heap-buffer-overflow", guest), "high")
        self.assertEqual(triage.default_severity("panic", host), "medium")
        self.assertEqual(triage.default_severity("panic", guest), "low")
        self.assertEqual(triage.default_severity("oom", host), "medium")
        self.assertEqual(triage.default_severity("asan:allocation-size-too-big", host), "medium")
        self.assertEqual(triage.default_severity("leak", host), "low")
        self.assertEqual(triage.default_severity("unknown", host), "high")
        self.assertEqual(triage.default_severity("signal", host), "high")
        # A target missing from the map errs towards attention.
        self.assertEqual(triage.default_severity("panic", None), "high")

    def test_cwe(self) -> None:
        self.assertEqual(triage.cwe_for("asan:heap-use-after-free"), "CWE-416")
        self.assertEqual(triage.cwe_for("ubsan:shift-exponent"), "CWE-119")


class BoundariesTest(unittest.TestCase):
    def test_every_fuzz_target_is_mapped(self) -> None:
        fuzz = tomllib.loads((ROOT / "fuzz" / "Cargo.toml").read_text(encoding="utf-8"))
        targets = {b["name"] for b in fuzz.get("bin", [])}
        missing = targets - set(_boundaries())
        self.assertFalse(missing, f"fuzz/boundaries.toml lacks {sorted(missing)}")

    def test_every_documented_target_is_mapped(self) -> None:
        docs = (ROOT / "docs" / "contributing" / "fuzzing.md").read_text(encoding="utf-8")
        section = docs.split("Still to add", 1)[0]
        documented = set(re.findall(r"^\| `([a-z0-9_]+)` \|", section, re.MULTILINE))
        self.assertTrue(documented)
        missing = documented - set(_boundaries())
        self.assertFalse(missing, f"fuzz/boundaries.toml lacks {sorted(missing)}")

    def test_rejects_bad_entries(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "b.toml"
            path.write_text(
                '[artifacts.a]\necosystem = "other"\npackage = "a"\n'
                '[targets.t]\ncrate = "c"\nboundary = "b"\ninput_from = "guest"\n'
                'side = "host"\nartifacts = ["nope"]\n',
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                triage.load_boundaries(path)
            path.write_text(path.read_text(encoding="utf-8").replace('"nope"', '"a"').replace('"host"', '"edge"'))
            with self.assertRaises(ValueError):
                triage.load_boundaries(path)


def _runner_ref(dockerfile: Path) -> str:
    """Return the run-fuzzers image a ClusterFuzzLite action builds from.

    Args:
        dockerfile: The action's Dockerfile.

    Returns:
        The ``name:tag@sha256:<hex>`` reference on its only ``FROM`` line.
    """
    found = re.findall(
        r"^FROM (gcr\.io/oss-fuzz-base/clusterfuzzlite-run-fuzzers:[^@\s]+@sha256:[0-9a-f]{64})$",
        dockerfile.read_text(encoding="utf-8"),
        re.MULTILINE,
    )
    if len(found) != 1:
        raise AssertionError(f"{dockerfile}: expected one pinned FROM line, found {found}")
    return found[0]


class WorkflowTest(unittest.TestCase):
    def test_one_runner_image(self) -> None:
        """Triage reproduces in the image the fuzzers ran in, and pull
        requests fuzz in that image too (both patch the same methods)."""
        refs = set()
        for name in ("run-fuzzers", "private-run"):
            action = (CFLITE_ACTIONS / name / "action.yml").read_text(encoding="utf-8")
            self.assertIn("\n  image: Dockerfile\n", action, name)
            self.assertNotIn("docker://", action, name)
            refs.add(_runner_ref(CFLITE_ACTIONS / name / "Dockerfile"))
        self.assertEqual(len(refs), 1, refs)
        workflow = (ROOT / ".github" / "workflows" / "cflite-batch.yml").read_text(encoding="utf-8")
        self.assertNotIn("clusterfuzzlite-run-fuzzers", workflow)
        self.assertIn(
            "RUNNER_IMAGE=\"$(sed -n 's/^FROM //p' .clusterfuzzlite/actions/private-run/Dockerfile)\"",
            workflow,
        )

    def test_runner_moves_with_the_builder(self) -> None:
        """The runner tracks the builder's tag, Dependabot bumps both in one
        group, and that bump runs the pull-request fuzzing."""
        builder = re.search(
            r"^FROM gcr\.io/oss-fuzz-base/base-builder-rust:([^@\s]+)@sha256:[0-9a-f]{64}$",
            (ROOT / ".clusterfuzzlite" / "Dockerfile").read_text(encoding="utf-8"),
            re.MULTILINE,
        )
        self.assertIsNotNone(builder)
        runner = _runner_ref(CFLITE_ACTIONS / "private-run" / "Dockerfile")
        self.assertEqual(runner.split(":", 1)[1].split("@", 1)[0], builder.group(1))
        config = (ROOT / ".github" / "dependabot.yml").read_text(encoding="utf-8")
        docker = config.split("package-ecosystem: docker", 1)[1].split("package-ecosystem:", 1)[0]
        for directory in ("/.clusterfuzzlite", "/.clusterfuzzlite/actions/run-fuzzers", "/.clusterfuzzlite/actions/private-run"):
            self.assertIn(f'      - "{directory}"\n', docker, directory)
        self.assertIn("base-images:\n        patterns:\n          - \"*\"", docker)
        pr = (ROOT / ".github" / "workflows" / "cflite-pr.yml").read_text(encoding="utf-8")
        self.assertIn('      - ".clusterfuzzlite/**"\n', pr)
        # Every local action the PR run uses starts the run when it changes.
        filters = re.findall(r'^      - "([^"]+)"$', pr.split("workflow_dispatch:", 1)[0], re.MULTILINE)
        for action in set(re.findall(r"uses: \./([^\s]+)", pr)):
            self.assertTrue(
                any(fnmatch.fnmatch(f"{action}/action.yml", pattern) for pattern in filters),
                action,
            )
        # Dependabot refuses a Docker update that changes a file under
        # .github/, so nothing a base-images bump touches may live there.
        for directory in re.findall(r'^      - "(/[^"]*)"$', docker, re.MULTILINE):
            self.assertFalse(directory.startswith("/.github"), directory)

    def test_no_fuzzing_uses_the_unbounded_artifact_lookup(self) -> None:
        """The stock run_fuzzers action can page through every artifact."""
        for name in ("cflite-pr.yml", "cflite-batch.yml"):
            workflow = (ROOT / ".github" / "workflows" / name).read_text(encoding="utf-8")
            self.assertNotIn("actions/run_fuzzers@", workflow, name)
        pr = (ROOT / ".github" / "workflows" / "cflite-pr.yml").read_text(encoding="utf-8")
        self.assertEqual(pr.count("uses: ./.clusterfuzzlite/actions/run-fuzzers"), 1)
        source = (ROOT / "scripts" / "fuzz-crash-triage.py").read_text(encoding="utf-8")
        self.assertIn("cflite_artifacts.install_in_image()", source)

    def test_scheduled_fuzzing_never_uses_the_public_runner(self) -> None:
        """The stock run_fuzzers action logs crashes publicly."""
        workflow = (ROOT / ".github" / "workflows" / "cflite-batch.yml").read_text(encoding="utf-8")
        self.assertNotIn("actions/run_fuzzers@", workflow)
        self.assertEqual(workflow.count("uses: ./.clusterfuzzlite/actions/private-run"), 3)

    def test_scheduled_builds_skip_the_public_build_check(self) -> None:
        """The build check prints each target's output to the job log."""
        workflow = (ROOT / ".github" / "workflows" / "cflite-batch.yml").read_text(encoding="utf-8")
        builds = workflow.count("actions/build_fuzzers@")
        self.assertGreater(builds, 0)
        self.assertEqual(workflow.count("bad-build-check: false"), builds)

    def test_pull_request_builds_are_checked_by_starting_each_target(self) -> None:
        """The stock check disassembles every binary, which took 50 minutes."""
        jobs = yaml.safe_load((ROOT / ".github" / "workflows" / "cflite-pr.yml").read_text(encoding="utf-8"))["jobs"]
        steps = jobs["pr"]["steps"]
        build = next(s for s in steps if "actions/build_fuzzers@" in s.get("uses", ""))
        self.assertIs(build["with"]["bad-build-check"], False)
        self.assertEqual(build["env"]["CFL_EXTRA_FUZZ_TARGETS"], "${{ steps.choose.outputs.targets }}")
        self.assertTrue(any(s.get("uses") == "./.clusterfuzzlite/actions/run-fuzzers" for s in steps))
        action = (CFLITE_ACTIONS / "run-fuzzers" / "action.yml").read_text(encoding="utf-8")
        self.assertIn("scripts/cflite_artifacts.py", action)
        script = (ROOT / ".clusterfuzzlite" / "build.sh").read_text(encoding="utf-8")
        self.assertIn('fuzz_shard.py --manifest Cargo.toml --targets "$CFL_EXTRA_FUZZ_TARGETS"', script)

    def test_every_fuzz_build_frees_disk_first(self) -> None:
        """With every target built, the binaries outgrew the runner's free disk."""
        for name in ("cflite-pr.yml", "cflite-batch.yml"):
            workflow = (ROOT / ".github" / "workflows" / name).read_text(encoding="utf-8")
            steps = workflow.split("\n      - ")
            for index, step in enumerate(steps):
                if "actions/build_fuzzers@" in step:
                    self.assertIn("uses: ./.github/actions/cflite-free-disk", steps[index - 1], name)
        build = (ROOT / ".clusterfuzzlite" / "build.sh").read_text(encoding="utf-8")
        self.assertIn('rm -rf "$CARGO_TARGET_DIR"', build)

    def test_the_app_key_never_meets_a_fuzzer(self) -> None:
        """The job that files builds and runs nothing; the output reaches it sealed."""
        jobs = yaml.safe_load((ROOT / ".github" / "workflows" / "cflite-batch.yml").read_text(encoding="utf-8"))["jobs"]
        holders = {name for name, job in jobs.items() if "AUTOMATION_APP_" in json.dumps(job)}
        self.assertEqual(holders, {"file"})
        text = json.dumps(jobs["file"])
        for tool in ("build_fuzzers", "docker ", "private-run", "reproduce \\"):
            self.assertNotIn(tool, text)
        # Only a kind that is always kept: an empty id would say that nothing
        # reproduced, in a public log.
        hand_over = next(s for s in jobs["triage"]["steps"] if s.get("id") == "seal")
        self.assertIn("--kind fuzz-crashes", hand_over["run"])
        for step in jobs["file"]["steps"][-2:]:
            self.assertIn("github.ref == 'refs/heads/main'", step["if"])

    def test_every_shard_is_fuzzed_triaged_and_pruned(self) -> None:
        """The jobs that split the targets agree on the split, and no shard's crashes are dropped."""
        jobs = yaml.safe_load((ROOT / ".github" / "workflows" / "cflite-batch.yml").read_text(encoding="utf-8"))["jobs"]
        sharded = {name for name, job in jobs.items() if "CFL_EXTRA_FUZZ_SHARD" in json.dumps(job)}
        self.assertEqual(sharded, {"batch", "triage", "prune"})
        shards = jobs["batch"]["strategy"]["matrix"]["shard"]
        count = len(shards)
        self.assertEqual(shards, list(range(1, count + 1)))
        for name in sharded:
            self.assertEqual(jobs[name]["strategy"]["matrix"]["shard"], shards, name)
            self.assertEqual(jobs[name]["env"]["CFL_EXTRA_FUZZ_SHARD"], f"${{{{ matrix.shard }}}}/{count}", name)
            self.assertIn(f"shard ${{{{ matrix.shard }}}}/{count}", jobs[name]["name"])
        for name, output in (("batch", "crashes"), ("triage", "report")):
            self.assertEqual(
                jobs[name]["outputs"],
                {f"{output}-{i}": f"${{{{ matrix.shard == {i} && steps.seal.outputs.id || '' }}}}" for i in shards},
            )
        file_job = jobs["file"]
        for i in shards:
            self.assertIn(f"needs.triage.outputs.report-{i} != ''", file_job["if"])
        read_back = next(step for step in file_job["steps"] if step.get("name") == "Read back the triage output")
        self.assertIn(f"for shard in {' '.join(map(str, shards))}; do", read_back["run"])
        # One shard's failure never keeps another's crashes unsealed or unfiled.
        for step in file_job["steps"][2:]:
            self.assertIn("!cancelled()", step["if"], step["name"])
            self.assertNotIn("needs.triage.result", step["if"], step["name"])
        for name in ("Read back the triage output", "Seal triage output", "File new crashes"):
            run = next(step["run"] for step in file_job["steps"] if step.get("name") == name)
            self.assertIn("|| status=1", run)
            self.assertTrue(run.rstrip().endswith('exit "$status"'), name)
        # Each shard hands crashes over twice and stores one triage report; a
        # second run the same day must fit under the collector's caps too.
        kinds = (ROOT / "tools" / "diagnostics-collector" / "sealed-reports.ts").read_text(encoding="utf-8")
        cap = int(re.search(r'label: "Fuzz crashes.*?dailyUploads: (\d+)', kinds, re.DOTALL).group(1))
        self.assertGreaterEqual(cap, 2 * 2 * count)

    def test_the_build_drops_what_filled_the_disk(self) -> None:
        """Coverage needs no debug info and no second copy of its build tree."""
        build = (ROOT / ".clusterfuzzlite" / "build.sh").read_text(encoding="utf-8")
        coverage = build.split('if [ "$SANITIZER" = coverage ]; then', 1)[1].split("\nelse\n", 1)[0]
        self.assertIn("CARGO_INCREMENTAL=0 cargo build --bins", coverage)
        self.assertIn("-C debuginfo=0", coverage)
        self.assertNotIn("cargo fuzz build", coverage)
        self.assertIn('fuzz_shard.py --manifest Cargo.toml --shard "$CFL_EXTRA_FUZZ_SHARD"', build)

    def test_debug_info_is_compressed(self) -> None:
        """Only zlib: the runner image's symbolizer cannot read zstd."""
        build = (ROOT / ".clusterfuzzlite" / "build.sh").read_text(encoding="utf-8")
        fuzzing = build.split('if [ "$SANITIZER" = coverage ]; then', 1)[1].split("\nelse\n", 1)[1].split("\nfi\n", 1)[0]
        self.assertIn("--compress-debug-sections=zlib", fuzzing)

    def test_coverage_uses_the_compilers_llvm_tools(self) -> None:
        """The runner image's tools can be too old to read the profiles."""
        image = (ROOT / ".clusterfuzzlite" / "Dockerfile").read_text(encoding="utf-8")
        self.assertRegex(image, r"--component \S*\bllvm-tools\b")
        build = (ROOT / ".clusterfuzzlite" / "build.sh").read_text(encoding="utf-8")
        for name in ("bin/llvm-profdata", "bin/llvm-cov", "lib/libLLVM.so.*"):
            self.assertIn(name, build)
        self.assertIn('"$OUT/llvm-tools/bin/"', build)

    def test_coverage_leaves_c_code_unmeasured(self) -> None:
        """The image's clang and the compiler write different profile formats."""
        build = (ROOT / ".clusterfuzzlite" / "build.sh").read_text(encoding="utf-8")
        coverage = build.split('if [ "$SANITIZER" = coverage ]; then', 1)[1].split("\nelse\n", 1)[0]
        strip = re.search(r"  for flag in .*?\n  done\n", coverage, re.DOTALL)
        assert strip is not None
        flags = "-O1 -fprofile-instr-generate -fcoverage-mapping -pthread"
        result = subprocess.run(
            ["bash", "-euc", strip.group(0) + 'printf "%s|%s" "$CFLAGS" "$CXXFLAGS"'],
            env={**os.environ, "CFLAGS": flags, "CXXFLAGS": f"{flags} -stdlib=libc++"},
            capture_output=True,
            check=True,
            text=True,
        )
        c, cxx = result.stdout.split("|")
        self.assertEqual(c.split(), ["-O1", "-pthread"])
        self.assertEqual(cxx.split(), ["-O1", "-pthread", "-stdlib=libc++"])
        self.assertLess(coverage.index("export CFLAGS CXXFLAGS"), coverage.index("cargo build --bins"))

    def test_timeout_inputs_are_kept(self) -> None:
        """ClusterFuzzLite drops timeout inputs unless told to keep them."""
        action = (CFLITE_ACTIONS / "private-run" / "action.yml").read_text(encoding="utf-8")
        self.assertIn('REPORT_TIMEOUTS: "True"', action)


class FuzzShardTest(unittest.TestCase):
    """``scripts/fuzz_shard.py`` on the checked-in manifest, checked with a TOML parser."""

    MANIFEST = (ROOT / "fuzz" / "Cargo.toml").read_text(encoding="utf-8")

    def test_shards_cover_every_target_once(self) -> None:
        whole = tomllib.loads(self.MANIFEST)
        names = sorted(entry["name"] for entry in whole["bin"])
        for count in (1, 2, 3, 7):
            seen: list[str] = []
            sizes = []
            for index in range(1, count + 1):
                keep = fuzz_shard.shard_targets(fuzz_shard.target_names(self.MANIFEST), index, count)
                narrowed = tomllib.loads(fuzz_shard.narrow(self.MANIFEST, set(keep)))
                self.assertEqual(sorted(entry["name"] for entry in narrowed["bin"]), keep)
                self.assertEqual({k: v for k, v in narrowed.items() if k != "bin"}, {k: v for k, v in whole.items() if k != "bin"})
                self.assertTrue(all(entry in whole["bin"] for entry in narrowed["bin"]))
                seen += keep
                sizes.append(len(keep))
            self.assertEqual(sorted(seen), names)
            self.assertLessEqual(max(sizes) - min(sizes), 1)

    def test_bad_shards_change_nothing(self) -> None:
        for text in ("", "0/3", "4/3", "1/33", "1", "1/3/3", "-1/3", " 1/3", "1/3\n", "1/03", "a/b"):
            with self.assertRaises(ValueError, msg=text):
                fuzz_shard.parse_shard(text)
        self.assertEqual(fuzz_shard.parse_shard("2/3"), (2, 3))
        with tempfile.TemporaryDirectory() as tmp:
            manifest = Path(tmp, "Cargo.toml")
            manifest.write_text('[[bin]]\nname = "one"\n', encoding="utf-8")
            with contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(fuzz_shard.main(["--manifest", str(manifest), "--shard", "2/2"]), 2)
            self.assertEqual(manifest.read_text(encoding="utf-8"), '[[bin]]\nname = "one"\n')


    def test_targets_keep_only_what_they_use(self) -> None:
        whole = tomllib.loads(self.MANIFEST)
        narrowed = tomllib.loads(fuzz_shard.narrow_to_targets(self.MANIFEST, ["mp4_parse"], ROOT))
        self.assertEqual([entry["name"] for entry in narrowed["bin"]], ["mp4_parse"])
        self.assertIn("bookclerk-mp4", narrowed["dependencies"])
        self.assertIn("libfuzzer-sys", narrowed["dependencies"])
        self.assertNotIn("datafusion", narrowed["dependencies"])
        for name, spec in narrowed["dependencies"].items():
            self.assertEqual(spec, whole["dependencies"][name])
        rest = ("bin", "dependencies")
        self.assertEqual({k: v for k, v in narrowed.items() if k not in rest}, {k: v for k, v in whole.items() if k not in rest})
        # Together the targets use every dependency, so nothing is dropped.
        names = fuzz_shard.target_names(self.MANIFEST)
        self.assertEqual(tomllib.loads(fuzz_shard.narrow_to_targets(self.MANIFEST, names, ROOT)), whole)
        for bad in ([], ["no_such_target"], ["mp4_parse", "../x"]):
            with self.assertRaises(ValueError):
                fuzz_shard.narrow_to_targets(self.MANIFEST, bad, ROOT)

    def test_a_dependency_table_it_cannot_read_is_refused(self) -> None:
        manifest = '[dependencies]\n"quoted" = "1"\nplain = "1"\n'
        with self.assertRaises(ValueError):
            fuzz_shard.drop_dependencies(manifest, {"plain"})
        self.assertEqual(fuzz_shard.drop_dependencies(manifest, {"quoted", "plain"}), manifest)
        with self.assertRaises(ValueError):
            fuzz_shard.drop_dependencies('[dependencies]\nplain = "1"\n', {"plain", "missing"})


class RouteAndRenderTest(unittest.TestCase):
    def test_oracle_failure_is_a_private_draft(self) -> None:
        finding = _finding(oracle=True, summary="assertion failed: secret")
        report = "https://diagnostics.example.test/sealed/7c1e4a90-2b6f-4d0e-9a51-3f8e2d61b0c4"
        body = triage.render_advisory(finding, _boundaries()["granted_http"], None, "c", "https://run", report, b"x")
        self.assertTrue(body["summary"].startswith("Fuzz oracle failure in "))
        self.assertIn("A test oracle of this fuzz target failed", body["description"])
        self.assertIn(triage.marker(finding.signature), body["description"])
        plain = triage.render_advisory(_finding(), _boundaries()["granted_http"], None, "c", "https://run", report, b"x")
        self.assertNotIn("test oracle", plain["description"])

    def test_meta_names_each_signature_once(self) -> None:
        a, b = "a" * 64, "b" * 64
        self.assertEqual(triage.triage_meta([]), {"actionable": False})
        self.assertEqual(
            triage.triage_meta([{"signature": a}, {"signature": b}, {"signature": a}]),
            {"actionable": True, "signatures": [a, b]},
        )
        many = [{"signature": f"{i:064x}"} for i in range(65)]
        self.assertEqual(triage.triage_meta(many), {"actionable": True})
        with self.assertRaises(ValueError):
            triage.triage_meta([{"signature": "A" * 64}])
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp, "meta.json")
            # A failed reproduce step wrote no findings: the logs are kept,
            # and so is the crashes report with the inputs a retry needs.
            self.assertEqual(triage.main(["meta", "--triage", tmp, "--out", str(out)]), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": True, "retires": False})
            Path(tmp, "findings.json").write_text("[]")
            self.assertEqual(triage.main(["meta", "--triage", tmp, "--out", str(out)]), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": False})
            Path(tmp, "findings.json").write_text(json.dumps([{"signature": a}]))
            self.assertEqual(triage.main(["meta", "--triage", tmp, "--out", str(out)]), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": True, "signatures": [a]})
            # Crash files without a target binary were never tried: keep
            # both reports even when nothing else reproduced.
            Path(tmp, triage.UNEVALUATED).write_text("1\n")
            self.assertEqual(triage.main(["meta", "--triage", tmp, "--out", str(out)]), 0)
            self.assertEqual(
                json.loads(out.read_text()), {"actionable": True, "retires": False, "signatures": [a]}
            )
            Path(tmp, "findings.json").write_text("[]")
            self.assertEqual(triage.main(["meta", "--triage", tmp, "--out", str(out)]), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": True, "retires": False})

    def test_a_shard_left_untried_keeps_the_runs_crashes(self) -> None:
        """Any shard's triage report retires the crashes of the whole run."""
        with tempfile.TemporaryDirectory() as tmp:
            run, out = Path(tmp, "run"), Path(tmp, "meta.json")
            for shard in ("1", "2"):
                (run / shard).mkdir(parents=True)
                (run / shard / "findings.json").write_text("[]")
            argv = ["meta", "--triage", str(run / "1"), "--run", str(run), "--out", str(out)]
            self.assertEqual(triage.main(argv), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": False})
            # The other shard's crashes had no binary, then sent nothing at all.
            (run / "2" / triage.UNEVALUATED).write_text("1\n")
            self.assertEqual(triage.main(argv), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": False, "retires": False})
            for path in (run / "2").iterdir():
                path.unlink()
            self.assertEqual(triage.main(argv), 0)
            self.assertEqual(json.loads(out.read_text()), {"actionable": False, "retires": False})

    def test_a_crash_without_a_binary_is_marked_unevaluated(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            crash = Path(tmp, "artifacts", "gone_target", "address", "crash-1")
            crash.parent.mkdir(parents=True)
            crash.write_bytes(b"x")
            out = Path(tmp, "out")
            build = Path(tmp, "build")
            build.mkdir()
            argv = ["reproduce", "--build-out", str(build), "--artifacts", str(crash.parents[2]), "--out", str(out)]
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(triage.main(argv), 0)
            self.assertEqual(json.loads((out / "findings.json").read_text()), [])
            self.assertEqual((out / triage.UNEVALUATED).read_text(), "1\n")
            self.assertIn("without a binary", (out / "reproduce.log").read_text())

    def test_advisory_report_link_is_volatile(self) -> None:
        a = triage.render_advisory(_finding(), _boundaries()["granted_http"], None, "c", "https://run/1", "https://d/sealed/1", b"x")
        b = triage.render_advisory(_finding(), _boundaries()["granted_http"], None, "c", "https://run/2", "", b"x")
        self.assertIn("sealed triage report: https://d/sealed/1 from https://run/1.", a["description"])
        self.assertIn("not kept (upload failed)", b["description"])
        self.assertEqual(triage.draft_changes({**a, "ghsa_id": "GHSA-x"}, b), {})

    def test_advisory_body(self) -> None:
        bounds = _boundaries()
        finding = _finding(kind="asan:heap-buffer-overflow", target="abi_decode")
        body = triage.render_advisory(
            finding, bounds["abi_decode"], "v1.2.0", "abc123", "https://run", "b", b"\x00\x01"
        )
        self.assertEqual(body["severity"], "high")
        self.assertNotIn("start_private_fork", body)
        self.assertIn("temporary private fork", body["description"])
        self.assertEqual(body["cwe_ids"], ["CWE-122"])
        packages = [v["package"]["name"] for v in body["vulnerabilities"]]
        self.assertEqual(packages, ["bookclerk", "bookclerk-plugin-sdk"])
        self.assertTrue(all(v["vulnerable_version_range"] == "<= v1.2.0" for v in body["vulnerabilities"]))
        self.assertEqual(body["vulnerabilities"][0]["vulnerable_functions"], [finding.top_function])
        self.assertIn("AAE=", body["description"])
        self.assertIn("`abc123`", body["description"])
        self.assertIn(triage.marker(finding.signature), body["description"])
        json.dumps(body)

    def test_large_reproducer_is_not_inlined(self) -> None:
        big = b"A" * (triage.INLINE_REPRODUCER_MAX + 1)
        body = triage.render_advisory(_finding(), _boundaries()["granted_http"], "v1", "c", "u", "b", big)
        self.assertNotIn("QUFB", body["description"])
        self.assertNotIn("temporary private fork", body["description"])

    def test_advisory_before_a_release_proposes_no_range(self) -> None:
        body = triage.render_advisory(_finding(), _boundaries()["granted_http"], None, "c", "u", "b", b"x")
        self.assertTrue(all(v["vulnerable_version_range"] is None for v in body["vulnerabilities"]))
        self.assertIn("no published release", body["description"])
        self.assertNotIn("None", body["description"])


class FakeGitHub:
    """Stands in for `GitHub` with canned listings and recorded writes."""

    def __init__(
        self,
        release: str | None,
        advisories: list[str],
        drafts: list[dict[str, Any]] | None = None,
    ) -> None:
        self.release = release
        self.advisory_bodies = advisories
        self.draft_list = drafts or []
        self.created: list[dict[str, Any]] = []
        self.updated: list[tuple[str, dict[str, Any]]] = []

    def latest_release_tag(self) -> str | None:
        return self.release

    def known_signatures(self) -> set[str]:
        known: set[str] = set()
        for body in self.advisory_bodies:
            known |= triage.extract_signatures(body)
        return known

    def create_advisory(self, body: dict[str, Any]) -> str:
        self.created.append(body)
        return "GHSA-xxxx"

    def drafts(self) -> list[dict[str, Any]]:
        return self.draft_list

    def update_advisory(self, ghsa_id: str, body: dict[str, Any]) -> None:
        self.updated.append((ghsa_id, body))


class FileFindingsTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.inputs = Path(self.tmp.name)
        (self.inputs / "a.bin").write_bytes(b"boom")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def _file(self, gh: FakeGitHub, findings: list[Any]) -> dict[str, int]:
        return triage.file_findings(gh, findings, _boundaries(), self.inputs, "abc", "https://run", "b")

    def test_before_a_release_crashes_still_get_draft_advisories(self) -> None:
        gh = FakeGitHub(None, [])
        counts = self._file(gh, [_finding(), _finding(signature="b" * 64, kind="asan:SEGV")])
        self.assertEqual(counts, {"advisory": 2, "updated": 0, "failed": 0, "known": 0})
        self.assertIsNone(gh.created[0]["vulnerabilities"][0]["vulnerable_version_range"])

    def test_oracle_failures_get_draft_advisories_too(self) -> None:
        gh = FakeGitHub("v1.0.0", [])
        counts = self._file(gh, [_finding(), _finding(signature="b" * 64, oracle=True)])
        self.assertEqual(counts, {"advisory": 2, "updated": 0, "failed": 0, "known": 0})
        self.assertEqual(gh.created[0]["vulnerabilities"][0]["vulnerable_version_range"], "<= v1.0.0")
        self.assertTrue(gh.created[1]["summary"].startswith("Fuzz oracle failure"))

    def test_known_signatures_are_skipped(self) -> None:
        sig = "c" * 64
        # A closed or draft advisory suppresses a new one, oracle or not.
        gh = FakeGitHub(None, [triage.marker(sig)])
        self.assertEqual(self._file(gh, [_finding(signature=sig)])["known"], 1)
        self.assertEqual(self._file(gh, [_finding(signature=sig, oracle=True)])["known"], 1)
        self.assertEqual(gh.created, [])

    def test_same_signature_twice_in_one_run_files_once(self) -> None:
        gh = FakeGitHub(None, [])
        counts = self._file(gh, [_finding(), _finding()])
        self.assertEqual(counts, {"advisory": 1, "updated": 0, "failed": 0, "known": 1})


class DraftRefreshTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.inputs = Path(self.tmp.name)
        (self.inputs / "a.bin").write_bytes(b"boom")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def _body(self, commit: str = "abc", reproducer: bytes = b"boom") -> str:
        body = triage.render_advisory(
            _finding(), _boundaries()["granted_http"], None, commit, "https://run", "b", reproducer
        )
        return str(body["description"])

    def _file(self, gh: FakeGitHub, commit: str = "abc") -> dict[str, int]:
        return triage.file_findings(gh, [_finding()], _boundaries(), self.inputs, commit, "https://run", "b")

    def test_unchanged_finding_does_not_rewrite_its_draft(self) -> None:
        old = self._body(commit="old")
        gh = FakeGitHub(None, [old], drafts=[{"ghsa_id": "GHSA-1", "state": "draft", "description": old}])
        self.assertEqual(self._file(gh, commit="new")["known"], 1)
        self.assertEqual(gh.updated, [])

    def test_changed_finding_refreshes_only_the_automated_part(self) -> None:
        (self.inputs / "a.bin").write_bytes(b"a different minimized input")
        old = "Maintainer note: tracked in the private fork.\n" + self._body(reproducer=b"boom")
        gh = FakeGitHub(None, [old], drafts=[{"ghsa_id": "GHSA-1", "state": "draft", "description": old}])
        counts = self._file(gh, commit="new")
        self.assertEqual((counts["updated"], counts["advisory"]), (1, 0))
        ghsa, body = gh.updated[0]
        self.assertEqual(ghsa, "GHSA-1")
        self.assertTrue(body["description"].startswith("Maintainer note"))
        self.assertIn("`new`", body["description"])
        self.assertEqual(body["description"].count(triage.AUTO_BEGIN), 1)
        self.assertEqual(set(body), {"description"})

    def test_refused_refresh_does_not_stop_later_crashes(self) -> None:
        class Refusing(FakeGitHub):
            def update_advisory(self, ghsa_id: str, body: dict[str, Any]) -> None:
                del ghsa_id, body
                raise urllib.error.HTTPError("u", 422, "closed meanwhile", None, None)  # type: ignore[arg-type]

        (self.inputs / "a.bin").write_bytes(b"a different minimized input")
        old = self._body()
        gh = Refusing(None, [old], drafts=[{"ghsa_id": "GHSA-1", "state": "draft", "description": old}])
        findings = [_finding(), _finding(signature="e" * 64)]
        counts = triage.file_findings(gh, findings, _boundaries(), self.inputs, "c", "https://run", "b")
        self.assertEqual((counts["failed"], counts["advisory"]), (1, 1))

    def test_a_refused_refresh_fails_the_step_with_a_fixed_line(self) -> None:
        tmp = self.inputs
        (tmp / "findings.json").write_text("[]")
        env = {"GITHUB_REPOSITORY": "o/r", "GH_TOKEN": "t", "GITHUB_RUN_ID": "1"}
        for failed, code in ((0, 0), (1, 1)):
            counts = {"advisory": 0, "updated": 0, "failed": failed, "known": 0}
            out, err = io.StringIO(), io.StringIO()
            with (
                mock.patch.dict(os.environ, env),
                mock.patch.object(triage, "file_findings", return_value=counts),
                mock.patch.object(triage, "load_boundaries", return_value={}),
                contextlib.redirect_stdout(out),
                contextlib.redirect_stderr(err),
            ):
                self.assertEqual(triage.main(["file", "--triage", str(tmp)]), code)
            self.assertNotRegex(out.getvalue() + err.getvalue(), r"\d")
            self.assertEqual("refused" in err.getvalue(), bool(failed))

    def test_unset_range_is_filled_once_a_release_exists(self) -> None:
        finding = _finding(target="abi_decode")
        before = triage.render_advisory(finding, _boundaries()["abi_decode"], None, "c", "u", "b", b"boom")
        draft = {"ghsa_id": "GHSA-1", "state": "draft", **before}
        draft["vulnerabilities"][1]["vulnerable_version_range"] = "<= v0.9.0"  # set by a maintainer
        gh = FakeGitHub("v1.0.0", [before["description"]], drafts=[draft])
        counts = triage.file_findings(gh, [finding], _boundaries(), self.inputs, "c", "https://run", "b")
        self.assertEqual(counts["updated"], 1)
        ranges = [v["vulnerable_version_range"] for v in gh.updated[0][1]["vulnerabilities"]]
        self.assertEqual(ranges, ["<= v1.0.0", "<= v0.9.0"])

    def test_update_of_a_missing_advisory_raises(self) -> None:
        class Missing(triage.GitHub):
            def request(self, method: str, path: str, body: Any = None) -> tuple[int, Any, str]:
                del method, path, body
                return 404, None, ""

        with self.assertRaises(OSError):
            Missing("o/r", "t").update_advisory("GHSA-gone", {"description": "d"})

    def test_closed_or_published_advisories_are_left_alone(self) -> None:
        (self.inputs / "a.bin").write_bytes(b"a different minimized input")
        gh = FakeGitHub(None, [self._body()], drafts=[])
        self.assertEqual(self._file(gh)["known"], 1)
        self.assertEqual((gh.updated, gh.created), ([], []))

    def test_splice_leaves_hand_written_drafts_alone(self) -> None:
        self.assertIsNone(triage.splice_auto("written by hand", self._body()))

    def test_splice_adds_missing_markers(self) -> None:
        old = self._body()
        new = triage.splice_auto(old, old, markers=["<!-- osv-advisory: GHSA-new x -->"])
        assert new is not None
        self.assertTrue(new.startswith("<!-- osv-advisory: GHSA-new x -->\n"))


class _Api(http.server.BaseHTTPRequestHandler):
    """Canned REST API: drafts before a published release, and advisories split
    across two cursor pages linked by a ``Link`` header."""

    posts: ClassVar[list[tuple[str, dict[str, Any]]]] = []

    def log_message(self, format: str, *args: Any) -> None:
        del format, args

    def _send(self, status: int, body: Any, link: str = "") -> None:
        raw = json.dumps(body).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        if link:
            self.send_header("Link", link)
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self) -> None:
        assert self.headers["Authorization"] == "Bearer tok"
        base = f"http://127.0.0.1:{self.server.server_port}"
        if self.path.startswith("/repos/o/r/releases?per_page=100&page=2"):
            self._send(200, [{"tag_name": "v0.8.0", "draft": False}])
        elif self.path.startswith("/repos/o/r/releases"):
            link = f'<{base}/repos/o/r/releases?per_page=100&page=2>; rel="next"'
            self._send(200, [{"tag_name": "v0.9.0", "draft": True}], link)
        elif self.path.startswith("/repos/o/r/security-advisories?per_page=100&after=c1"):
            self._send(200, [{"description": triage.marker("6" * 64)}])
        elif self.path.startswith("/repos/o/r/security-advisories"):
            link = f'<{base}/repos/o/r/security-advisories?per_page=100&after=c1>; rel="next"'
            self._send(200, [{"description": triage.marker("2" * 64)}, {"description": None}], link)
        else:
            self._send(500, {})

    def do_POST(self) -> None:
        length = int(self.headers["Content-Length"])
        body = json.loads(self.rfile.read(length))
        type(self).posts.append((self.path, body))
        if self.path.startswith("/repos/o/r/security-advisories"):
            self._send(201, {"ghsa_id": "GHSA-aaaa-bbbb-cccc"})


class NewestTagTest(unittest.TestCase):
    def test_highest_version_wins(self) -> None:
        self.assertEqual(triage.newest_tag(["v1.4.1", "v2.0.0", "v1.4.0"]), "v2.0.0")
        self.assertEqual(triage.newest_tag(["v2.0.0-rc.1", "v1.9.0"]), "v2.0.0-rc.1")
        self.assertEqual(triage.newest_tag(["v2.0.0-rc.1", "v2.0.0"]), "v2.0.0")
        self.assertEqual(triage.newest_tag(["nightly", "weekly"]), "nightly")
        # SemVer pre-release precedence, not text order.
        self.assertEqual(triage.newest_tag(["v1.0.0-rc.2", "v1.0.0-rc.10"]), "v1.0.0-rc.10")
        self.assertEqual(triage.newest_tag(["v1.0.0-rc.1.1", "v1.0.0-rc.1"]), "v1.0.0-rc.1.1")
        self.assertEqual(triage.newest_tag(["v1.0.0-beta", "v1.0.0-1"]), "v1.0.0-beta")
        self.assertIsNone(triage.newest_tag([]))


class GitHubClientTest(unittest.TestCase):
    def test_against_a_local_api(self) -> None:
        server = http.server.HTTPServer(("127.0.0.1", 0), _Api)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            gh = triage.GitHub("o/r", "tok", f"http://127.0.0.1:{server.server_port}")
            # The only published release sits behind a page of drafts.
            self.assertEqual(gh.latest_release_tag(), "v0.8.0")
            self.assertEqual(gh.known_signatures(), {"2" * 64, "6" * 64})
            self.assertEqual(gh.create_advisory({"summary": "s"}), "GHSA-aaaa-bbbb-cccc")
            self.assertEqual(_Api.posts[-1], ("/repos/o/r/security-advisories", {"summary": "s"}))
            with self.assertRaises(ValueError):
                gh.request("GET", "https://elsewhere.example/x")
        finally:
            server.shutdown()
            server.server_close()

    def test_next_link(self) -> None:
        header = '<https://api.github.com/x?page=2>; rel="next", <https://api.github.com/x?page=9>; rel="last"'
        self.assertEqual(triage.next_link(header), "https://api.github.com/x?page=2")
        self.assertIsNone(triage.next_link(""))


class CrashFilesTest(unittest.TestCase):
    def test_layout(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "granted_http" / "address"
            base.mkdir(parents=True)
            for name in ("crash-1", "crash-1.summary", "crash-1-minimized", "oom-2"):
                (base / name).write_bytes(b"x")
            self.assertEqual([p.name for p in triage.crash_files(Path(tmp))], ["crash-1", "oom-2"])
            self.assertEqual(triage.crash_files(Path(tmp) / "missing"), [])


class RequireCoverageTest(unittest.TestCase):
    """An empty coverage report fails the job instead of being uploaded."""

    @staticmethod
    def _summary(covered: Any) -> bytes:
        """Returns a summary with `covered` as its covered region total."""
        return json.dumps({"data": [{"files": [], "totals": {"regions": {"count": 9, "covered": covered}}}]}).encode()

    def _run(self, summary: bytes | None, *, tools: bool = True) -> tuple[Any, list[str], str]:
        """Runs the wrapped command; returns its result, the log and the path it ran with."""
        seen: list[str] = []
        lines: list[str] = []
        with tempfile.TemporaryDirectory() as tmp:
            out, report = Path(tmp, "out"), Path(tmp, "report")
            if tools:
                (out / "llvm-tools" / "bin").mkdir(parents=True)
                (out / "llvm-tools" / "bin" / "llvm-profdata").touch()

            def command(config: Any, workspace: Any) -> tuple[str, str, int]:
                del config
                seen.append(os.environ["PATH"])
                if summary is not None:
                    path = Path(workspace.coverage_report, "fuzzer_stats", "abi_decode.json")
                    path.parent.mkdir(parents=True)
                    path.write_bytes(summary)
                return ("", "", 0)

            module = types.SimpleNamespace(run_coverage_command=command)
            triage.require_coverage(module, lines.append)
            workspace = types.SimpleNamespace(out=str(out), coverage_report=str(report))
            with mock.patch.dict(os.environ, {"PATH": "/usr/bin"}):
                result = module.run_coverage_command(None, workspace)
            self.assertEqual(seen, [f"{out}/llvm-tools/bin:/usr/bin"])
        return result, lines, seen[0]

    def test_a_report_with_coverage_passes(self) -> None:
        result, lines, _ = self._run(self._summary(5))
        self.assertEqual(result, ("", "", 0))
        self.assertEqual(lines, ["1 of 1 targets have coverage"])

    def test_only_the_coverage_data_is_kept(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp)
            files = {
                "report/linux/summary.json": self._summary(5),
                "report/linux/index.html": b"<html>",
                "report/coverage/a/b.html": b"<html>",
                "fuzzer_stats/abi_decode.json": self._summary(3),
                "fuzzer_stats/plan_authz.json": b"",
                "fuzzer_stats/plan_authz_error.log": b"private",
                "fuzzer_stats/coverage_targets.txt": b"abi_decode",
                "logs/abi_decode.log": b"private",
                "dumps/abi_decode.json": b"{}",
            }
            for name, data in files.items():
                (report / name).parent.mkdir(parents=True, exist_ok=True)
                (report / name).write_bytes(data)
            self.assertEqual(triage.keep_coverage_data(report), (1, 2))
            left = {str(path.relative_to(report)) for path in report.rglob("*") if path.is_file()}
            self.assertEqual(
                left, {"report/linux/summary.json", "fuzzer_stats/abi_decode.json", "fuzzer_stats/plan_authz.json"}
            )

    def test_an_empty_report_fails(self) -> None:
        for summary in (None, b"", b"{}", b"[]", b"\xff", b"[" * 100_000, self._summary(0), self._summary("5"), self._summary(True)):
            with self.subTest(summary=summary and summary[:40]), self.assertRaisesRegex(RuntimeError, "empty"):
                self._run(summary)

    def test_missing_tools_fail(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "no LLVM tools"):
            self._run(self._summary(5), tools=False)

    def test_refuses_an_image_without_the_command(self) -> None:
        with self.assertRaises(RuntimeError):
            triage.require_coverage(types.SimpleNamespace(), print)


class TolerateSlowPrunesTest(unittest.TestCase):
    """The prune wrapper keeps a late target's corpus and re-raises the rest."""

    class MergeError(Exception):
        """Stands in for the engine's merge failure, matched by name."""

    @staticmethod
    def _runner(error: BaseException | None) -> type:
        """Returns a PruneTargetRunner stand-in whose prune raises `error`."""

        class Runner:
            uploaded: ClassVar[list[str]] = []

            def run_fuzz_target(self, target: Any) -> Any:
                if error is not None:
                    raise error
                Runner.uploaded.append(target.target_name)
                return ("pruned", target.target_name)

        return Runner

    @staticmethod
    def _target(name: str) -> Any:
        """Returns a fuzz target stand-in."""
        return type("Target", (), {"target_name": name, "latest_corpus_path": f"/corpus/{name}"})()

    def _wrap(self, error: BaseException | None) -> tuple[Any, list[str]]:
        """Wraps a runner and returns an instance and the log lines."""
        runner = self._runner(error)
        lines: list[str] = []
        triage.tolerate_slow_prunes(runner, lambda *parts: parts, lines.append)
        return runner(), lines

    def test_a_finished_prune_is_unchanged(self) -> None:
        runner, lines = self._wrap(None)
        self.assertEqual(runner.run_fuzz_target(self._target("abi_decode")), ("pruned", "abi_decode"))
        self.assertEqual(lines, [])

    def test_a_late_merge_keeps_the_corpus(self) -> None:
        for error in (TimeoutError("Merging new testcases timed out."), self.MergeError("merge failed")):
            with self.subTest(error=type(error).__name__):
                runner, lines = self._wrap(error)
                result = runner.run_fuzz_target(self._target("egress_policy"))
                self.assertEqual(result, (None, None, "/corpus/egress_policy"))
                self.assertEqual(len(lines), 1)
                self.assertIn("egress_policy", lines[0])
                self.assertIn(type(error).__name__, lines[0])

    def test_other_errors_still_fail(self) -> None:
        runner, _ = self._wrap(ValueError("boom"))
        with self.assertRaises(ValueError):
            runner.run_fuzz_target(self._target("plan_authz"))

    def test_refuses_an_image_without_the_method(self) -> None:
        with self.assertRaises(RuntimeError):
            triage.tolerate_slow_prunes(type("Runner", (), {}), tuple, print)


if __name__ == "__main__":
    unittest.main()
