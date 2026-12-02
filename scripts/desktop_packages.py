#!/usr/bin/env python3
"""Select desktop runners whose installer archive for this main SHA is missing."""

from __future__ import annotations

import json
import os
import re
import subprocess

RUNNERS = {"Linux": "ubuntu-latest", "Windows": "windows-latest", "macOS": "macos-latest"}
MAX_PAGE_BYTES = 4 * 1024 * 1024


def reject_constant(token: str) -> None:
    """JSON pages cannot contain JavaScript numeric constants such as NaN."""
    raise ValueError(token)


def entries(raw: bytes, key: str) -> list[dict]:
    """Read one GitHub API page. An invalid answer cannot satisfy an installer check."""
    if len(raw) > MAX_PAGE_BYTES:
        return []
    try:
        page = json.loads(raw.decode("utf-8"), parse_constant=reject_constant)
    except (ValueError, RecursionError):
        return []
    rows = page.get(key) if isinstance(page, dict) else None
    if not isinstance(rows, list) or len(rows) > 100:
        return []
    return [row for row in rows if isinstance(row, dict)]


def trusted_runs(raw: bytes, sha: str, repository: str) -> set[int]:
    """Return main-branch publish runs for this exact revision, including partial failures."""
    return {
        run["id"]
        for run in entries(raw, "workflow_runs")
        if type(run.get("id")) is int
        and run["id"] > 0
        and run.get("event") in ("schedule", "workflow_dispatch")
        and run.get("head_branch") == "main"
        and run.get("head_sha") == sha
        and isinstance(run.get("head_repository"), dict)
        and run["head_repository"].get("full_name") == repository
    }


def has_package(raw: bytes, name: str, runs: set[int]) -> bool:
    """Return whether a qualifying publish run uploaded the named, still-available archive."""
    return any(
        artifact.get("name") == name
        and artifact.get("expired") is False
        and type(artifact.get("size_in_bytes")) is int
        and artifact["size_in_bytes"] > 0
        and isinstance(artifact.get("digest"), str)
        and re.fullmatch(r"sha256:[0-9a-f]{64}", artifact["digest"]) is not None
        and isinstance(artifact.get("workflow_run"), dict)
        and type(artifact["workflow_run"].get("id")) is int
        and artifact["workflow_run"]["id"] in runs
        for artifact in entries(raw, "artifacts")
    )


def api(endpoint: str, **params: str) -> bytes:
    """Fetch one page of GitHub metadata, failing the plan on an API error.

    Both lookups filter by revision or exact artifact name. If the hundred
    newest matches contain no qualifying artifact, build a fresh package.
    """
    args = ["gh", "api", "--method", "GET", endpoint, "-f", "per_page=100"]
    for key, value in params.items():
        args.extend(["-f", f"{key}={value}"])
    return subprocess.check_output(args)


def main() -> None:
    """Print the JSON matrix for a nightly or manual publish on main."""
    repository = os.environ["GITHUB_REPOSITORY"]
    sha = os.environ["GITHUB_SHA"]
    base = f"repos/{repository}/actions"
    response = api(f"{base}/workflows/images-publish.yml/runs", branch="main", head_sha=sha)
    runs = trusted_runs(response, sha, repository)
    missing = []
    for platform, runner in RUNNERS.items():
        name = f"bookclerk-desktop-{platform}-{sha}"
        if runs and has_package(api(f"{base}/artifacts", name=name), name, runs):
            continue
        missing.append(runner)
    print(json.dumps(missing, separators=(",", ":")))


if __name__ == "__main__":
    main()
