#!/usr/bin/env python3
"""Tests for ``scripts/fuzz_affected.py``, on the checked-in tree and small ones."""

from __future__ import annotations

import contextlib
import functools
import io
import os
import random
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import fuzz_affected as fa  # noqa: E402


def _read(path: str) -> str | None:
    """Reads a file of the checkout."""
    file = ROOT / path
    return file.read_text(encoding="utf-8", errors="replace") if file.is_file() else None


MANIFEST = tomllib.loads((ROOT / fa.MANIFEST).read_text(encoding="utf-8"))
LOCK = (ROOT / fa.LOCK).read_text(encoding="utf-8")
TARGETS = fa.read_targets(MANIFEST, _read)
DIRS, EMBEDS = fa.read_tree(ROOT)
DIRS.pop("bookclerk-fuzz")


def picked(*changed: str, packages: tuple[str, ...] = ()) -> set[str]:
    """The targets a change to these paths picks in the checked-in tree."""
    return fa.affected(changed, TARGETS, LOCK, DIRS, EMBEDS, packages)


@functools.cache
def linked() -> dict[str, set[str]]:
    """Each target's workspace crates, from the manifests instead of the lockfile.

    A target uses a crate whose name is a word of its source, or of a Rust file
    that source names in quotes, and whatever the crate's own manifest depends
    on, transitively.
    """
    links: dict[str, set[str]] = {}
    for name, folder in DIRS.items():
        manifest = tomllib.loads((ROOT / folder / "Cargo.toml").read_text(encoding="utf-8"))
        tables = [manifest, *manifest.get("target", {}).values()]
        links[name] = {
            (spec.get("package", dep) if isinstance(spec, dict) else dep)
            for table in tables
            for kind in ("dependencies", "build-dependencies")
            for dep, spec in table.get(kind, {}).items()
            if not (isinstance(spec, dict) and spec.get("optional"))
        } & DIRS.keys()
    crates: dict[str, set[str]] = {}
    for entry in MANIFEST["bin"]:
        sources = [ROOT / "fuzz" / entry["path"]]
        for file in sources:
            for quoted in re.findall(r'"([^"\n]+\.rs)"', file.read_text(encoding="utf-8")):
                named = (file.parent / quoted).resolve()
                if named.is_file() and named not in sources:
                    sources.append(named)
        words = {word for file in sources for word in re.findall(r"\w+", file.read_text(encoding="utf-8"))}
        used = {n for n in DIRS if n.replace("-", "_") in words}
        while more := {d for n in used for d in links[n]} - used:
            used |= more
        crates[entry["name"]] = used
    return crates


def oracle(changed: list[str]) -> set[str]:
    """Which targets must be kept, by ``linked`` and the target's own files.

    It misses changes that only the lockfile shows, but not a crate a target
    links.
    """
    must: set[str] = set()
    for entry in MANIFEST["bin"]:
        folders = [f"{DIRS[n]}/" for n in linked()[entry["name"]]]
        folders += [f"fuzz/corpus/{entry['name']}/", f"fuzz/{entry['path']}"]
        if any(path.startswith(folder) for path in changed for folder in folders):
            must.add(entry["name"])
    return must


class TreeTests(unittest.TestCase):
    def test_targets_are_read_with_their_oracles_and_crates(self) -> None:
        self.assertEqual(len(TARGETS), len(MANIFEST["bin"]))
        for name, target in TARGETS.items():
            with self.subTest(target=name):
                self.assertIn("libfuzzer-sys", target.crates)
                for path in target.files:
                    self.assertTrue((ROOT / path).is_file(), path)
        self.assertIn("fuzz/oracles/sign_in_visit.rs", TARGETS["sign_in_visit"].files)
        self.assertIn("crates/bookclerk-workerd/bridge/egress.js", TARGETS["egress_bridge"].files)
        # Every dependency is some target's, or pruning would hide a typo.
        used = {crate for target in TARGETS.values() for crate in target.crates}
        self.assertEqual(used, set(MANIFEST["dependencies"]))

    def test_a_crate_picks_the_targets_that_link_it(self) -> None:
        library = picked("crates/bookclerk-library/src/lib.rs")
        self.assertIn("library_search_query", library)
        self.assertNotIn("mp4_parse", library)
        self.assertLess(len(library), len(TARGETS) // 2)
        self.assertIn("mp4_parse", picked("crates/bookclerk-mp4/src/lib.rs"))
        # The schema of the ABI reaches everything built on it.
        self.assertGreater(len(picked("crates/bookclerk-plugin-abi/plugin.capnp")), len(TARGETS) // 2)

    def test_a_target_s_own_files_pick_it(self) -> None:
        for path in (
            "fuzz/fuzz_targets/mp4_parse.rs",
            "fuzz/corpus/mp4_parse/new_seed.bin",
            "fuzz/dictionaries/mp4_parse.dict",
        ):
            with self.subTest(path=path):
                self.assertEqual(picked(path), {"mp4_parse"})

    def test_shared_inputs_pick_every_target(self) -> None:
        for path in (
            "Cargo.toml",
            "rust-toolchain.toml",
            ".cargo/config.toml",
            ".clusterfuzzlite/build.sh",
            ".clusterfuzzlite/actions/run-fuzzers/Dockerfile",
            ".github/workflows/cflite-pr.yml",
            "scripts/fuzz_affected.py",
            "fuzz/build.rs",
        ):
            with self.subTest(path=path):
                self.assertEqual(picked(path), set(TARGETS))
        self.assertEqual(picked(packages=("libfuzzer-sys",)), set(TARGETS))

    def test_unrelated_files_pick_none(self) -> None:
        self.assertEqual(picked("docs/README.md", "ui/src/App.tsx", "fuzz/boundaries.toml", fa.LOCK, fa.MANIFEST), set())
        self.assertEqual(picked(packages=("bookclerk-fuzz",)), set())

    def test_embedded_files_belong_to_their_crate(self) -> None:
        embedded = picked("packages/plugin-sdk/embed/bookclerk_plugin.js")
        self.assertLessEqual({n for n, t in TARGETS.items() if "bookclerk-workerd" in t.crates}, embedded)

    def test_no_linked_target_is_left_out(self) -> None:
        """Every crate and random changes, against an oracle that reads the crates' manifests."""
        files = [p for p in subprocess.run(
            ["git", "ls-files", "crates", "fuzz"], cwd=ROOT, capture_output=True, text=True, check=True
        ).stdout.splitlines() if not p.endswith("Cargo.lock")]
        self.assertIn("mp4_parse", oracle(["crates/bookclerk-mp4/src/lib.rs"]))
        self.assertIn("library_search_query", oracle(["crates/bookclerk-config/src/lib.rs"]))
        self.assertGreater(len(oracle(["crates/bookclerk-plugin-abi/src/lib.rs"])), len(TARGETS) // 2)
        for name, folder in DIRS.items():
            with self.subTest(crate=name):
                changed = [f"{folder}/src/lib.rs"]
                self.assertLessEqual(oracle(changed), picked(*changed))
        rng = random.Random(20261229)
        for _ in range(60):
            changed = rng.sample(files, rng.randint(1, 4))
            with self.subTest(changed=changed):
                self.assertLessEqual(oracle(changed), picked(*changed))


class LockTests(unittest.TestCase):
    A = '[[package]]\nname = "a"\nversion = "1.0.0"\ndependencies = [\n "b 2.0.0",\n]\n'
    B = '[[package]]\nname = "b"\nversion = "{}"\nchecksum = "{}"\n'

    def test_closure_follows_the_version_named(self) -> None:
        lock = self.A + self.B.format("1.0.0", "x") + self.B.format("2.0.0", "y")
        entries = fa.lock_entries(lock)
        self.assertEqual(fa.closure(entries, ["a"]), {("a", "1.0.0"), ("b", "2.0.0")})
        self.assertEqual(fa.closure(entries, ["missing"]), set())

    def test_changed_packages(self) -> None:
        old = self.A + self.B.format("2.0.0", "y")
        self.assertEqual(fa.changed_packages(old, old), set())
        self.assertEqual(fa.changed_packages(old, self.A + self.B.format("2.0.0", "z")), {"b"})
        self.assertEqual(fa.changed_packages(old, self.A), {"b"})

    def test_changed_dependencies(self) -> None:
        old: dict[str, Any] = {"package": {"name": "f"}, "dependencies": {"a": "1"}, "bin": [{"name": "x"}]}
        self.assertEqual(fa.changed_dependencies(old, {**old, "bin": []}), set())
        self.assertEqual(fa.changed_dependencies(old, {**old, "dependencies": {"a": "2", "b": "1"}}), {"a", "b"})
        self.assertIsNone(fa.changed_dependencies(old, {**old, "profile": {"release": {}}}))


class CliTests(unittest.TestCase):
    """The command on a repository of two targets and two crates."""

    FILES = {
        "fuzz/Cargo.toml": '[package]\nname = "f"\n[dependencies]\none = { path = "../crates/one" }\ntwo = { path = "../crates/two" }\n'
        '[[bin]]\nname = "t1"\npath = "fuzz_targets/t1.rs"\n[[bin]]\nname = "t2"\npath = "fuzz_targets/t2.rs"\n',
        "fuzz/Cargo.lock": '[[package]]\nname = "one"\nversion = "0.1.0"\n[[package]]\nname = "two"\nversion = "0.1.0"\n',
        "fuzz/fuzz_targets/t1.rs": "one::go();",
        "fuzz/fuzz_targets/t2.rs": "two::go();",
        "crates/one/Cargo.toml": '[package]\nname = "one"\n',
        "crates/one/src/lib.rs": "",
        "crates/two/Cargo.toml": '[package]\nname = "two"\n',
        "crates/two/src/lib.rs": "",
        "scripts/ci_plan/relations.toml": "",
    }

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.git("init", "-q")
        self.commit(self.FILES)

    def git(self, *args: str) -> None:
        """Runs git in the repository."""
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false"]
        subprocess.run(["git", *identity, *args], cwd=self.root, check=True, capture_output=True)

    def commit(self, files: dict[str, str]) -> None:
        """Writes and commits files."""
        for path, text in files.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-qm", "change")

    def run_cli(self) -> str:
        """Runs the command for the last commit and returns the step output."""
        output = self.root / ".git" / "output"
        output.write_text("", encoding="utf-8")
        with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(fa.main(["--base", "HEAD^1", "--root", str(self.root)]), 0)
        return output.read_text(encoding="utf-8")

    def test_the_output_names_the_targets(self) -> None:
        self.commit({"crates/one/src/lib.rs": "// changed"})
        self.assertEqual(self.run_cli(), "targets=t1\n")
        self.commit({"README.md": "x"})
        self.assertEqual(self.run_cli(), "targets=\n")
        self.commit({"fuzz/Cargo.lock": self.FILES["fuzz/Cargo.lock"].replace('"two"\nversion = "0.1.0"', '"two"\nversion = "0.2.0"')})
        self.assertEqual(self.run_cli(), "targets=t2\n")
        manifest = self.FILES["fuzz/Cargo.toml"]
        self.commit({"fuzz/Cargo.toml": manifest.replace('"../crates/one" }', '"../crates/one", features = ["x"] }')})
        self.assertEqual(self.run_cli(), "targets=t1\n")
        # Another entry for a target whose source is as before.
        self.commit({"fuzz/Cargo.toml": manifest})
        self.commit({"fuzz/Cargo.toml": manifest.replace('path = "fuzz_targets/t2.rs"', 'path = "fuzz_targets/t1.rs"')})
        self.assertEqual(self.run_cli(), "targets=t2\n")
        self.commit({"fuzz/Cargo.toml": manifest + '[[bin]]\nname = "t3"\npath = "fuzz_targets/t1.rs"\n'})
        self.assertEqual(self.run_cli(), "targets=t2 t3\n")
        self.commit({"fuzz/Cargo.toml": manifest + "[profile.release]\nlto = true\n"})
        self.assertEqual(self.run_cli(), "targets=t1 t2\n")

    def test_a_missing_base_fails(self) -> None:
        with self.assertRaises(subprocess.CalledProcessError):
            fa.choose(self.root, "HEAD~5")


if __name__ == "__main__":
    unittest.main()
