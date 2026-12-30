#!/usr/bin/env python3
"""Picks the fuzz targets a pull request can change, before they are built.

    fuzz_affected.py --base HEAD^1

ClusterFuzzLite's code-change mode builds every target and then drops the ones
whose last coverage report shows no changed file. Building all of them took
an hour of each pull request (docs/contributing/fuzzing.md#build-time). This
runs first and leaves out only targets the change cannot reach at all: a
target is kept when the change touches

- its ``[[bin]]`` entry, its own source, an oracle it includes, its seed corpus or its dictionary;
- a crate it links, directly or through others, a file such a crate embeds
  from elsewhere (``scripts/ci_plan/relations.toml``), or a dependency whose
  entry in ``fuzz/Cargo.lock`` changed;
- anything that applies to every target: the build's own files, the toolchain,
  Cargo's configuration, or a manifest setting this does not read.

A target left out compiles the same sources to the same binary as on the
base, so fuzzing it would test nothing of the change. ClusterFuzzLite then
narrows the kept ones by coverage as before, and the scheduled fuzzing still
builds and runs every target.

Everything but ``main`` and ``read_tree`` is a function over file contents.
"""

from __future__ import annotations

import argparse
import fnmatch
import os
import posixpath
import re
import subprocess
import sys
import tomllib
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

#: Files that take part in every target's build or run, as glob patterns.
EVERY_TARGET: tuple[str, ...] = (
    "Cargo.toml",
    "rust-toolchain.toml",
    ".cargo/*",
    "fuzz/.cargo/*",
    ".clusterfuzzlite/*",
    ".github/workflows/cflite-pr.yml",
    ".github/actions/cflite-free-disk/*",
    "scripts/cflite_artifacts.py",
    "scripts/fuzz_affected.py",
    "scripts/fuzz_shard.py",
)

#: Files under ``fuzz/`` that no build and no run reads.
INERT: frozenset[str] = frozenset({"fuzz/boundaries.toml", "fuzz/osv-scanner.toml"})

MANIFEST = "fuzz/Cargo.toml"
LOCK = "fuzz/Cargo.lock"
RELATIONS = "scripts/ci_plan/relations.toml"

#: Another file a Rust source names: a module or an embedded file.
NAMED_FILE_RE = re.compile(r'(?:#\[path\s*=\s*|include(?:_str|_bytes)?!\(\s*)"([^"]+)"')

#: Reads a repository file; ``None`` when there is none.
Read = Callable[[str], "str | None"]


@dataclass(frozen=True)
class Target:
    """What one fuzz target is built from.

    Attributes:
        files: Its source and every file that names, transitively.
        crates: The dependencies of ``fuzz/Cargo.toml`` those sources use.
    """

    files: frozenset[str]
    crates: frozenset[str]


def read_target(source: str, dependencies: Iterable[str], read: Read) -> Target:
    """Follows a target's source to the files and crates it uses.

    Args:
        source: The path of the target's ``main``.
        dependencies: The dependency names in ``fuzz/Cargo.toml``.
        read: Reads a repository file.

    Returns:
        The target. A crate counts when its name appears as a word anywhere
        in the sources, comments included, so none is missed.
    """
    files: set[str] = set()
    text: list[str] = []
    todo = [posixpath.normpath(source)]
    while todo:
        path = todo.pop()
        if path in files:
            continue
        files.add(path)
        if not path.endswith(".rs"):
            continue
        body = read(path) or ""
        text.append(body)
        todo += [
            posixpath.normpath(posixpath.join(posixpath.dirname(path), name)) for name in NAMED_FILE_RE.findall(body)
        ]
    words = set(re.findall(r"\w+", "\n".join(text)))
    return Target(frozenset(files), frozenset(d for d in dependencies if d.replace("-", "_") in words))


def read_targets(manifest: Mapping[str, Any], read: Read) -> dict[str, Target]:
    """Reads every target of ``fuzz/Cargo.toml``.

    Args:
        manifest: The parsed manifest.
        read: Reads a repository file.

    Returns:
        The targets by name.
    """
    dependencies = manifest.get("dependencies", {})
    return {
        entry["name"]: read_target(posixpath.join("fuzz", entry["path"]), dependencies, read)
        for entry in manifest.get("bin", [])
    }


def lock_entries(lock: str) -> dict[tuple[str, str], dict[str, Any]]:
    """Reads a lockfile.

    Args:
        lock: The text of ``Cargo.lock``.

    Returns:
        Its ``[[package]]`` tables by name and version.
    """
    return {(p["name"], p["version"]): p for p in tomllib.loads(lock).get("package", [])}


def closure(entries: Mapping[tuple[str, str], Mapping[str, Any]], names: Iterable[str]) -> set[tuple[str, str]]:
    """Lists the packages a set of crates is built from.

    Args:
        entries: What ``lock_entries`` returned.
        names: Package names to start from; every version of each counts.

    Returns:
        The name and version of those packages and all their dependencies.
    """
    by_name: dict[str, list[tuple[str, str]]] = {}
    for key in entries:
        by_name.setdefault(key[0], []).append(key)
    seen: set[tuple[str, str]] = set()
    todo = [key for name in names for key in by_name.get(name, [])]
    while todo:
        key = todo.pop()
        if key in seen:
            continue
        seen.add(key)
        for line in entries[key].get("dependencies", []):
            name, _, rest = line.partition(" ")
            version = rest.split(" ", 1)[0]
            todo += [k for k in by_name.get(name, []) if not version or k[1] == version]
    return seen


def changed_packages(old: str, new: str) -> set[str]:
    """Compares two lockfiles.

    Args:
        old: The base's ``fuzz/Cargo.lock``.
        new: The change's.

    Returns:
        The names of the packages whose entry was added, removed or edited.
    """
    before, after = lock_entries(old), lock_entries(new)
    return {key[0] for key in before.keys() | after.keys() if before.get(key) != after.get(key)}


def changed_dependencies(old: Mapping[str, Any], new: Mapping[str, Any]) -> set[str] | None:
    """Compares two versions of ``fuzz/Cargo.toml``.

    Args:
        old: The base's parsed manifest.
        new: The change's.

    Returns:
        The dependencies whose requirement differs, or ``None`` when anything
        else but the list of targets does (``changed_targets`` reads that).
    """
    rest = [{k: v for k, v in m.items() if k not in ("bin", "dependencies")} for m in (old, new)]
    if rest[0] != rest[1]:
        return None
    before, after = old.get("dependencies", {}), new.get("dependencies", {})
    return {name for name in before.keys() | after.keys() if before.get(name) != after.get(name)}


def changed_targets(old: Mapping[str, Any], new: Mapping[str, Any]) -> set[str]:
    """Compares the target lists of two versions of ``fuzz/Cargo.toml``.

    Args:
        old: The base's parsed manifest.
        new: The change's.

    Returns:
        The names of the targets that are new or whose ``[[bin]]`` entry
        differs, such as one that names another source file.
    """
    before = {entry["name"]: entry for entry in old.get("bin", [])}
    return {entry["name"] for entry in new.get("bin", []) if before.get(entry["name"]) != entry}


def affected(
    changed: Iterable[str],
    targets: Mapping[str, Target],
    lock: str,
    crate_dirs: Mapping[str, str],
    embeds: Mapping[str, Iterable[str]],
    packages: Iterable[str] = (),
) -> set[str]:
    """Picks the targets a change can reach.

    Args:
        changed: Paths the change adds, edits or removes.
        targets: What ``read_targets`` returned.
        lock: The change's ``fuzz/Cargo.lock``.
        crate_dirs: Each workspace crate's folder, by package name.
        embeds: Glob patterns of the files outside its folder that a crate
            compiles in, by package name.
        packages: Packages that changed without a file of theirs in
            ``changed``: lockfile entries and requirements.

    Returns:
        The names of the targets to build. Every target when a path in
        ``EVERY_TARGET`` changed, or one under ``fuzz/`` that belongs to none.
    """
    touched = set(packages)
    files: set[str] = set()
    named: set[str] = set()
    owners = sorted(crate_dirs.items(), key=lambda item: len(item[1]), reverse=True)
    sources = {path for target in targets.values() for path in target.files}
    for path in changed:
        if any(fnmatch.fnmatchcase(path, pattern) for pattern in EVERY_TARGET):
            return set(targets)
        files.add(path)
        owner = next((name for name, folder in owners if path.startswith(folder + "/")), None)
        if owner is not None:
            touched.add(owner)
        touched |= {name for name, patterns in embeds.items() if any(fnmatch.fnmatchcase(path, p) for p in patterns)}
        parts = path.split("/")
        if parts[0] != "fuzz" or path in INERT or path in (MANIFEST, LOCK):
            continue
        if len(parts) > 2 and parts[1] in ("corpus", "dictionaries"):
            named.add(parts[2] if parts[1] == "corpus" else parts[2].rsplit(".", 1)[0])
        elif path not in sources and parts[1] not in ("fuzz_targets", "oracles"):
            return set(targets)
    entries = lock_entries(lock)
    return {
        name
        for name, target in targets.items()
        if name in named
        or target.files & files
        or touched & (target.crates | {key[0] for key in closure(entries, target.crates)})
    }


def git(root: Path, *args: str) -> bytes:
    """Runs ``git`` in the checkout.

    Args:
        root: The repository's top folder.
        args: The arguments after ``git``.

    Returns:
        What it printed.

    Raises:
        subprocess.CalledProcessError: When it fails.
    """
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout


def read_tree(root: Path) -> tuple[dict[str, str], dict[str, list[str]]]:
    """Reads what the checkout says about its crates.

    Args:
        root: The repository's top folder.

    Returns:
        Each crate's folder and the patterns it embeds, by package name.
    """
    dirs: dict[str, str] = {}
    for raw in git(root, "ls-files", "-z", "--", "*/Cargo.toml").split(b"\0"):
        if raw:
            path = raw.decode("utf-8", "surrogateescape")
            package = tomllib.loads((root / path).read_text(encoding="utf-8")).get("package", {})
            # Test fixtures reuse names; the crate itself is the shallowest.
            name, folder = package.get("name"), posixpath.dirname(path)
            if name and (name not in dirs or folder.count("/") < dirs[name].count("/")):
                dirs[name] = folder
    embeds: dict[str, list[str]] = {}
    for entry in tomllib.loads((root / RELATIONS).read_text(encoding="utf-8")).get("embed", []):
        embeds.setdefault(entry["package"], []).extend(entry["paths"])
    return dirs, embeds


def choose(root: Path, base: str) -> tuple[list[str], int]:
    """Picks the targets for the checked-out change.

    Args:
        root: The repository's top folder, checked out at the change.
        base: The commit it is compared with.

    Returns:
        The targets to build, sorted, and how many there are in all.

    Raises:
        subprocess.CalledProcessError: When git can't read the base.
    """
    changed = [
        p.decode("utf-8", "surrogateescape")
        for p in git(root, "diff", "-z", "--no-renames", "--name-only", base, "HEAD").split(b"\0")
        if p
    ]

    def read(path: str) -> str | None:
        """Reads a file of the change, or None when it is missing."""
        file = root / path
        return file.read_text(encoding="utf-8", errors="replace") if file.is_file() else None

    manifest = tomllib.loads((root / MANIFEST).read_text(encoding="utf-8"))
    lock = (root / LOCK).read_text(encoding="utf-8")
    targets = read_targets(manifest, read)
    packages: set[str] = set()
    redefined: set[str] = set()
    if MANIFEST in changed:
        before = tomllib.loads(git(root, "show", f"{base}:{MANIFEST}").decode())
        redefined = changed_targets(before, manifest)
        edited = changed_dependencies(before, manifest)
        if edited is None:
            return sorted(targets), len(targets)
        packages |= edited
    if LOCK in changed:
        packages |= changed_packages(git(root, "show", f"{base}:{LOCK}").decode(), lock)
    # The fuzz package's own entry lists every dependency, but it is no
    # target's dependency, so a change to it alone picks nothing.
    dirs, embeds = read_tree(root)
    dirs.pop(manifest["package"]["name"], None)
    return sorted(redefined | affected(changed, targets, lock, dirs, embeds, packages)), len(targets)


def main(argv: list[str] | None = None) -> int:
    """Prints the choice and writes it as the step's ``targets`` output.

    Args:
        argv: Arguments without the program name; defaults to ``sys.argv``.

    Returns:
        0. An error raises, which fails the job rather than skip a target.
    """
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--base", required=True, help="commit the change is compared with")
    parser.add_argument("--root", type=Path, default=Path(), help="the repository's top folder")
    args = parser.parse_args(argv)
    picked, total = choose(args.root, args.base)
    print(f"building {len(picked)} of {total} fuzz targets: {' '.join(picked)}")
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8") as file:
            file.write(f"targets={' '.join(picked)}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
