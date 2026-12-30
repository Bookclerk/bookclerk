#!/usr/bin/env python3
"""Cargo dependency caches: keys, unit reports, pruning, and fuzzing of the readers.

``scripts/cargo_cache.py`` decides what a saved cache carries forward from
the units Cargo reports in a job and the crates the lockfiles list. Neither
is pull request content (caches are saved only on ``main``), but what the
readers return decides what is deleted, so they are replayed and fuzzed
like a boundary. Corpus files are named ``messages__<case>`` (recorded Cargo
message streams) or ``lock__<case>`` (lockfiles).
"""

from __future__ import annotations

import importlib.util
import io
import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from types import ModuleType
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
CORPUS = Path(__file__).resolve().parent / "cargo_cache_corpus"


def _load(name: str, path: Path) -> ModuleType:
    """Import a script that is not on the module path."""
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise RuntimeError(path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


cc = _load("cargo_cache", ROOT / "scripts" / "cargo_cache.py")

HASH = {
    "serde": "24c80cce7859ab45",
    "serde_build": "dc2597a2aae8c6eb",
    "serde_run": "6d0b11390a6b9f5d",
}


def oracle_units(data: bytes) -> set[str]:
    """An independent reading of a message stream: unit directories of dependency messages.

    Each line is decoded on its own; only an object whose ``reason`` is one
    of the two unit messages and whose ``package_id`` is a non-empty string
    not starting with ``path+`` counts. Its string paths are split on both
    separators, and the directory is the prefix up to the last
    ``build/<non-empty>/<16 lowercase hex>``.
    """
    out: set[str] = set()
    for raw in data.split(b"\n"):
        raw = raw.strip()
        if not raw.startswith(b"{"):
            continue
        try:
            value = json.loads(raw)
        except Exception:
            continue
        if type(value) is not dict:
            continue
        reason = value.get("reason")
        if reason == "compiler-artifact":
            paths = value.get("filenames")
        elif reason == "build-script-executed":
            paths = [value.get("out_dir")]
        else:
            continue
        package = value.get("package_id")
        if type(package) is not str or package == "" or package[:5] == "path+":
            continue
        if type(paths) is not list:
            continue
        for path in paths:
            if type(path) is not str or path == "" or "\0" in path:
                continue
            path = os.path.normcase(os.path.normpath(path))
            pieces = path.replace("\\", "/").split("/")
            found = None
            for i in range(1, len(pieces) - 2):
                tail = pieces[i + 2]
                hexish = len(tail) == 16 and all(c in "0123456789abcdef" for c in tail)
                if pieces[i] == "build" and pieces[i + 1] != "" and hexish:
                    found = i
            if found is not None:
                length = len("/".join(pieces[: found + 3]))
                out.add(os.path.normcase(os.path.normpath(path[:length])))
    return out


def oracle_lock(data: bytes) -> set[tuple[str, str]] | None:
    """An independent reading of a lockfile's registry crates; ``None`` when it must be refused."""
    try:
        lock = tomllib.loads(data.decode("utf-8"))
    except Exception:
        return None
    if type(lock.get("package")) is not list:
        return None
    out = set()
    for entry in lock["package"]:
        if type(entry) is not dict:
            return None
        source = entry.get("source")
        if type(source) is not str or not (source.startswith("registry+") or source.startswith("sparse+")):
            continue
        name, version = entry.get("name"), entry.get("version")
        if type(name) is not str or type(version) is not str or not name or not version:
            return None
        if any(sep in name + version for sep in "/\\"):
            return None
        out.add((name, version))
    return out


def kept_from(data: bytes) -> set[str]:
    return {d for d in map(cc.unit_dir, cc.parse_units(data).paths) if d is not None}


class KeyTests(unittest.TestCase):
    """What a key covers."""

    def test_env_digest_covers_the_compiler_environment_only(self) -> None:
        base = {"RUSTFLAGS": "-D warnings", "HOME": "/home/runner", "CI_BUILD_PLAN_DEBUG": "abc"}
        digest = cc.env_digest(base, "rustc 1.100.1")
        for same in ({"HOME": "/elsewhere"}, {"CI_BUILD_PLAN_DEBUG": "def"}, {"CARGO_TERM_QUIET": ""}, {cc.UNITS_DIR_ENV: "/tmp/u"}):
            with self.subTest(same=same):
                self.assertEqual(digest, cc.env_digest({**base, **same}, "rustc 1.100.1"))
        for change in ({"RUSTFLAGS": "-C opt-level=1"}, {"CARGO_PROFILE_RELEASE_LTO": "thin"}, {"CC": "clang"}, {"CFLAGS_x86_64": "-O2"}):
            with self.subTest(change=change):
                self.assertNotEqual(digest, cc.env_digest({**base, **change}, "rustc 1.100.1"))
        self.assertNotEqual(digest, cc.env_digest(base, "rustc 1.101.0"))
        # Quiet output compiles the same units, and "false" keeps its digest.
        loud, quiet = ({**base, "CARGO_TERM_QUIET": value} for value in ("false", "true"))
        self.assertEqual(cc.env_digest(loud, ""), cc.env_digest(quiet, ""))
        self.assertNotEqual(cc.env_digest(loud, ""), cc.env_digest(base, ""))
        # Encoded per variable, so a value can't pose as another variable.
        self.assertNotEqual(cc.env_digest({"RUSTA": '1", "RUSTB": "2'}, ""), cc.env_digest({"RUSTA": "1", "RUSTB": "2"}, ""))

    def test_contents_digest_covers_files_and_listed_values(self) -> None:
        files = {"Cargo.lock": b"a", "fuzz/Cargo.toml": b"b"}
        plan = {"CI_BUILD_PLAN_DEBUG": "abc"}
        digest = cc.contents_digest(files, plan)
        self.assertEqual(digest, cc.contents_digest(dict(reversed(files.items())), plan))
        self.assertNotEqual(digest, cc.contents_digest({**files, "fuzz/Cargo.toml": b"c"}, plan))
        self.assertNotEqual(digest, cc.contents_digest({"Cargo.lock": b"a", "fuzz/Cargo.tom": b"b"}, plan))
        self.assertNotEqual(digest, cc.contents_digest(files, {"CI_BUILD_PLAN_DEBUG": "abd"}))
        self.assertNotEqual(digest, cc.contents_digest(files, {}))
        with mock.patch.object(cc, "RECORDING_REVISION", "next"):
            self.assertNotEqual(digest, cc.contents_digest(files, plan))

    def test_plan_files_join_the_key_files(self) -> None:
        plan = "scripts/docs-markdown.py"
        files = cc._key_files(cc.ROOT, [plan])
        self.assertEqual(files[plan], (cc.ROOT / plan).read_bytes())
        self.assertEqual({k: v for k, v in files.items() if k != plan}, cc._key_files(cc.ROOT))
        with self.assertRaisesRegex(cc.CacheError, "plan file scripts/gone.py does not exist"):
            cc._key_files(cc.ROOT, ["scripts/gone.py"])

    def test_key_shape(self) -> None:
        key = cc.cache_key("debug-tests", "Windows", "X64", "e" * 16, "f" * 16)
        self.assertEqual(key.key, f"cargo-v1-debug-tests-Windows-X64-{'e' * 16}-{'f' * 16}")
        self.assertEqual(key.restore_prefix, f"cargo-v1-debug-tests-Windows-X64-{'e' * 16}-")
        self.assertTrue(key.key.startswith(key.restore_prefix))
        self.assertEqual(key.any_prefix, "cargo-v1-debug-tests-Windows-X64-")
        self.assertTrue(key.restore_prefix.startswith(key.any_prefix))
        self.assertEqual(key.legacy_prefix, "v0-rust-debug-tests-Windows_NT-x64-")
        self.assertEqual(cc.cache_key("debug", "macOS", "ARM64", "e", "f").legacy_prefix, "v0-rust-debug-Darwin-arm64-")
        self.assertEqual(cc.cache_key("lint", "Linux", "X64", "e", "f").legacy_prefix, "v0-rust-lint-Linux-x64-")
        for bad in (("Debug", "Linux", "X64"), ("debug", "Linux x", "X64"), ("debug", "Linux", "X-64"), ("", "Linux", "X64")):
            with self.subTest(bad=bad), self.assertRaises(cc.CacheError):
                cc.cache_key(*bad, "e" * 16, "f" * 16)

    def test_paths(self) -> None:
        home = Path("/home/runner/.cargo")
        self.assertEqual(
            cc.cache_paths(home, "target"),
            ["/home/runner/.cargo/registry/index", "/home/runner/.cargo/registry/cache", "target"],
        )
        # The previous action's list, exactly, or GitHub can't match its caches.
        self.assertEqual(
            cc.legacy_paths(home, Path("/home/runner/work/bookclerk/bookclerk")),
            [
                "/home/runner/.cargo/bin",
                "/home/runner/.cargo/.crates.toml",
                "/home/runner/.cargo/.crates2.json",
                "/home/runner/.cargo/registry",
                "/home/runner/.cargo/git",
                "/home/runner/work/bookclerk/bookclerk/target",
            ],
        )

    def test_this_checkout_has_a_key(self) -> None:
        files = cc._key_files(ROOT)
        self.assertIn("Cargo.lock", files)
        self.assertIn("rust-toolchain.toml", files)
        self.assertIn(".cargo/config.toml", files)
        self.assertTrue(all(name.endswith(("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "config.toml")) for name in files))


class ReportingArgvTests(unittest.TestCase):
    """Which commands report units, and where the flag goes."""

    ALIASES = {
        "build-app": ["run", "-p", "bookclerk-dev", "--", "build-app"],
        "check-plugin-host": ["check", "-p", "bookclerk-plugin-host", "--no-default-features"],
        "loop": ["loop"],
    }
    FLAG = "--message-format=json-render-diagnostics"

    def test_builds(self) -> None:
        self.assertEqual(cc.reporting_argv(["cargo", "build", "-p", "a"], {}), ["cargo", "build", "-p", "a", self.FLAG])
        self.assertEqual(
            cc.reporting_argv(["cargo", "test", "--doc", "--", "--nocapture"], {}),
            ["cargo", "test", "--doc", self.FLAG, "--", "--nocapture"],
        )

    def test_nextest_builds_report_through_cargo(self) -> None:
        flag = "--cargo-message-format=json-render-diagnostics"
        self.assertEqual(
            cc.reporting_argv(["cargo", "nextest", "archive", "--tests", "--archive-file", "a.tar.zst"], {}),
            ["cargo", "nextest", "archive", flag, "--tests", "--archive-file", "a.tar.zst"],
        )
        self.assertEqual(
            cc.reporting_argv(["cargo", "nextest", "run", "--workspace", "--", "--skip", "x"], {}),
            ["cargo", "nextest", "run", flag, "--workspace", "--", "--skip", "x"],
        )

    def test_aliases_expand(self) -> None:
        self.assertEqual(
            cc.reporting_argv(["cargo", "build-app", "--release", "--platform"], self.ALIASES),
            ["cargo", "run", "-p", "bookclerk-dev", self.FLAG, "--", "build-app", "--release", "--platform"],
        )
        self.assertEqual(
            cc.reporting_argv(["cargo", "check-plugin-host"], self.ALIASES),
            ["cargo", "check", "-p", "bookclerk-plugin-host", "--no-default-features", self.FLAG],
        )
        self.assertIsNone(cc.reporting_argv(["cargo", "loop"], self.ALIASES))

    def test_left_alone(self) -> None:
        for argv in (
            ["cargo", "fmt", "--check"],
            ["cargo", "nextest", "run", "--archive-file", "t.tar.zst", "--workspace-remap", "."],
            ["cargo", "nextest", "run", "--archive-file=t.tar.zst"],
            ["cargo", "nextest", "run", "--cargo-message-format=json"],
            ["cargo", "nextest", "show-config", "test-groups"],
            ["cargo", "nextest"],
            ["cargo", "llvm-cov", "show-env"],
            ["cargo", "build", "--message-format=json"],
            ["cargo", "build", "--message-format", "short"],
            ["scripts/generate-api-docs.sh", "--all"],
            ["cargo"],
        ):
            with self.subTest(argv=argv):
                self.assertIsNone(cc.reporting_argv(argv, self.ALIASES))
        # A program argument named like the flag is the program's.
        self.assertEqual(
            cc.reporting_argv(["cargo", "run", "--", "--message-format=x"], {}),
            ["cargo", "run", self.FLAG, "--", "--message-format=x"],
        )

    def test_repository_aliases_are_read(self) -> None:
        aliases = cc._aliases(ROOT)
        self.assertEqual(aliases["build-app"][:3], ["run", "-p", "bookclerk-dev"])
        self.assertEqual(
            cc.reporting_argv(["cargo", "install-platform", "--skip-build"], aliases)[:5],
            ["cargo", "run", "-p", "bookclerk-dev", self.FLAG],
        )


class RunReportingTests(unittest.TestCase):
    """A command's unit messages go to the log; everything else to stdout."""

    def _fake_cargo(self, root: Path) -> Path:
        script = root / "bin" / "cargo"
        script.parent.mkdir()
        script.write_text(
            "#!/usr/bin/env python3\n"
            "import json, os, sys\n"
            "print('argv', ' '.join(sys.argv[1:]))\n"
            "print('format', os.environ.get('CI_CARGO_MESSAGE_FORMAT', '-'))\n"
            "print(json.dumps({'reason': 'compiler-artifact', 'package_id': 'registry+x#a@1',"
            " 'filenames': ['/t/debug/build/a/0123456789abcdef/out/liba.rlib']}, separators=(',', ':')))\n"
            "print(json.dumps({'reason': 'build-finished', 'success': True}, separators=(',', ':')))\n"
            "sys.exit(3)\n",
            encoding="utf-8",
        )
        script.chmod(0o755)
        return script

    def _run(self, argv: list[str], env: dict[str, str]) -> tuple[int, str]:
        buffer = io.BytesIO()
        stdout = io.TextIOWrapper(buffer, encoding="utf-8")
        with mock.patch.object(sys, "stdout", stdout):
            code = cc.run_reporting(argv, ROOT, env, ROOT)
            stdout.flush()
        return code, buffer.getvalue().decode()

    @unittest.skipIf(os.name == "nt", "the fake cargo is a POSIX script")
    def test_records_units_and_echoes_the_rest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cargo = self._fake_cargo(root)
            units = root / "units"
            code, out = self._run([str(cargo), "build", "-p", "a"], {**os.environ, cc.UNITS_DIR_ENV: str(units)})
            self.assertEqual(code, 3)
            self.assertIn(f"argv build -p a {ReportingArgvTests.FLAG}\n", out)
            self.assertIn("format json-render-diagnostics\n", out)
            self.assertNotIn("reason", out)
            log = (units / "units.jsonl").read_bytes()
            self.assertEqual(log.count(b"\n"), 1)
            self.assertEqual(kept_from(log), {os.path.normcase(os.path.normpath("/t/debug/build/a/0123456789abcdef"))})
            self.assertEqual(list(units.glob(f"{cc.INCOMPLETE_MARKER}-*")), [])

    @unittest.skipIf(os.name == "nt", "the fake cargo is a POSIX script")
    def test_a_process_left_running_does_not_hold_the_run(self) -> None:
        import time

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "cargo"
            script.write_text("#!/bin/sh\necho started\nsleep 30 &\nexit 0\n", encoding="utf-8")
            script.chmod(0o755)
            env = {**os.environ, cc.UNITS_DIR_ENV: str(root / "units")}
            started = time.monotonic()
            with mock.patch.object(cc, "PIPE_DRAIN_SECONDS", 1):
                code, out = self._run([str(script), "fmt"], env)
            self.assertEqual(code, 0)
            self.assertIn("started", out)
            self.assertLess(time.monotonic() - started, 20)
            self.assertEqual(len(list((root / "units").glob(f"{cc.INCOMPLETE_MARKER}-*"))), 1)

    @unittest.skipIf(os.name == "nt", "the fake cargo is a POSIX script")
    def test_a_failed_recording_keeps_reading_and_marks_the_report(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "cargo"
            line = '{"reason":"compiler-artifact","package_id":"registry+x#a@1","filenames":[]}'
            # More than a pipe holds, then plain output the run must still echo.
            script.write_text(
                f"#!/bin/sh\ni=0\nwhile [ $i -lt 4000 ]; do echo '{line}'; i=$((i+1)); done\necho done\n",
                encoding="utf-8",
            )
            script.chmod(0o755)
            units = root / "units"
            env = {**os.environ, cc.UNITS_DIR_ENV: str(units)}

            class FullDisk(io.BytesIO):
                """A log whose writes fail as on a full disk."""

                def write(self, data: object) -> int:
                    """Fails every write with ``ENOSPC``."""
                    raise OSError(28, "No space left on device")

            with mock.patch.object(cc, "open", create=True, return_value=FullDisk()):
                code, out = self._run([str(script), "fmt"], env)
            self.assertEqual(code, 0)
            self.assertIn("done\n", out)
            self.assertIn("will not save its cache", out)
            self.assertEqual(len(list(units.glob(f"{cc.INCOMPLETE_MARKER}-*"))), 1)

    @unittest.skipIf(os.name == "nt", "the fake cargo is a POSIX script")
    def test_a_failed_log_close_leaves_the_report_marked(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cargo = self._fake_cargo(root)
            units = root / "units"
            env = {**os.environ, cc.UNITS_DIR_ENV: str(units)}

            class FailingClose(io.BytesIO):
                """A log whose final flush fails as on a full disk."""

                def __exit__(self, *exc: object) -> None:
                    """Fails the close with ``ENOSPC``."""
                    raise OSError(28, "No space left on device")

            with mock.patch.object(cc, "open", create=True, return_value=FailingClose()):
                with self.assertRaises(OSError):
                    self._run([str(cargo), "build"], env)
            self.assertEqual(len(list(units.glob(f"{cc.INCOMPLETE_MARKER}-*"))), 1)

    def test_an_incomplete_report_saves_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            units = Path(tmp) / "units"
            units.mkdir()
            (units / "units.jsonl").write_bytes(
                b'{"reason":"compiler-artifact","package_id":"registry+x#a@1",'
                b'"filenames":["/t/debug/build/a/0123456789abcdef/out/liba.rlib"]}\n'
            )
            (units / f"{cc.INCOMPLETE_MARKER}-abc").touch()
            output = Path(tmp) / "output"
            buffer = io.StringIO()
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}), mock.patch.object(sys, "stdout", buffer):
                code = cc.main(["prune", "--units", str(units), "--target", str(Path(tmp) / "missing")])
            self.assertEqual(code, 0)
            self.assertEqual(output.read_text(encoding="utf-8"), "save=false\n")
            self.assertIn("incomplete", buffer.getvalue())

    @unittest.skipIf(os.name == "nt", "the fake cargo is a POSIX script")
    def test_without_a_units_directory_runs_as_is(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cargo = self._fake_cargo(Path(tmp))
            env = {k: v for k, v in os.environ.items() if k not in (cc.UNITS_DIR_ENV, cc.MESSAGE_FORMAT_ENV)}
            with mock.patch("subprocess.run") as run:
                run.return_value.returncode = 0
                self.assertEqual(cc.run_reporting([str(cargo), "build"], ROOT, env, ROOT), 0)
            self.assertEqual(run.call_args.args[0], [str(cargo), "build"])


class ReaderReplayTests(unittest.TestCase):
    """Corpus replay against the oracles."""

    def test_probe_stream(self) -> None:
        data = (CORPUS / "messages__probe").read_bytes()
        kept = kept_from(data)
        self.assertEqual(kept, oracle_units(data))
        norm = lambda p: os.path.normcase(os.path.normpath(p))  # noqa: E731
        self.assertIn(norm(f"/work/probe/target/debug/build/serde/{HASH['serde']}"), kept)
        self.assertIn(norm(f"/work/probe/target/debug/build/serde/{HASH['serde_build']}"), kept)
        self.assertIn(norm(f"/work/probe/target/debug/build/serde/{HASH['serde_run']}"), kept)
        # The workspace's own package is never carried forward.
        self.assertFalse([d for d in kept if "/build/probe/" in d.replace("\\", "/")])

    def test_windows_stream(self) -> None:
        data = (CORPUS / "messages__windows").read_bytes()
        kept = kept_from(data)
        self.assertEqual(kept, oracle_units(data))
        self.assertEqual(len(kept), len(kept_from((CORPUS / "messages__probe").read_bytes())))

    def test_mixed_stream(self) -> None:
        data = (CORPUS / "messages__mixed").read_bytes()
        units = cc.parse_units(data)
        kept = {d for d in map(cc.unit_dir, units.paths) if d is not None}
        self.assertEqual(kept, oracle_units(data))
        norm = lambda p: os.path.normcase(os.path.normpath(p))  # noqa: E731
        self.assertIn(norm("/work/probe/target/release/build/x/2222222222222222"), kept)
        self.assertNotIn(norm("/work/probe/target/debug/build/probe/1111111111111111"), kept)

    def test_nothing_reported_is_refused(self) -> None:
        for data in (b"", b"running 1 test\n", b'{"reason":"compiler-artifact","package_id":"path+file:///w#0.1.0","filenames":["/w/target/debug/build/w/0123456789abcdef/out/w"]}\n'):
            with self.subTest(data=data), self.assertRaises(cc.CacheError):
                cc.kept_units(cc.parse_units(data))
        # Reported, but in a layout this script doesn't know.
        old_layout = b'{"reason":"compiler-artifact","package_id":"registry+x#a@1","filenames":["/w/target/debug/deps/liba-0123456789abcdef.rlib"]}\n'
        with self.assertRaises(cc.CacheError):
            cc.kept_units(cc.parse_units(old_layout))

    def test_lockfiles(self) -> None:
        for path in sorted(CORPUS.glob("lock__*")):
            data = path.read_bytes()
            expected = oracle_lock(data)
            with self.subTest(case=path.name):
                if expected is None:
                    with self.assertRaises(cc.CacheError):
                        cc.lock_crates(data)
                else:
                    self.assertEqual(cc.lock_crates(data), expected)
        self.assertEqual(
            cc.lock_crates((CORPUS / "lock__typical").read_bytes()),
            {("serde", "1.0.230"), ("Inflector", "0.11.4"), ("sparse-only", "2.0.0")},
        )

    def test_repository_lockfile(self) -> None:
        crates = cc.lock_crates((ROOT / "Cargo.lock").read_bytes())
        self.assertGreater(len(crates), 100)
        self.assertEqual(crates, oracle_lock((ROOT / "Cargo.lock").read_bytes()))


class ReaderFuzzTests(unittest.TestCase):
    """Seeded mutation fuzzing: the readers agree with the oracles or refuse."""

    VALUES: tuple[object, ...] = (None, True, 0, -1, 1.5, "", "path+file:///x#1", "build", "0123456789abcdef", [], {}, ["/a/build/b/0123456789abcdef/c"])

    def mutate_json(self, rng: random.Random, node: object) -> object:
        if isinstance(node, dict) and node and rng.random() < 0.75:
            key = rng.choice(list(node))
            out = dict(node)
            if rng.random() < 0.2:
                del out[key]
            else:
                out[key] = self.mutate_json(rng, node[key])
            return out
        if isinstance(node, list) and node and rng.random() < 0.75:
            out = list(node)
            i = rng.randrange(len(out))
            out[i] = self.mutate_json(rng, out[i])
            return out
        if isinstance(node, str) and node and rng.random() < 0.5:
            i = rng.randrange(len(node))
            return node[:i] + rng.choice("0159aZ-/\\·é") + node[i + 1 :]
        return rng.choice(self.VALUES)

    def mutate_bytes(self, rng: random.Random, raw: bytes) -> bytes:
        data = bytearray(raw)
        for _ in range(rng.randint(1, 6)):
            pos = rng.randint(0, len(data))
            op = rng.random()
            if op < 0.4:
                data[pos:pos] = bytes([rng.choice(b'{}[]",:0aA/\\\n \xff')])
            elif op < 0.7 and data:
                del data[min(pos, len(data) - 1)]
            elif data:
                data[min(pos, len(data) - 1)] = rng.randrange(256)
        return bytes(data)

    def test_message_byte_mutations(self) -> None:
        rng = random.Random(20261214)
        seeds = [p.read_bytes() for p in sorted(CORPUS.glob("messages__*"))]
        for _ in range(1500):
            data = self.mutate_bytes(rng, rng.choice(seeds))
            self.assertEqual(kept_from(data), oracle_units(data), data[:200])

    def test_message_structural_mutations(self) -> None:
        rng = random.Random(1834)
        lines = [json.loads(line) for p in sorted(CORPUS.glob("messages__*")) for line in p.read_text().splitlines() if line.startswith('{"reason"')]
        for _ in range(3000):
            node = rng.choice(lines)
            for _ in range(rng.randint(1, 3)):
                node = self.mutate_json(rng, node)
            data = json.dumps(node).encode() + b"\n"
            self.assertEqual(kept_from(data), oracle_units(data), data[:200])

    def test_lock_mutations(self) -> None:
        rng = random.Random(4)
        seeds = [p.read_bytes() for p in sorted(CORPUS.glob("lock__*"))]
        for _ in range(1500):
            data = self.mutate_bytes(rng, rng.choice(seeds))
            expected = oracle_lock(data)
            if expected is None:
                with self.assertRaises(cc.CacheError):
                    cc.lock_crates(data)
            else:
                self.assertEqual(cc.lock_crates(data), expected)


class PruneTests(unittest.TestCase):
    """Pruning keeps exactly the reported units."""

    def _tree(self, root: Path) -> Path:
        target = root / "target"
        files = [
            "CACHEDIR.TAG",
            ".rustc_info.json",
            "debug/.cargo-lock",
            f"debug/build/serde/{HASH['serde']}/out/libserde-{HASH['serde']}.rlib",
            f"debug/build/serde/{HASH['serde']}/fingerprint/lib-serde",
            "debug/build/serde/aaaaaaaaaaaaaaaa/out/libserde-aaaaaaaaaaaaaaaa.rlib",
            "debug/build/probe/bbbbbbbbbbbbbbbb/out/probe",
            "debug/build/gone/cccccccccccccccc/fingerprint/lib-gone",
            "debug/probe",
            "debug/probe.d",
            "debug/incremental/probe-1/s-1/dep-graph.bin",
            "debug/deps/libold-dddddddddddddddd.rlib",
            "doc/probe/index.html",
            "nextest/archive.tar.zst",
            "doc-ci/CACHEDIR.TAG",
            "doc-ci/debug/.cargo-build-lock",
            "doc-ci/debug/build/serde/eeeeeeeeeeeeeeee/out/libserde-eeeeeeeeeeeeeeee.rmeta",
            "doc-ci/debug/build/serde/ffffffffffffffff/out/libserde-ffffffffffffffff.rmeta",
            "doc-ci/doc/probe/index.html",
            "x86_64-pc-windows-gnu/debug/.cargo-lock",
            "x86_64-pc-windows-gnu/debug/build/serde/1111111111111111/out/libserde.rlib",
        ]
        for name in files:
            path = target / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"x")
        return target

    def _listing(self, target: Path) -> list[str]:
        return sorted(p.relative_to(target).as_posix() for p in target.rglob("*") if p.is_file())

    def test_prune(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = self._tree(root)
            kept = {
                cc._norm(str(target / "debug/build/serde" / HASH["serde"])),
                cc._norm(str(target / "doc-ci/debug/build/serde/eeeeeeeeeeeeeeee")),
            }
            stats = cc.prune_target(target, kept, workspace=root)
            self.assertEqual(
                self._listing(target),
                [
                    ".rustc_info.json",
                    "CACHEDIR.TAG",
                    f"debug/build/serde/{HASH['serde']}/fingerprint/lib-serde",
                    f"debug/build/serde/{HASH['serde']}/out/libserde-{HASH['serde']}.rlib",
                    "doc-ci/CACHEDIR.TAG",
                    "doc-ci/debug/build/serde/eeeeeeeeeeeeeeee/out/libserde-eeeeeeeeeeeeeeee.rmeta",
                ],
            )
            self.assertEqual(stats.kept_units, 2)
            self.assertEqual(stats.removed_units, 5)
            self.assertFalse((target / "debug/build/gone").exists())

    def test_either_marker_is_enough(self) -> None:
        for marker in cc.TARGET_MARKERS:
            with self.subTest(missing=marker), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                target = self._tree(root)
                (target / marker).unlink()
                self.assertEqual(cc.prune_target(target, set(), workspace=root).kept_units, 0)

    @unittest.skipUnless(shutil.which("cargo"), "needs cargo")
    def test_cargo_marks_a_directory_it_did_not_create(self) -> None:
        """A job may put its own files under ``target/`` before its first build."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "probe"
            (root / "src").mkdir(parents=True)
            (root / "src/lib.rs").write_text("", encoding="utf-8")
            (root / "Cargo.toml").write_text('[package]\nname = "probe"\nversion = "0.1.0"\n', encoding="utf-8")
            target = root / "target"
            (target / "tools").mkdir(parents=True)
            command = ["cargo", "build", "--quiet", "--offline", "--target-dir", str(target)]
            subprocess.run(command, cwd=root, check=True)
            cc.prune_target(target, set(), workspace=root)
            self.assertFalse((target / "tools").exists())

    def test_refusals(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = self._tree(root)
            for marker in cc.TARGET_MARKERS:
                (target / marker).unlink()
            with self.assertRaisesRegex(cc.CacheError, "not a Cargo target directory"):
                cc.prune_target(target, set(), workspace=root)
            for protected in (Path("/"), Path.home(), root):
                with self.subTest(path=protected), self.assertRaises(cc.CacheError):
                    cc.prune_target(protected, set(), workspace=root)
            self.assertTrue((target / "debug/probe").exists())

    def test_registry(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / ".cargo"
            files = [
                "registry/cache/index.crates.io-1/serde-1.0.230.crate",
                "registry/cache/index.crates.io-1/serde-1.0.229.crate",
                "registry/cache/index.crates.io-1/gone-0.1.0.crate",
                "registry/index/index.crates.io-1/config.json",
                "registry/index/index.crates.io-1/.cache/se/rd/serde",
                "registry/index/index.crates.io-1/.cache/go/ne/gone",
                "registry/index/index.crates.io-1/.cache/in/fl/inflector",
            ]
            for name in files:
                (home / name).parent.mkdir(parents=True, exist_ok=True)
                (home / name).write_bytes(b"x")
            stats = cc.PruneStats()
            cc.prune_registry(home, {("serde", "1.0.230"), ("Inflector", "0.11.4")}, stats)
            left = sorted(p.relative_to(home).as_posix() for p in home.rglob("*") if p.is_file())
            self.assertEqual(
                left,
                [
                    "registry/cache/index.crates.io-1/serde-1.0.230.crate",
                    "registry/index/index.crates.io-1/.cache/in/fl/inflector",
                    "registry/index/index.crates.io-1/.cache/se/rd/serde",
                    "registry/index/index.crates.io-1/config.json",
                ],
            )
            self.assertEqual((stats.kept_crates, stats.removed_crates), (1, 2))
            self.assertFalse((home / "registry/index/index.crates.io-1/.cache/go").exists())


if __name__ == "__main__":
    unittest.main()
