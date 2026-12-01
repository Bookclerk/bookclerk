#!/usr/bin/env python3
"""Envelope cgroup classification and CI assertions."""

from __future__ import annotations

import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
BENCH = ROOT / "scripts" / "bench"


def _load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


limits = _load("envelope_limits", BENCH / "envelope_limits.py")
assertions = _load("assert_envelope", BENCH / "assert_envelope.py")


def _write(directory: Path, memory: str | None, cpu: str | None) -> tuple[str, str]:
    mem = directory / "memory.max"
    cpu_path = directory / "cpu.max"
    if memory is not None:
        mem.write_text(memory + "\n", encoding="utf-8")
    if cpu is not None:
        cpu_path.write_text(cpu + "\n", encoding="utf-8")
    return str(mem), str(cpu_path)


class LimitTests(unittest.TestCase):
    def test_one_gib_one_core_is_the_envelope(self) -> None:
        self.assertTrue(limits.within_envelope("1073741824", "100000 100000"))
        self.assertTrue(limits.within_envelope("536870912", "50000 100000"))

    def test_max_or_looser_is_not(self) -> None:
        self.assertFalse(limits.within_envelope("max", "100000 100000"))
        self.assertFalse(limits.within_envelope("1073741824", "max"))
        self.assertFalse(limits.within_envelope("2147483648", "100000 100000"))
        self.assertFalse(limits.within_envelope("1073741824", "200000 100000"))
        self.assertFalse(limits.within_envelope("", ""))

    def test_classify_reads_controller_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            mem, cpu = _write(directory, "1073741824", "100000 100000")
            out = io.StringIO()
            with redirect_stdout(out):
                self.assertEqual(limits.main(["envelope_limits.py", "classify", mem, cpu]), 0)
            self.assertEqual(out.getvalue().strip(), "accept")
            self.assertEqual(limits.main(["envelope_limits.py", "check", mem, cpu]), 0)
            loose, cpu = _write(directory, "max", "100000 100000")
            self.assertEqual(limits.main(["envelope_limits.py", "check", loose, cpu]), 1)
            missing = str(directory / "absent.max")
            out = io.StringIO()
            with redirect_stdout(out):
                self.assertEqual(limits.main(["envelope_limits.py", "classify", missing, missing]), 0)
            self.assertEqual(out.getvalue().strip(), "delegate")


class AssertionTests(unittest.TestCase):
    def _doc(self, **overrides):
        doc = {
            "available_parallelism": 1,
            "affinity_cpus": 4,
            "os_cpu_count": 4,
            "cpu_max": "100000 100000",
            "memory_max": "1073741824",
            "media_pool_line": "media pool: 1 workers, confinement=required",
            "windows": {
                "idle": {
                    "memory_peak": 736_337_920,
                    "anon": 30_994_432,
                    "memory_current": 33_607_680,
                    "startup_ms": 517,
                },
                "api": {
                    "per_route": {
                        "GET /health": {"errors": 0, "samples": 40, "p50_ms": 50_000, "min_works": None},
                        "GET /api/library/works?limit=40": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 80_000,
                            "min_works": 40,
                        },
                        "GET /api/library/works?limit=40&sort=author": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 80_000,
                            "min_works": 40,
                        },
                        "GET /api/library/works?limit=40&status=acquired": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 80_000,
                            "min_works": 40,
                        },
                        "GET /api/library/works?account=envelope-b&limit=40": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 80_000,
                            "min_works": 40,
                        },
                        "GET /api/library/works?limit=40&cursor=(8000 in)": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 80_000,
                            "min_works": 40,
                        },
                        "GET /api/library/works?q=Title&limit=40": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 90_000,
                            "min_works": 40,
                        },
                        "GET /api/library/works?q=Title&limit=8": {
                            "errors": 0,
                            "samples": 40,
                            "p50_ms": 90_000,
                            "min_works": 8,
                        },
                    },
                    "mix_60s": {"requests": 100, "errors": 0},
                    "sample": {"memory_peak": 736_337_920, "anon": 57_602_048},
                    "anon_max": 57_602_048,
                    "memory_current_max": 60_000_000,
                },
                "api_with_rebuild": {
                    "indexed": 10_000,
                    "mix_60s": {"requests": 80, "errors": 0},
                    "sample": {"memory_peak": 736_337_920, "anon": 65_904_640},
                    "anon_max": 65_904_640,
                    "memory_current_max": 70_000_000,
                },
            },
        }
        doc.update(overrides)
        return doc

    def test_measured_shape_passes_without_a_latency_gate(self) -> None:
        self.assertEqual(assertions.assert_envelope(self._doc()), [])

    def test_library_errors_peak_pool_and_empty_index_fail(self) -> None:
        works = self._doc()
        works["windows"]["api"]["per_route"]["GET /api/library/works?limit=40"]["errors"] = 2
        self.assertTrue(any("non-200" in item for item in assertions.assert_envelope(works)))

        empty = self._doc()
        empty["windows"]["api"]["per_route"]["GET /api/library/works?q=Title&limit=40"]["min_works"] = 0
        self.assertTrue(any("populated index" in item for item in assertions.assert_envelope(empty)))

        deep = self._doc()
        deep["windows"]["api"]["per_route"]["GET /api/library/works?limit=40&cursor=(8000 in)"]["min_works"] = None
        self.assertTrue(any("populated index" in item for item in assertions.assert_envelope(deep)))

        peak = self._doc()
        peak["windows"]["api"]["anon_max"] = 256 * 1024 * 1024
        self.assertTrue(any("256 MiB" in item for item in assertions.assert_envelope(peak)))

        snapshot = self._doc()
        snapshot["windows"]["api"]["sample"]["anon"] = 256 * 1024 * 1024
        snapshot["windows"]["api"]["anon_max"] = 40_000_000
        self.assertEqual(assertions.assert_envelope(snapshot), [])

        current = self._doc()
        del current["windows"]["idle"]["anon"]
        current["windows"]["idle"]["memory_current"] = 33_607_680
        self.assertEqual(assertions.assert_envelope(current), [])

        missing = self._doc()
        del missing["windows"]["idle"]["anon"]
        del missing["windows"]["idle"]["memory_current"]
        self.assertTrue(any("anon" in item for item in assertions.assert_envelope(missing)))

        pool = self._doc()
        pool["media_pool_line"] = "media pool: 4 workers, confinement=required"
        self.assertTrue(any("media pool" in item for item in assertions.assert_envelope(pool)))

        missing = self._doc()
        del missing["affinity_cpus"]
        self.assertTrue(any("affinity" in item for item in assertions.assert_envelope(missing)))

        absent = self._doc()
        del absent["windows"]["api"]["per_route"]["GET /api/library/works?limit=40"]
        self.assertTrue(any("is missing" in item for item in assertions.assert_envelope(absent)))

        empty = self._doc()
        empty["windows"]["api"]["per_route"]["GET /api/library/works?q=Title&limit=8"]["samples"] = 0
        self.assertTrue(any("no samples" in item for item in assertions.assert_envelope(empty)))

        no_poll = self._doc()
        del no_poll["windows"]["api_with_rebuild"]["anon_max"]
        del no_poll["windows"]["api_with_rebuild"]["memory_current_max"]
        self.assertTrue(any("anon_max" in item for item in assertions.assert_envelope(no_poll)))

        rss = self._doc()
        rss["windows"]["idle"]["rss_anon_bytes"] = 256 * 1024 * 1024
        rss["windows"]["idle"]["anon"] = 1
        self.assertTrue(any("rss_anon" in item for item in assertions.assert_envelope(rss)))
        preferred = self._doc()
        preferred["windows"]["api"]["rss_anon_max"] = 1024
        preferred["windows"]["api"]["anon_max"] = 256 * 1024 * 1024
        preferred["windows"]["api_with_rebuild"]["rss_anon_max"] = 1024
        self.assertEqual(assertions.assert_envelope(preferred), [])


class CalibrationTests(unittest.TestCase):
    def setUp(self):
        self.calibration = _load("calibrate_envelope", BENCH / "calibrate_envelope.py")

    def mix(self, p95):
        return {
            "requests": 600, "errors": 0, "elapsed_s": 60,
            "routes": {r: {"samples": 200, "p95_ms": p95} for r in self.calibration.ROUTES},
            "memory": {"anon_max": 400, "rss_anon_max": 80},
        }

    def pair(self, p95):
        return {
            window: {cache: self.mix(p95) for cache in self.calibration.CACHES}
            for window in self.calibration.WINDOWS
        }

    def test_paired_bounds_require_sustained_regression_in_the_same_window(self):
        def summary(runs):
            return {"pairs": len(runs), "workload": "fixed", "windows": self.calibration.summarize(runs)}

        before = summary([self.pair(200), self.pair(240)])
        stats = before["windows"]["api"]["cold"]
        self.assertEqual(stats["routes"]["works_page"]["p95_ms"]["sample_variance"], 800)
        self.assertEqual(stats["daemon_anon_peak_bytes"]["max"], 80)
        self.assertEqual(stats["cgroup_anon_peak_bytes"]["max"], 400)
        samples = [self.pair(235), self.pair(270)]
        self.assertEqual(self.calibration.regressions(before, summary(samples)), [])
        samples[0]["api_with_rebuild"]["warm"]["routes"]["works_page"]["p95_ms"] = 245
        issues = self.calibration.regressions(before, summary(samples))
        self.assertEqual(len(issues), 1)
        self.assertIn("api_with_rebuild warm works_page", issues[0])

    def test_recorded_baseline_and_a_selective_slowdown_through_compare(self):
        baseline = BENCH / "envelope-baseline.json"
        command = [sys.executable, str(BENCH / "calibrate_envelope.py"), "compare", str(baseline)]
        unchanged = subprocess.run([*command, str(baseline)], capture_output=True, text=True)
        self.assertEqual(unchanged.returncode, 0, unchanged.stderr)

        candidate = json.loads(baseline.read_text(encoding="utf-8"))
        p95 = candidate["windows"]["api_with_rebuild"]["warm"]["routes"]["works_page"]["p95_ms"]
        # Move this route's observed range just beyond the measured maximum.
        shift = p95["max"] - p95["min"] + 1
        for key in ("min", "median", "max"):
            p95[key] += shift
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "summary.json"
            path.write_text(json.dumps(candidate), encoding="utf-8")
            slower = subprocess.run([*command, str(path)], capture_output=True, text=True)
        self.assertEqual(slower.returncode, 1)
        self.assertEqual(len(slower.stderr.splitlines()), 1)
        self.assertIn("api_with_rebuild warm works_page", slower.stderr)

    def test_calibration_refuses_incomplete_and_incomparable_results(self):
        with self.assertRaises(ValueError):
            self.calibration.summarize([self.pair(240)])
        short = self.pair(240)
        short["api"]["cold"]["elapsed_s"] = 59
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.calibration.summarize([short, self.pair(240)])
        failed = self.pair(240)
        failed["api_with_rebuild"]["warm"]["errors"] = 1
        with self.assertRaisesRegex(ValueError, "failed"):
            self.calibration.summarize([self.pair(240), failed])
        with self.assertRaisesRegex(ValueError, "same workload"):
            self.calibration.regressions({"workload": "a"}, {"workload": "b"})

    def test_repeat_driver_records_provenance_and_each_controlled_window(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "binary"
            binary.write_bytes(b"benchmark")
            env = {name: str(binary) for name in ("BOOKCLERK_DAEMON_BIN", "BOOKCLERK_CLI_BIN", "ENVELOPE_SEED_BIN")}
            env.update(ENVELOPE_CALIBRATION_PAIRS="2", BOOKCLERK_FILES_DIR=str(root / "fixture"), ENVELOPE_REVISION="abc")
            order = []
            def measure(_args, *, env, check):
                self.assertTrue(check)
                order.append(env["ENVELOPE_CALIBRATION_WINDOW"])
                dest = Path(env["ENVELOPE_CALIBRATION_DIR"])
                (dest / "cpu.max").write_text("100000 100000")
                (dest / "memory.max").write_text(str(1024**3))
                for cache in self.calibration.CACHES:
                    mix = self.mix(120)
                    (dest / f"{cache}-memory.json").write_text(json.dumps(mix.pop("memory")))
                    (dest / f"{cache}.json").write_text(json.dumps(mix))
            with patch.dict(os.environ, env), patch.object(self.calibration.subprocess, "run", measure):
                self.calibration.main()
            self.assertEqual(order, ["api", "api_with_rebuild", "api_with_rebuild", "api"])
            report = json.loads(next(root.glob("*/summary.json")).read_text())
            self.assertEqual(report["revision"], "abc")
            self.assertEqual(report["pairs"], 2)
            self.assertEqual(len(report["binary_sha256"]["seed"]), 64)
            self.assertEqual(report["windows"]["api"]["warm"]["requests"]["median"], 600)


class ContainerScriptTests(unittest.TestCase):
    def test_docker_run_is_the_envelope_and_does_not_compile(self) -> None:
        host = (BENCH / "envelope-container.sh").read_text(encoding="utf-8")
        inside = (BENCH / "envelope-inside.sh").read_text(encoding="utf-8")
        self.assertIn("--memory=1g", host)
        self.assertIn("--memory-swap=1g", host)
        self.assertIn("--cpus=1", host)
        # The container runs the build host's Ubuntu release, so it can load
        # the hosts' glibc and libssl; other hosts fall back to 24.04.
        self.assertIn('image="ubuntu:${host_version}"', host)
        self.assertIn('image="ubuntu:24.04"', host)
        self.assertIn('"${image}"', host)
        self.assertNotIn("slim", host)
        self.assertIn("bash ", host)
        self.assertIn("envelope-inside.sh", host)
        self.assertTrue(inside.startswith("#!/usr/bin/env bash\n"))
        self.assertIn("set -euo pipefail", inside)
        self.assertNotIn("cargo", inside)
        self.assertNotIn("rustc", inside)
        self.assertIn("small-vps.sh", inside)
        harness = (BENCH / "small-vps.sh").read_text(encoding="utf-8")
        self.assertIn("except TimeoutError", harness)
        self.assertIn("except OSError", harness)
        self.assertIn("anon_max", harness)
        self.assertIn("start_anon_poll", harness)
        self.assertNotIn("$(start_anon_poll", harness)
        self.assertIn("REPLY=$!", harness)
        self.assertIn('start_anon_poll "${rebuild_poll}"\nrebuild_poll_pid="${REPLY}"', harness)
        self.assertIn('start_anon_poll "${api_poll}"\napi_poll_pid="${REPLY}"', harness)

    def test_anon_poll_returns_pid_before_stop_file(self) -> None:
        text = (BENCH / "small-vps.sh").read_text(encoding="utf-8")
        start = text.index("start_anon_poll() {")
        stop = text.index("\nmove_into_cgroup()")
        probe = f"""
set -euo pipefail
DAEMON_PID=$$
sample_proc() {{ printf '%s\\n' '{{"anon":1}}'; }}
{text[start:stop]}
out=$(mktemp)
start_ns=$(date +%s%N)
start_anon_poll "$out"
pid="$REPLY"
elapsed_ms=$(( ($(date +%s%N) - start_ns) / 1000000 ))
if [[ -z "$pid" || "$elapsed_ms" -ge 2000 ]]; then
  echo "poller blocked pid=$pid elapsed_ms=$elapsed_ms" >&2
  exit 1
fi
sleep 0.4
stop_anon_poll "$pid" "$out"
if ! grep -q '"anon": 1' "$out" && ! grep -q '"anon":1' "$out"; then
  echo "poller wrote no samples" >&2
  exit 1
fi
echo "pid=$pid elapsed_ms=$elapsed_ms"
"""
        result = subprocess.run(
            ["bash", "-c", probe],
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(
            result.returncode,
            0,
            result.stderr + result.stdout,
        )
        self.assertIn("pid=", result.stdout)


if __name__ == "__main__":
    unittest.main()
