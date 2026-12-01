#!/usr/bin/env python3
"""Select desktop runners whose installer archive for this main SHA is missing."""

from __future__ import annotations

import json
import os
import re
import subprocess

RUNNERS = {"Linux": "ubuntu-latest", "Windows": "windows-latest", "macOS": "macos-latest"}


def trusted_runs(runs: list[dict], sha: str, repository: str) -> set[int]:
    """Return main-branch publish runs for this exact revision, including partial failures."""
    return {
        run["id"]
        for run in runs
        if type(run.get("id")) is int
        and run.get("event") in ("schedule", "workflow_dispatch")
        and run.get("head_branch") == "main"
        and run.get("head_sha") == sha
        and (run.get("head_repository") or {}).get("full_name") == repository
    }


def has_package(artifacts: list[dict], name: str, runs: set[int]) -> bool:
    """Return whether a qualifying publish run uploaded the named, still-available archive."""
    return any(
        artifact.get("name") == name
        and artifact.get("expired") is False
        and artifact.get("size_in_bytes", 0) > 0
        and re.fullmatch(r"sha256:[0-9a-f]{64}", artifact.get("digest") or "") is not None
        and (artifact.get("workflow_run") or {}).get("id") in runs
        for artifact in artifacts
    )


def api(endpoint: str, **params: str) -> dict:
    """Fetch one page of GitHub metadata, failing the plan on an API error.

    Both lookups filter by revision or exact artifact name. If the hundred
    newest matches contain no qualifying artifact, build a fresh package.
    """
    args = ["gh", "api", "--method", "GET", endpoint, "-f", "per_page=100"]
    for key, value in params.items():
        args.extend(["-f", f"{key}={value}"])
    return json.loads(subprocess.check_output(args))


def main() -> None:
    """Print the JSON matrix for a nightly or manual publish on main."""
    repository = os.environ["GITHUB_REPOSITORY"]
    sha = os.environ["GITHUB_SHA"]
    base = f"repos/{repository}/actions"
    response = api(f"{base}/workflows/images-publish.yml/runs", branch="main", head_sha=sha)
    runs = trusted_runs(response["workflow_runs"], sha, repository)
    missing = []
    for platform, runner in RUNNERS.items():
        name = f"bookclerk-desktop-{platform}-{sha}"
        if runs and has_package(api(f"{base}/artifacts", name=name)["artifacts"], name, runs):
            continue
        missing.append(runner)
    print(json.dumps(missing, separators=(",", ":")))


if __name__ == "__main__":
    main()
