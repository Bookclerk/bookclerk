#!/usr/bin/env python3
"""Collect paired cold-start and warmed request mixes on one constrained runner."""

from __future__ import annotations

import hashlib
import json
import math
import os
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

WINDOWS = ("api", "api_with_rebuild")
CACHES = ("cold", "warm")
ROUTES = ("works_page", "GET /api/status", "GET /api/jobs")


def spread(values: list[float]) -> dict:
    """Distribution of one metric over independent repetitions."""
    return {
        "min": min(values),
        "median": statistics.median(values),
        "max": max(values),
        "sample_variance": statistics.variance(values),
    }


def summarize(runs: list[dict]) -> dict:
    """Summarize per-run p95, work counts and memory in each independent scenario."""
    if len(runs) < 2:
        raise ValueError("at least two complete cold/warm pairs are required")
    result = {}
    for window in WINDOWS:
        result[window] = {}
        for cache in CACHES:
            series = {route: [] for route in ROUTES}
            samples = {route: [] for route in ROUTES}
            daemon_anon, cgroup_anon, requests = [], [], []
            for run in runs:
                mix = run[window][cache]
                if mix["errors"] != 0 or mix["requests"] <= 0 or mix["elapsed_s"] < 60:
                    raise ValueError(f"incomplete or failed {window} {cache} mix")
                for route, values in series.items():
                    stats = mix["routes"][route]
                    p95 = stats["p95_ms"]
                    if stats["samples"] <= 0 or not math.isfinite(p95) or p95 < 0:
                        raise ValueError(f"invalid {window} {cache} {route} samples")
                    values.append(p95)
                    samples[route].append(stats["samples"])
                memory = mix["memory"]
                if any(
                    not isinstance(memory.get(key), int) or memory[key] <= 0
                    for key in ("anon_max", "rss_anon_max")
                ):
                    raise ValueError(f"missing memory peaks for {window} {cache}")
                daemon_anon.append(memory["rss_anon_max"])
                cgroup_anon.append(memory["anon_max"])
                requests.append(mix["requests"])
            result[window][cache] = {
                "routes": {
                    route: {"p95_ms": spread(series[route]), "samples": spread(samples[route])}
                    for route in ROUTES
                },
                "requests": spread(requests),
                "daemon_anon_peak_bytes": spread(daemon_anon),
                "cgroup_anon_peak_bytes": spread(cgroup_anon),
            }
    return result


def regressions(reference: dict, candidate: dict) -> list[str]:
    """Report routes whose every candidate p95 exceeds every reference p95."""
    if reference["workload"] != candidate["workload"] or reference["pairs"] != candidate["pairs"]:
        raise ValueError("comparison requires the same workload and repeat count")
    failures = []
    for window in WINDOWS:
        for cache in CACHES:
            for route in ROUTES:
                before = reference["windows"][window][cache]["routes"][route]["p95_ms"]
                after = candidate["windows"][window][cache]["routes"][route]["p95_ms"]
                if after["min"] > before["max"]:
                    failures.append(
                        f"{window} {cache} {route}: candidate min {after['min']:.2f} ms "
                        f"> baseline max {before['max']:.2f} ms"
                    )
    return failures


def fingerprint(path: str) -> str:
    """SHA-256 of the bytes used for each run; stream large release binaries."""
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main() -> None:
    """Run each window in a fresh daemon, retaining raw JSON and the observed ranges."""
    repeats = int(os.environ["ENVELOPE_CALIBRATION_PAIRS"])
    if repeats < 2:
        raise ValueError("ENVELOPE_CALIBRATION_PAIRS must be at least two")
    parent = Path(os.environ["BOOKCLERK_FILES_DIR"]).parent
    output = Path(tempfile.mkdtemp(prefix="envelope-calibration-", dir=parent))
    print(f"envelope calibration results: {output}", flush=True)
    metadata = {
        "revision": os.environ["ENVELOPE_REVISION"],
        "pairs": repeats,
        "binary_sha256": {
            name: fingerprint(os.environ[variable])
            for name, variable in (
                ("daemon", "BOOKCLERK_DAEMON_BIN"),
                ("cli", "BOOKCLERK_CLI_BIN"),
                ("seed", "ENVELOPE_SEED_BIN"),
            )
        },
        "workload": "10k works, 1 vCPU, 1 GiB, four clients, 60-second page/status/jobs mix",
    }
    (output / "inputs.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    runs = []
    for ordinal in range(repeats):
        run = {}
        # Alternate window order across repeats to distribute runner drift.
        for window in WINDOWS if ordinal % 2 == 0 else reversed(WINDOWS):
            directory = output / f"pair-{ordinal + 1}" / window
            directory.mkdir(parents=True)
            subprocess.run(
                ["bash", str(Path(__file__).with_name("small-vps.sh"))],
                env={
                    **os.environ,
                    "ENVELOPE_CALIBRATION_WINDOW": window,
                    "ENVELOPE_CALIBRATION_DIR": str(directory),
                },
                check=True,
            )
            quota, period = map(int, (directory / "cpu.max").read_text().split())
            if quota != period or int((directory / "memory.max").read_text()) != 1024**3:
                raise ValueError("comparison requires exactly one CPU and 1 GiB")
            run[window] = {}
            for cache in CACHES:
                mix = json.loads((directory / f"{cache}.json").read_text(encoding="utf-8"))
                memory_file = directory / f"{cache}-memory.json"
                mix["memory"] = json.loads(memory_file.read_text(encoding="utf-8"))
                run[window][cache] = mix
        runs.append(run)
    report = {**metadata, "windows": summarize(runs)}
    (output / "summary.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "compare":
        baseline, candidate = (json.loads(Path(path).read_text(encoding="utf-8")) for path in sys.argv[2:])
        failures = regressions(baseline, candidate)
        for failure in failures:
            print(failure, file=sys.stderr)
        sys.exit(bool(failures))
    if len(sys.argv) != 1:
        sys.exit("usage: calibrate_envelope.py [compare baseline.json candidate.json]")
    main()
