#!/usr/bin/env python3
"""Publisher workflow checks its inputs and picks its packaging from Cargo metadata."""

from __future__ import annotations

import json
import os
import subprocess
import unittest
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parents[2]
WORKFLOW = REPO / ".github" / "workflows" / "plugin-publisher-reusable.yml"


def detector_source() -> str:
    """Python that the pack step runs after YAML indentation is removed."""
    doc = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    run = next(
        step["run"]
        for job in doc["jobs"].values()
        for step in job.get("steps") or []
        if step.get("id") == "pack"
    )
    start = run.index("cat <<'PY'\n") + len("cat <<'PY'\n")
    end = run.index("\nPY\n", start)
    return run[start:end] + "\n"


def detect(metadata: dict) -> int:
    proc = subprocess.run(
        ["python3", "-c", detector_source()],
        input=json.dumps(metadata),
        text=True,
        check=False,
    )
    return proc.returncode


class PublisherToolDetectionTests(unittest.TestCase):
    def test_sdk_without_tools_uses_archive_fallback(self) -> None:
        self.assertEqual(detect({"packages": [{"name": "bookclerk-plugin-sdk", "targets": []}]}), 1)

    def test_tools_package_and_binary_use_tools_packaging(self) -> None:
        metadata = {
            "packages": [
                {
                    "name": "bookclerk-plugin-tools",
                    "targets": [{"name": "bookclerk-plugin", "kind": ["bin"]}],
                }
            ]
        }
        self.assertEqual(detect(metadata), 0)

    def test_dependency_name_is_not_tool_detection(self) -> None:
        metadata = {
            "packages": [
                {
                    "name": "bookclerk-plugin-sdk",
                    "dependencies": [{"name": "bookclerk-plugin-tools"}],
                    "targets": [{"name": "bookclerk-plugin", "kind": ["bin"]}],
                }
            ]
        }
        self.assertEqual(detect(metadata), 1)


class PublisherInputTests(unittest.TestCase):
    """The first step refuses any input that is more than a plain word."""

    VALID = {
        "PKG": "bookclerk-plugin-integration-echo",
        "PLUGIN_ID": "echo",
        "KIND": "integration",
        "PLUGIN_TOML": "plugins/echo/plugin.toml",
        "VERSION": "",
        "TOOLCHAIN": "1.100.0",
    }

    def check(self, **changed: str) -> int:
        doc = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
        steps = [step for job in doc["jobs"].values() for step in job.get("steps") or []]
        step = next(step for step in steps if step.get("name") == "Check the inputs")
        self.assertEqual(set(step["env"]), set(self.VALID))
        env = {**os.environ, **self.VALID, **changed}
        return subprocess.run(
            ["bash", "-c", step["run"]], env=env, capture_output=True, check=False
        ).returncode

    def test_plain_words_pass(self) -> None:
        self.assertEqual(self.check(), 0)
        self.assertEqual(self.check(VERSION="1.2.3-rc.1+build", PLUGIN_TOML="./plugin.toml"), 0)

    def test_anything_a_shell_or_option_parser_reads_is_refused(self) -> None:
        for bad in ("--config=x", "$(id)", "a;b", "a b", "a\nb", "a`id`", "'a'", "a\\b", "é"):
            for name in self.VALID:
                with self.subTest(name=name, value=bad):
                    self.assertEqual(self.check(**{name: bad}), 1)
        for name in set(self.VALID) - {"VERSION"}:
            self.assertEqual(self.check(**{name: ""}), 1, name)


if __name__ == "__main__":
    unittest.main()
