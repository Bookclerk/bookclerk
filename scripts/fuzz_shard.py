#!/usr/bin/env python3
"""Narrows ``fuzz/Cargo.toml`` to one shard of the fuzz targets.

    fuzz_shard.py --manifest fuzz/Cargo.toml --shard 1/3

The scheduled fuzzing builds its targets across several jobs, because all of
them together outgrow one runner's disk
(docs/contributing/fuzzing.md#build-disk-use). ``cargo fuzz build`` builds
either one target or every one in the manifest, so ``.clusterfuzzlite/build.sh``
runs this on its own copy of the checkout first: the manifest is rewritten in
place to list only the shard's ``[[bin]]`` tables.

Shard ``i/n`` holds every n-th target by name, starting with the i-th. Each
target is in exactly one shard, and targets of one crate, which tend to share a
prefix and a size, end up spread over all of them.
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path

#: More shards than anyone would run; a larger number is a typo.
MAX_SHARDS = 32


def parse_shard(text: str) -> tuple[int, int]:
    """Reads a shard name.

    Args:
        text: ``i/n``, with ``i`` from 1 to ``n``.

    Returns:
        ``i`` and ``n``.

    Raises:
        ValueError: Not of that form, or out of range.
    """
    match = re.fullmatch(r"([1-9][0-9]?)/([1-9][0-9]?)", text)
    if match is None:
        raise ValueError(f"not a shard (want i/n): {text!r}")
    index, count = int(match[1]), int(match[2])
    if index > count or count > MAX_SHARDS:
        raise ValueError(f"shard out of range: {text!r}")
    return index, count


def target_names(manifest: str) -> list[str]:
    """Lists the fuzz targets of a manifest.

    Args:
        manifest: The text of ``fuzz/Cargo.toml``.

    Returns:
        The name of every ``[[bin]]``, in file order.
    """
    return [entry["name"] for entry in tomllib.loads(manifest).get("bin", [])]


def shard_targets(names: list[str], index: int, count: int) -> list[str]:
    """Picks one shard's targets.

    Args:
        names: Every target.
        index: The shard, from 1.
        count: How many shards there are.

    Returns:
        The shard's targets, sorted.
    """
    return sorted(names)[index - 1 :: count]


def narrow(manifest: str, keep: set[str]) -> str:
    """Drops the ``[[bin]]`` tables of the targets not kept.

    Args:
        manifest: The text of ``fuzz/Cargo.toml``.
        keep: Targets that stay.

    Returns:
        The manifest without the other targets; everything else is unchanged.

    Raises:
        ValueError: The result does not list exactly ``keep``, so the manifest
            is laid out in a way this does not read.
    """
    tables = re.split(r"^(?=\[)", manifest, flags=re.MULTILINE)
    kept = [t for t in tables if not t.startswith("[[bin]]") or tomllib.loads(t)["bin"][0].get("name") in keep]
    result = "".join(kept)
    if set(target_names(result)) != keep:
        raise ValueError("could not narrow the manifest to the shard's targets")
    return result


def main(argv: list[str] | None = None) -> int:
    """Rewrites the manifest and prints how many targets it lists.

    Args:
        argv: Arguments without the program name; defaults to ``sys.argv``.

    Returns:
        0 on success, 2 for a bad shard or a shard with no target.
    """
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--manifest", type=Path, required=True, help="fuzz/Cargo.toml to rewrite in place")
    parser.add_argument("--shard", required=True, help="which shard, as i/n")
    args = parser.parse_args(argv)
    text = args.manifest.read_text(encoding="utf-8")
    names = target_names(text)
    try:
        index, count = parse_shard(args.shard)
        keep = shard_targets(names, index, count)
        if not keep:
            raise ValueError(f"shard {args.shard} has no target")
        narrowed = narrow(text, set(keep))
    except ValueError as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    args.manifest.write_text(narrowed, encoding="utf-8")
    print(f"building shard {args.shard}: {len(keep)} of {len(names)} fuzz targets")
    return 0


if __name__ == "__main__":
    sys.exit(main())
