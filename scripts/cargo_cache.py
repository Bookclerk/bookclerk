#!/usr/bin/env python3
"""Cargo dependency caches for CI: own key, plain restore, Cargo-reported prune.

The CI jobs that compile Rust keep their dependencies in the GitHub Actions
cache (``docs/contributing/ci.md#caches``). This script decides the cache
key, records which build units Cargo reports while a job builds, and, before
a job saves, prunes the target directory and the Cargo registry down to
what is still in use. A restore never deletes anything: whether a restored
unit is still valid is Cargo's call, through its fingerprints, not the
unit's age.

What is carried forward:

- Build units Cargo reported in this job (``compiler-artifact`` and
  ``build-script-executed`` messages, fresh or rebuilt) from packages that
  are not path packages. Workspace crates change on every commit, so their
  units are dropped; every other unit under ``<profile>/build/<package>/``
  that no build in the job reported is stale (an older version, feature
  set or profile) and is deleted.
- Registry ``.crate`` files and sparse index entries of the crates the
  repository's ``Cargo.lock`` files list.

Everything else in the target directory (uplifted binaries, ``incremental``,
``doc`` and other output directories) is deleted, as it was before.

Usage:

``cargo_cache.py key --name NAME [--env-var NAME ...] [--plan-file PATH ...]``
    Prints ``key=``, ``restore-prefix=``, ``paths=`` and ``legacy-paths=``
    for ``$GITHUB_OUTPUT``. The restore prefix covers the runner OS and
    architecture, the toolchain this checkout resolves (``rustc -vV``,
    ``cargo -V``) and the Cargo, Rust and C toolchain variables; the full
    key adds every tracked ``Cargo.toml``, ``Cargo.lock``,
    ``rust-toolchain.toml`` and ``.cargo/config.toml``, the named
    variables and the named plan files (workflows and scripts that say what
    the job builds).

``cargo_cache.py run -- CARGO_ARGV...``
    Runs a command; when ``$CI_CARGO_UNITS_DIR`` is set, records the units
    Cargo reports (see :func:`run_reporting`). ``scripts/ci-exec.py`` runs
    every command this way.

``cargo_cache.py prune --units DIR --target DIR [--cargo-home DIR]``
    Prunes as described above and prints ``save=true``. Prints
    ``save=false`` and prunes nothing when no build reported a dependency
    unit. Refuses when the reports name files outside any unit directory,
    or the target directory is not one Cargo made.

The message and lockfile readers are sans-IO, so
``scripts/tests/test_cargo_cache.py`` replays and mutates the same code the
workflows run.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import tomllib
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# Bumped when the cached layout or what a key covers changes meaning.
KEY_VERSION = "v1"
# Bumped when what a recording run reports changes (which commands report
# their units), so caches saved under the old reporting miss exactly and
# the next build-only run restores one, records what it lacked and saves.
# Hashed into the contents digest, so the restore prefix still matches.
RECORDING_REVISION = "2"
# Environment variables whose values are hashed into every key: Cargo's and
# rustc's own, and the C toolchain's that build scripts read. The cache
# step's `env-vars` input names more (CI build plan digests).
ENV_PREFIXES = ("CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST")
# Hashed as this value whatever it is set to: it only changes what Cargo
# prints, and the OSV remediation run (`private-head`) sets it to "true", which
# would otherwise hide every cache from it. A fixed value rather than a skipped
# variable, so the caches saved with it stay valid.
QUIET_ENV = "CARGO_TERM_QUIET"
QUIET_HASHED_AS = "false"
# Set by the cache step for this script's own use, not part of a build.
UNITS_DIR_ENV = "CI_CARGO_UNITS_DIR"
# Tools that run Cargo themselves (the cargo aliases' `bookclerk-dev`, the
# API docs script) pass this to their builds as `--message-format`, so the
# units they build are reported too.
MESSAGE_FORMAT_ENV = "CI_CARGO_MESSAGE_FORMAT"
MESSAGE_FORMAT = "json-render-diagnostics"
# How long to keep reading a command's output after it exits.
PIPE_DRAIN_SECONDS = 30
# Prefix of the files in the units directory that mark a unit report as
# incomplete: each recording run creates one first and deletes it only once
# its report is fully written.
INCOMPLETE_MARKER = "incomplete"
# The files every key hashes (git pathspecs).
KEY_FILE_PATHSPECS = (
    ":(glob)**/Cargo.toml",
    ":(glob)**/Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/config.toml",
)
# Cargo subcommands that take `--message-format`.
MESSAGE_SUBCOMMANDS = frozenset({"bench", "build", "check", "clippy", "doc", "run", "rustc", "rustdoc", "test"})
# `cargo nextest` subcommands that build, and the flag that hands them
# Cargo's message format (nextest's own `--message-format` is its test
# output's).
NEXTEST_BUILDING = frozenset({"archive", "bench", "list", "run"})
NEXTEST_FLAG = "--cargo-message-format"
# nextest arguments that make `run`, `list` or `bench` use prebuilt tests
# instead of building (it refuses the Cargo flag beside them); for
# `archive`, `--archive-file` names the output.
NEXTEST_PREBUILT = ("--archive-file", "--binaries-metadata")
# Messages that name a unit's files.
UNIT_REASONS = frozenset({"compiler-artifact", "build-script-executed"})
# A unit's directory under `<profile>/build/<package>/`.
UNIT_HASH = re.compile(r"[0-9a-f]{16}")
# Files Cargo keeps in every profile directory it builds into.
PROFILE_MARKERS = (".cargo-lock", ".cargo-build-lock")
# Previous keys (Swatinem/rust-cache v2), restored only when no key of this
# script exists yet for the cache (see `legacy_paths`).
LEGACY_PREFIX = "v0-rust"
# How that action named the runner: Node's `os.type()` and `os.arch()`.
LEGACY_OS = {"Linux": "Linux", "macOS": "Darwin", "Windows": "Windows_NT"}
LEGACY_ARCH = {"X64": "x64", "ARM64": "arm64", "X86": "ia32", "ARM": "arm"}


class CacheError(Exception):
    """A key, report or prune that cannot be trusted."""


# ---------------------------------------------------------------------------
# key


def env_digest(environ: Mapping[str, str], toolchain: str) -> str:
    """16-hex digest of the toolchain and the compiler environment.

    A change here makes cached units useless (Cargo would rebuild them all),
    so it is part of the restore prefix.

    Args:
        environ: The process environment; only ``ENV_PREFIXES`` variables count.
        toolchain: ``rustc -vV`` and ``cargo -V`` output.

    Returns:
        The digest. Empty variables are skipped, as unset ones are.
    """
    hasher = hashlib.sha256(toolchain.encode())
    for name in sorted(environ):
        if environ[name] and name.startswith(ENV_PREFIXES):
            value = QUIET_HASHED_AS if name == QUIET_ENV else environ[name]
            hasher.update(json.dumps([name, value]).encode())
    return hasher.hexdigest()[:16]


def contents_digest(files: Mapping[str, bytes], values: Mapping[str, str]) -> str:
    """16-hex digest of what the cache should hold: the key files and listed values.

    ``RECORDING_REVISION`` is hashed in too, so a change to which commands
    report their units retires caches saved without them.

    A change here leaves most cached units valid, so it is only in the full
    key: a run restores the newest cache with the same prefix and Cargo
    rebuilds what changed.

    Args:
        files: Key files by repository path.
        values: The variables the step lists in `env-vars` (build plan
            digests), by name; unset ones as empty.

    Returns:
        The digest.
    """
    hasher = hashlib.sha256(f"recording-{RECORDING_REVISION}".encode())
    for name in sorted(files):
        hasher.update(json.dumps(name).encode())
        hasher.update(hashlib.sha256(files[name]).digest())
    hasher.update(json.dumps(sorted(values.items())).encode())
    return hasher.hexdigest()[:16]


@dataclass(frozen=True)
class Key:
    """A cache key and the prefix a partial restore matches."""

    #: The full key: saved under, and an exact hit when it exists.
    key: str
    #: Every key of the same cache, OS, architecture, toolchain and
    #: compiler environment starts with this; the newest such key is
    #: restored when the full key has not been saved.
    restore_prefix: str
    #: Every key of this script for the same cache, OS and architecture.
    any_prefix: str
    #: The previous action's prefix for the same cache, OS and architecture
    #: (`v0-rust-<cache>-<os.type()>-<os.arch()>-`).
    legacy_prefix: str


def cache_key(name: str, os_name: str, arch: str, env: str, files: str) -> Key:
    """The key for cache ``name`` on this runner.

    Args:
        name: The cache's name (`lint`, `debug`, `debug-tests`, `release`).
        os_name: ``$RUNNER_OS``.
        arch: ``$RUNNER_ARCH``.
        env: :func:`env_digest`.
        files: :func:`contents_digest`.

    Returns:
        The key.

    Raises:
        CacheError: A part holds a character outside ``[A-Za-z0-9_.]`` or
            ``-`` in the name.
    """
    for part, allowed in ((name, r"[a-z0-9][a-z0-9-]*"), (os_name, r"[A-Za-z0-9]+"), (arch, r"[A-Za-z0-9_]+")):
        if not re.fullmatch(allowed, part):
            raise CacheError(f"unexpected key part {part!r}")
    any_prefix = f"cargo-{KEY_VERSION}-{name}-{os_name}-{arch}-"
    prefix = f"{any_prefix}{env}-"
    legacy = f"{LEGACY_PREFIX}-{name}-{LEGACY_OS.get(os_name, os_name)}-{LEGACY_ARCH.get(arch, arch)}-"
    return Key(prefix + files, prefix, any_prefix, legacy)


def _toolchain(workspace: Path) -> str:
    """Returns the toolchain's version reports, ``rustc -vV`` then ``cargo -V``.

    Raises:
        CacheError: Either command failed.
    """
    out = []
    for argv in (["rustc", "-vV"], ["cargo", "-V"]):
        proc = subprocess.run(argv, cwd=workspace, capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            raise CacheError(f"`{' '.join(argv)}` exited {proc.returncode}: {proc.stderr.strip()}")
        out.append(proc.stdout)
    return "".join(out)


def _key_files(workspace: Path, plan_files: Sequence[str] = ()) -> dict[str, bytes]:
    """Reads the git-tracked files the contents digest covers (``KEY_FILE_PATHSPECS``).

    Args:
        workspace: The checkout.
        plan_files: More files to cover, by workspace-relative path.

    Returns:
        Each file's contents by its workspace-relative path.

    Raises:
        CacheError: ``git ls-files`` failed, no root ``Cargo.lock`` is
            tracked, or a plan file is missing.
    """
    proc = subprocess.run(
        ["git", "ls-files", "-z", "--", *KEY_FILE_PATHSPECS],
        cwd=workspace,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        raise CacheError(f"git ls-files exited {proc.returncode}: {proc.stderr.decode(errors='replace').strip()}")
    names = [n for n in proc.stdout.decode().split("\0") if n]
    if "Cargo.lock" not in names:
        raise CacheError("Cargo.lock is not tracked in this checkout")
    for name in plan_files:
        if not (workspace / name).is_file():
            raise CacheError(f"plan file {name} does not exist")
    return {name: (workspace / name).read_bytes() for name in [*names, *plan_files]}


def cargo_home(environ: Mapping[str, str]) -> Path:
    """``$CARGO_HOME``, or ``~/.cargo`` as Cargo and rustup default it."""
    if environ.get("CARGO_HOME"):
        return Path(environ["CARGO_HOME"])
    return Path.home() / ".cargo"


def cache_paths(home: Path, target: str) -> list[str]:
    """What a cache holds: the registry's index and crate files, the target directory."""
    return [str(home / "registry" / "index"), str(home / "registry" / "cache"), target]


def legacy_paths(home: Path, workspace: Path) -> list[str]:
    """The paths the previous action cached, in its order.

    GitHub matches a cache by its key and by a version digest of these
    exact strings, so restoring one of its caches needs the same list. A
    job restores one only when no key of this script exists yet; such a
    cache is still valid input, since nothing in it is trusted without
    Cargo's fingerprints.
    """
    return [
        str(home / "bin"),
        str(home / ".crates.toml"),
        str(home / ".crates2.json"),
        str(home / "registry"),
        str(home / "git"),
        str(workspace / "target"),
    ]


# ---------------------------------------------------------------------------
# reports


@dataclass
class Units:
    """Unit directories Cargo reported, by the files it named."""

    #: Normalized paths of reported non-path-package files.
    paths: set[str] = field(default_factory=set)
    #: Messages from non-path packages (registry or git).
    dependency_messages: int = 0


def _norm(path: str) -> str:
    """Normalizes ``path`` (separators, ``..``, case on Windows) for comparison."""
    return os.path.normcase(os.path.normpath(path))


def parse_units(data: bytes, units: Units | None = None) -> Units:
    """Reads a recorded Cargo message stream (one JSON object per line).

    Lines that aren't a JSON object with a string ``reason`` are skipped:
    the stream also carries test and tool output. Of the unit messages, a
    path package's are skipped, and so is every path that isn't a string.

    Args:
        data: The recorded bytes.
        units: Adds to these when given.

    Returns:
        The reported files of dependency units.
    """
    units = units if units is not None else Units()
    for line in data.splitlines():
        line = line.strip()
        if not line.startswith(b"{"):
            continue
        try:
            message = json.loads(line)
        except (ValueError, RecursionError):
            continue
        if not isinstance(message, dict):
            continue
        reason = message.get("reason")
        if not isinstance(reason, str) or reason not in UNIT_REASONS:
            continue
        package = message.get("package_id")
        if not isinstance(package, str) or not package or package.startswith("path+"):
            continue
        units.dependency_messages += 1
        named = message.get("filenames") if reason == "compiler-artifact" else [message.get("out_dir")]
        if not isinstance(named, list):
            continue
        for path in named:
            if isinstance(path, str) and path and "\0" not in path:
                units.paths.add(_norm(path))
    return units


def unit_dir(path: str) -> str | None:
    """The ``<profile>/build/<package>/<16 hex>`` directory a unit's file is in.

    Both separators are read, so a Windows runner's paths and a test's
    agree. ``None`` when the path is in no such directory.
    """
    parts = re.split(r"[\\/]", path)
    for i in range(len(parts) - 3, 0, -1):
        if parts[i] == "build" and parts[i + 1] and UNIT_HASH.fullmatch(parts[i + 2]):
            end = sum(len(part) + 1 for part in parts[: i + 3]) - 1
            return _norm(path[:end])
    return None


def kept_units(units: Units) -> set[str]:
    """Unit directories to keep.

    Raises:
        CacheError: Dependencies were reported but none of their files is
            in a unit directory (a Cargo layout this script doesn't know),
            or nothing was reported.
    """
    kept = {d for d in map(unit_dir, units.paths) if d is not None}
    if units.dependency_messages == 0:
        raise CacheError("no build reported a dependency unit; refusing to prune everything")
    if not kept:
        raise CacheError("no reported file is in a <profile>/build/<package>/<hash> directory")
    return kept


def lock_crates(data: bytes) -> set[tuple[str, str]]:
    """``(name, version)`` of each registry package a ``Cargo.lock`` lists.

    Raises:
        CacheError: The file isn't a lockfile with a ``package`` array.
    """
    try:
        lock = tomllib.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        raise CacheError(f"unreadable Cargo.lock: {err}") from err
    packages = lock.get("package")
    if not isinstance(packages, list):
        raise CacheError("Cargo.lock has no package array")
    out: set[tuple[str, str]] = set()
    for package in packages:
        if not isinstance(package, dict):
            raise CacheError("Cargo.lock package is not a table")
        source, name, version = package.get("source"), package.get("name"), package.get("version")
        if not isinstance(source, str) or not source.startswith(("registry+", "sparse+")):
            continue
        if not isinstance(name, str) or not isinstance(version, str) or not name or not version:
            raise CacheError("Cargo.lock registry package without a name and version")
        if "/" in name or "\\" in name or "/" in version or "\\" in version:
            raise CacheError(f"Cargo.lock package with a path separator: {name} {version}")
        out.add((name, version))
    return out


# ---------------------------------------------------------------------------
# running


def _aliases(workspace: Path) -> dict[str, list[str]]:
    """Reads the ``[alias]`` table of the workspace's ``.cargo/config.toml``.

    Returns:
        Each alias's expansion as an argument list; empty without the file.
    """
    config = workspace / ".cargo" / "config.toml"
    if not config.is_file():
        return {}
    table = tomllib.loads(config.read_text(encoding="utf-8")).get("alias", {})
    out = {}
    for name, value in table.items():
        out[name] = value.split() if isinstance(value, str) else [str(v) for v in value]
    return out


def reporting_argv(argv: Sequence[str], aliases: Mapping[str, Sequence[str]]) -> list[str] | None:
    """``argv`` with Cargo's JSON messages turned on, or ``None`` when it takes none.

    A cargo alias is expanded first (cargo would expand it the same way),
    so `cargo build-app ...` reports the units `cargo run -p bookclerk-dev`
    builds. The flag goes before a ``--``, whose arguments are the program's.

    Args:
        argv: A command.
        aliases: ``[alias]`` from ``.cargo/config.toml``.

    Returns:
        The command to run, or ``None`` to run ``argv`` unchanged.
    """
    if len(argv) < 2 or Path(argv[0]).name not in ("cargo", "cargo.exe"):
        return None
    sub, rest = argv[1], list(argv[2:])
    for _ in range(4):
        if sub not in aliases or sub in MESSAGE_SUBCOMMANDS:
            break
        expansion = list(aliases[sub])
        if not expansion:
            return None
        sub, rest = expansion[0], expansion[1:] + rest
    if sub == "nextest":
        return _nextest_reporting(argv[0], rest)
    if sub not in MESSAGE_SUBCOMMANDS:
        return None
    own = rest[: rest.index("--")] if "--" in rest else rest
    if any(a == "--message-format" or a.startswith("--message-format=") for a in own):
        return None
    flag = f"--message-format={MESSAGE_FORMAT}"
    if "--" in rest:
        at = rest.index("--")
        rest = rest[:at] + [flag] + rest[at:]
    else:
        rest.append(flag)
    return [argv[0], sub, *rest]


def _nextest_reporting(cargo: str, rest: list[str]) -> list[str] | None:
    """A ``cargo nextest`` command with Cargo's JSON messages forwarded.

    nextest builds the tests with Cargo for ``archive``, ``run``, ``list``
    and ``bench``, and forwards Cargo's JSON messages to stdout when given
    ``--cargo-message-format``. A run of a prebuilt archive builds nothing.

    Args:
        cargo: The cargo executable.
        rest: The arguments after ``nextest``.

    Returns:
        The command to run, or ``None`` to run it unchanged.
    """
    if not rest or rest[0] not in NEXTEST_BUILDING:
        return None
    own = rest[: rest.index("--")] if "--" in rest else rest
    for arg in own:
        if arg == NEXTEST_FLAG or arg.startswith(f"{NEXTEST_FLAG}="):
            return None
        if rest[0] != "archive" and any(arg == p or arg.startswith(f"{p}=") for p in NEXTEST_PREBUILT):
            return None
    return [cargo, "nextest", rest[0], f"{NEXTEST_FLAG}={MESSAGE_FORMAT}", *rest[1:]]


def run_reporting(argv: Sequence[str], cwd: str | Path, env: Mapping[str, str], workspace: Path = ROOT) -> int:
    """Runs a command, recording the units Cargo reports.

    Without ``$CI_CARGO_UNITS_DIR`` in ``env``, runs ``argv`` as it is.
    With it, a cargo command gets ``--message-format=json-render-diagnostics``
    (:func:`reporting_argv`; diagnostics stay rendered on stderr), nested
    builds get ``$CI_CARGO_MESSAGE_FORMAT``, and the command's stdout is
    read line by line: unit messages are appended to ``units.jsonl`` in
    that directory, other JSON messages are dropped, and everything else
    is echoed to stdout. An ``incomplete-*`` marker in that directory stays
    unless the whole report was written, so ``prune`` saves nothing after a
    failed write, a failed close or output that stayed open.

    Returns:
        The command's exit code.
    """
    units_dir = env.get(UNITS_DIR_ENV)
    if not units_dir:
        return subprocess.run(list(argv), cwd=cwd, env=dict(env)).returncode
    run_argv = reporting_argv(argv, _aliases(workspace)) or list(argv)
    child_env = {**env, MESSAGE_FORMAT_ENV: MESSAGE_FORMAT}
    Path(units_dir).mkdir(parents=True, exist_ok=True)
    # Created before anything is recorded and deleted only after the log is
    # closed cleanly, so any failure on the way (a write, the close, this
    # process dying) leaves it behind and `prune` saves nothing.
    marker_fd, marker = tempfile.mkstemp(prefix=f"{INCOMPLETE_MARKER}-", dir=units_dir)
    os.close(marker_fd)
    out = sys.stdout.buffer
    with open(Path(units_dir) / "units.jsonl", "ab") as log:
        proc = subprocess.Popen(run_argv, cwd=cwd, env=child_env, stdout=subprocess.PIPE)
        assert proc.stdout is not None
        stream = proc.stdout

        recording: list[OSError] = []

        def pump() -> None:
            """Copies the command's stdout: unit messages to the log, other
            Cargo messages nowhere, everything else to this process's stdout.

            A failed log write (a full disk) stops the recording, not the
            reading, so the command never blocks on a full pipe.
            """
            try:
                for line in stream:
                    if line.startswith(b'{"reason":'):
                        if not recording and line.startswith(
                            (b'{"reason":"compiler-artifact"', b'{"reason":"build-script-executed"')
                        ):
                            try:
                                log.write(line if line.endswith(b"\n") else line + b"\n")
                                log.flush()
                            except OSError as err:
                                recording.append(err)
                        continue
                    out.write(line)
                    out.flush()
            except ValueError:
                pass  # the log closed after the command exited (see below)

        # Read on a thread and stop with the command: a process it leaves
        # running could hold the pipe open forever.
        reader = threading.Thread(target=pump, daemon=True)
        reader.start()
        returncode = proc.wait()
        reader.join(timeout=PIPE_DRAIN_SECONDS)
        # Read once: the reader can still finish after the log closes below.
        timed_out = reader.is_alive()
        if timed_out:
            print(
                f"::warning::cargo_cache: `{' '.join(run_argv[:3])}` exited but its output stayed open;"
                " stopped reading it",
                flush=True,
            )
    if recording or timed_out:
        # A partial report would make the prune delete units this command
        # built, so the marker stays and the job saves no cache.
        reason = f"failed: {recording[0]}" if recording else "may be incomplete"
        print(
            f"::warning::cargo_cache: the unit report of `{' '.join(run_argv[:3])}` {reason};"
            " this job will not save its cache",
            flush=True,
        )
    else:
        os.unlink(marker)
    return returncode


# ---------------------------------------------------------------------------
# pruning


def _rm(path: Path) -> None:
    """Deletes ``path``, a file or a whole directory, without following links.

    Read-only entries are made writable and retried, since Windows refuses
    to delete them otherwise.
    """
    def retry(func: Callable[[str], object], target: str, _info: object) -> None:
        """Makes ``target`` writable and runs the failed deletion ``func`` again."""
        # Windows refuses to delete read-only files (git objects, some outputs).
        os.chmod(target, stat.S_IWRITE)
        func(target)

    if path.is_dir() and not path.is_symlink():
        if sys.version_info >= (3, 12):
            shutil.rmtree(path, onexc=retry)
        else:  # pragma: no cover - CI runs 3.12
            shutil.rmtree(path, onerror=retry)
    else:
        try:
            path.unlink()
        except PermissionError:
            os.chmod(path, stat.S_IWRITE)
            path.unlink()


def _is_profile(path: Path) -> bool:
    """Whether ``path`` is a Cargo profile directory (``build/`` plus a build lock file)."""
    return (path / "build").is_dir() and any((path / m).is_file() for m in PROFILE_MARKERS)


def _holds_profile(path: Path, depth: int) -> bool:
    """Whether ``path`` is, or holds within ``depth`` levels, a profile directory.

    Symlinked and unreadable directories count as holding none.
    """
    if _is_profile(path):
        return True
    if depth == 0:
        return False
    try:
        children = [c for c in path.iterdir() if c.is_dir() and not c.is_symlink()]
    except OSError:
        return False
    return any(_holds_profile(c, depth - 1) for c in children)


@dataclass
class PruneStats:
    """What a prune kept and removed."""

    #: Unit directories kept because a recorded build reported them.
    kept_units: int = 0
    #: Unit directories deleted because no recorded build reported them.
    removed_units: int = 0
    #: Other entries deleted: profile outputs outside ``build/`` and
    #: directories that hold no profile.
    removed_other: int = 0
    #: ``.crate`` files kept because a lockfile lists them.
    kept_crates: int = 0
    #: ``.crate`` files deleted because no lockfile lists them.
    removed_crates: int = 0


def _prune_profile(profile: Path, kept: set[str], stats: PruneStats) -> None:
    """Deletes everything in a profile directory but the kept unit directories.

    Every entry other than ``build/`` goes (final binaries, ``deps``-style
    outputs, incremental data); inside ``build/<package>/``, a unit
    directory stays only when its path, as recorded or resolved, is in
    ``kept``. Emptied package directories go too. Callers have already
    checked the target with ``_refuse``.

    Args:
        profile: The profile directory, inside a checked target directory.
        kept: Normalized unit directory paths (``_norm``) to keep.
        stats: Counts to add to.
    """
    for child in sorted(profile.iterdir()):
        if child.name != "build" or not child.is_dir():
            _rm(child)
            stats.removed_other += 1
            continue
        for package in sorted(child.iterdir()):
            if not package.is_dir() or package.is_symlink():
                _rm(package)
                stats.removed_other += 1
                continue
            for unit in sorted(package.iterdir()):
                if _norm(str(unit.resolve())) in kept or _norm(str(unit)) in kept:
                    stats.kept_units += 1
                else:
                    _rm(unit)
                    stats.removed_units += 1
            if not any(package.iterdir()):
                package.rmdir()


def _prune_dir(path: Path, kept: set[str], stats: PruneStats, depth: int) -> None:
    """Prunes the profiles in ``path`` and deletes directories that hold none.

    Files and symlinks directly in ``path`` stay (``CACHEDIR.TAG``,
    ``.rustc_info.json``). A child directory is pruned as a profile, entered
    when it holds one within three levels (target triples, nested target
    directories) and ``depth`` allows, or deleted otherwise.

    Args:
        path: A checked target directory or a directory inside it.
        kept: Normalized unit directory paths (``_norm``) to keep.
        stats: Counts to add to.
        depth: How many more directory levels may be entered.
    """
    for child in sorted(path.iterdir()):
        if child.is_symlink() or not child.is_dir():
            continue  # CACHEDIR.TAG, .rustc_info.json
        if _is_profile(child):
            _prune_profile(child, kept, stats)
        elif depth > 0 and _holds_profile(child, 3):
            _prune_dir(child, kept, stats, depth - 1)
        else:
            _rm(child)
            stats.removed_other += 1


#: Files that mark a Cargo target directory; one is enough. Cargo writes the
#: first only when it creates the directory itself, so a job that puts its own
#: files under ``target/`` before its first build has only the second.
TARGET_MARKERS = ("CACHEDIR.TAG", ".rustc_info.json")


def _refuse(target: Path, workspace: Path) -> None:
    """Refuses a prune of anything but a Cargo target directory.

    Raises:
        CacheError: ``target`` resolves to ``/``, the home directory, the
            workspace root or a path fewer than three levels deep, or has
            neither file of ``TARGET_MARKERS``.
    """
    resolved = target.resolve()
    protected = {Path("/").resolve(), Path.home().resolve(), workspace.resolve()}
    if resolved in protected or len(resolved.parts) < 3:
        raise CacheError(f"refusing to prune {resolved}")
    if not any((resolved / marker).is_file() for marker in TARGET_MARKERS):
        raise CacheError(f"{resolved} is not a Cargo target directory (no {' or '.join(TARGET_MARKERS)})")


def prune_target(target: Path, kept: set[str], workspace: Path = ROOT) -> PruneStats:
    """Deletes every unit directory not in ``kept``, and every other output.

    Profile directories (``debug``, ``release``, ``<triple>/debug``, nested
    target directories) keep only ``build/``; inside it, only the kept unit
    directories. Directories that hold no profile are deleted; plain files
    at the target level (``CACHEDIR.TAG``) stay.

    Raises:
        CacheError: ``target`` is protected or isn't a Cargo target directory.
    """
    _refuse(target, workspace)
    stats = PruneStats()
    _prune_dir(target, kept, stats, depth=3)
    return stats


def prune_registry(home: Path, crates: set[tuple[str, str]], stats: PruneStats) -> None:
    """Deletes crate files and sparse index entries of crates no lockfile lists."""
    files = {f"{name}-{version}.crate" for name, version in crates}
    names = {name.lower() for name, _ in crates}
    cache = home / "registry" / "cache"
    if cache.is_dir():
        for registry in cache.iterdir():
            if not registry.is_dir() or registry.is_symlink():
                continue
            for crate in registry.iterdir():
                if crate.name in files:
                    stats.kept_crates += 1
                else:
                    _rm(crate)
                    stats.removed_crates += 1
    index = home / "registry" / "index"
    if index.is_dir():
        for registry in index.iterdir():
            entries = registry / ".cache"
            if registry.is_symlink() or entries.is_symlink() or not entries.is_dir():
                continue
            # Bottom-up and without following links, so emptied prefix
            # directories go too and nothing outside is touched.
            for parent, dirs, files in os.walk(entries, topdown=False):
                for name in files:
                    if name.lower() not in names:
                        _rm(Path(parent) / name)
                for name in dirs:
                    child = Path(parent) / name
                    if not child.is_symlink() and not any(child.iterdir()):
                        child.rmdir()


def _lockfiles(workspace: Path) -> list[Path]:
    """Lists the git-tracked ``Cargo.lock`` files of the workspace.

    Raises:
        CacheError: ``git ls-files`` failed.
    """
    proc = subprocess.run(
        ["git", "ls-files", "-z", "--", ":(glob)**/Cargo.lock"], cwd=workspace, capture_output=True, check=False
    )
    if proc.returncode != 0:
        raise CacheError("git ls-files failed")
    return [workspace / n for n in proc.stdout.decode().split("\0") if n]


def _write_output(values: Mapping[str, str | list[str]]) -> None:
    """Writes step outputs to ``$GITHUB_OUTPUT`` (when set) and to stdout.

    A list becomes a multi-line value, one item per line.
    """
    lines = []
    for name, value in values.items():
        if isinstance(value, list):
            lines += [f"{name}<<CARGO_CACHE_EOF", *value, "CARGO_CACHE_EOF"]
        else:
            lines.append(f"{name}={value}")
    text = "\n".join(lines) + "\n"
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(text)
    sys.stdout.write(text)


def main(argv: list[str] | None = None) -> int:
    """Runs the ``key``, ``run`` or ``prune`` command.

    Returns:
        The process exit status.
    """
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    k = sub.add_parser("key", help="print the cache key and paths")
    k.add_argument("--name", required=True)
    k.add_argument("--env-var", action="append", default=[])
    k.add_argument("--plan-file", action="append", default=[], help="a file that says what the job builds")
    k.add_argument("--target", default="target", help="target directory, relative to the workspace")
    r = sub.add_parser("run", help="run a command, recording Cargo's unit reports")
    r.add_argument("argv", nargs=argparse.REMAINDER)
    p = sub.add_parser("prune", help="prune to the recorded units and the lockfiles' crates")
    p.add_argument("--units", type=Path, required=True)
    p.add_argument("--target", type=Path, required=True)
    p.add_argument("--cargo-home", type=Path, default=None)
    args = parser.parse_args(argv)
    try:
        if args.cmd == "key":
            env = dict(os.environ)
            os_name = env.get("RUNNER_OS") or platform.system()
            arch = env.get("RUNNER_ARCH") or platform.machine()
            key = cache_key(
                args.name,
                os_name,
                arch,
                env_digest(env, _toolchain(ROOT)),
                contents_digest(_key_files(ROOT, args.plan_file), {name: env.get(name, "") for name in args.env_var}),
            )
            home = cargo_home(env)
            _write_output(
                {
                    "key": key.key,
                    "restore-prefix": key.restore_prefix,
                    "any-prefix": key.any_prefix,
                    "legacy-prefix": key.legacy_prefix,
                    "paths": cache_paths(home, args.target),
                    "legacy-paths": legacy_paths(home, Path(env.get("GITHUB_WORKSPACE") or os.getcwd())),
                }
            )
            return 0
        if args.cmd == "run":
            command = args.argv[1:] if args.argv[:1] == ["--"] else args.argv
            if not command:
                raise CacheError("run needs a command after --")
            return run_reporting(command, os.getcwd(), os.environ)
        if args.cmd == "prune":
            if args.units.is_dir() and any(args.units.glob(f"{INCOMPLETE_MARKER}-*")):
                # A command's units went unrecorded: pruning would delete them.
                print("::warning::cargo_cache: a build's unit report is incomplete; not saving")
                _write_output({"save": "false"})
                return 0
            units = Units()
            logs = sorted(args.units.glob("*.jsonl")) if args.units.is_dir() else []
            for log in logs:
                parse_units(log.read_bytes(), units)
            if units.dependency_messages == 0:
                # Nothing built (the job's builds were all gated off, or it
                # failed first): there is nothing to carry forward.
                print("cargo_cache: no build in this job reported a dependency; not saving")
                _write_output({"save": "false"})
                return 0
            kept = kept_units(units)
            stats = prune_target(args.target, kept)
            crates: set[tuple[str, str]] = set()
            for lock in _lockfiles(ROOT):
                crates |= lock_crates(lock.read_bytes())
            prune_registry(args.cargo_home or cargo_home(os.environ), crates, stats)
            _write_output({"save": "true"})
            print(
                f"kept {stats.kept_units} reported units, removed {stats.removed_units} stale units"
                f" and {stats.removed_other} other outputs; kept {stats.kept_crates} crate files,"
                f" removed {stats.removed_crates}"
            )
            return 0
    except (CacheError, OSError) as err:
        print(f"::error::cargo_cache: {err}", file=sys.stderr)
        return 1
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
