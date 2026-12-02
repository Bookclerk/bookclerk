#!/usr/bin/env python3
"""Compute the deployable demo components' identities from committed Git inputs."""

from __future__ import annotations

import hashlib
import subprocess
import sys


def fingerprints(tree: bytes) -> dict[str, str]:
    """Hash Git's NUL-delimited mode, object ID and path records in tree order."""
    hashes = {key: hashlib.sha256() for key in ("worker", "runtime", "seed")}
    for record in tree.split(b"\0"):
        if not record:
            continue
        _, path = record.split(b"\t", 1)
        if path.startswith(b"tools/demo/"):
            component = "worker"
        elif path in (b"packaging/demo/bake-seed.sh", b"packaging/demo/Dockerfile.refresh"):
            component = "seed"
        else:
            # COPY . . in the builder makes new paths runtime inputs by default.
            component = "runtime"
        hashes[component].update(record + b"\0")
    return {key: value.hexdigest() for key, value in hashes.items()}


def inputs(revision: str) -> dict[str, str]:
    """Read committed inputs from a locally verified full commit ID."""
    if len(revision) != 40 or any(c not in "0123456789abcdef" for c in revision):
        raise ValueError("expected a full commit ID")
    return fingerprints(subprocess.check_output(["git", "ls-tree", "-rz", revision]))


if __name__ == "__main__":
    old, new = (inputs(revision) for revision in sys.argv[1:])
    print("build" if old["runtime"] != new["runtime"] else "refresh" if old["seed"] != new["seed"] else "reuse")
