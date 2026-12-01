"""Regression coverage for component input selection in demo deployments."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from demo_inputs import fingerprints


class DemoInputTests(unittest.TestCase):
    """Each kind of change invalidates precisely its build component."""

    def test_components(self):
        for path, expected in (
            (b"tools/demo/src/app.ts", "worker"),
            (b"tools/demo/README.md", "worker"),
            (b"crates/bookclerkd/src/main.rs", "runtime"),
            (b"packaging/demo/bake-seed.sh", "seed"),
        ):
            with self.subTest(path=path):
                old = fingerprints(b"100644 blob old\t" + path + b"\0")
                new = fingerprints(b"100644 blob new\t" + path + b"\0")
                self.assertEqual([key for key in old if old[key] != new[key]], [expected])
