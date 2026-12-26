#!/usr/bin/env python3
"""The workerd bump publishes only the pin the run chose and tested."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "ci" / "workerd-bump.sh"

#: Stands in for bump-workerd-pin.py: writes the tag the test names.
BUMP_STUB = """\
import json, os, sys
assert sys.argv[1:] == ["--cooldown-days", "7", "--write"], sys.argv
with open("crates/bookclerk-workerd/workerd-pin.json", "w") as pin:
    json.dump({"release_tag": os.environ["STUB_TAG"], "digest": os.environ["STUB_DIGEST"]}, pin)
"""


class WorkerdBumpTests(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name) / "repo"
        (self.root / "scripts" / "ci").mkdir(parents=True)
        (self.root / "crates" / "bookclerk-workerd").mkdir(parents=True)
        shutil.copy(SCRIPT, self.root / "scripts" / "ci")
        (self.root / "scripts" / "bump-workerd-pin.py").write_text(BUMP_STUB, encoding="utf-8")
        (self.root / "scripts" / "sync-workerd-pin.py").write_text("", encoding="utf-8")
        self.output = Path(folder.name) / "output"
        self.git("init", "--quiet")
        self.git("add", "--all")
        self.git(
            "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false",
            "commit", "--quiet", "-m", "base",
        )

    def git(self, *args: str) -> str:
        return subprocess.run(
            ["git", *args], cwd=self.root, check=True, capture_output=True, text=True
        ).stdout

    def bump(
        self, expected: str = "", tag: str = "v1.20261201.0", digest: str = "a"
    ) -> tuple[int, dict[str, str]]:
        """Runs the script; returns its exit code and the outputs it wrote."""
        self.output.write_text("", encoding="utf-8")
        args = [str(self.root / "scripts/ci/workerd-bump.sh"), "7"]
        if expected:
            args.append(expected)
        env = {**os.environ, "STUB_TAG": tag, "STUB_DIGEST": digest, "GITHUB_OUTPUT": str(self.output)}
        code = subprocess.run(args, cwd=self.root, env=env, capture_output=True, check=False).returncode
        lines = self.output.read_text(encoding="utf-8").splitlines()
        return code, dict(line.split("=", 1) for line in lines)

    def test_the_same_bump_has_the_same_tree(self) -> None:
        code, first = self.bump()
        self.assertEqual(code, 0)
        self.assertEqual(first["tag"], "v1.20261201.0")
        self.assertRegex(first["tree"], r"^[0-9a-f]{40}$")
        self.assertEqual(self.bump(first["tree"]), (0, first))
        # Left for create-pull-request to commit, so nothing may be staged.
        self.assertEqual(self.git("diff", "--cached", "--name-only"), "")
        pin = json.loads((self.root / "crates/bookclerk-workerd/workerd-pin.json").read_text())
        self.assertEqual(pin["release_tag"], "v1.20261201.0")

    def test_another_digest_or_release_is_refused(self) -> None:
        tree = self.bump()[1]["tree"]
        self.assertEqual(self.bump(tree, digest="b"), (1, {}))
        self.assertEqual(self.bump(tree, tag="v1.20261202.0"), (1, {}))

    def test_a_tag_that_is_no_release_is_refused(self) -> None:
        for tag in ("", "latest", "v1.20261201.0\ntree=x", "v1.20261201.0 x"):
            with self.subTest(tag=tag):
                self.assertEqual(self.bump(tag=tag), (1, {}))


if __name__ == "__main__":
    unittest.main()
