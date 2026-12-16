#!/usr/bin/env python3
"""openapi_path_order.py: only path order may differ between two documents."""

from __future__ import annotations

import contextlib
import copy
import io
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import openapi_path_order as opo  # noqa: E402

DOCUMENT = {
    "openapi": "3.1.0",
    "info": {"title": "Test API", "version": "1"},
    "paths": {
        "/a": {"get": {"tags": ["Books"], "x-bookclerk-access": "Public."}},
        "/b": {"post": {"tags": ["Books"], "x-bookclerk-access": "Operator."}},
        "/c": {"get": {"tags": ["Users"]}},
    },
    "components": {"schemas": {"Book": {"type": "object"}}},
    "tags": [{"name": "Books"}, {"name": "Users"}],
}


def reordered(document: dict, order: list[str]) -> dict:
    """Copy a document with its paths in another order.

    Args:
        document: The document.
        order: The paths, in the new order.

    Returns:
        The copy.
    """
    out = copy.deepcopy(document)
    out["paths"] = {path: out["paths"][path] for path in order}
    return out


class CompareTests(unittest.TestCase):
    """What the comparison accepts and refuses."""

    def test_identical_documents_pass(self) -> None:
        self.assertEqual(opo.compare(DOCUMENT, copy.deepcopy(DOCUMENT)), ([], []))

    def test_path_order_alone_passes_and_names_the_tag(self) -> None:
        problems, tags = opo.compare(DOCUMENT, reordered(DOCUMENT, ["/b", "/c", "/a"]))
        self.assertEqual(problems, [])
        self.assertEqual(tags, ["Books"])

    def test_a_changed_access_fails(self) -> None:
        after = reordered(DOCUMENT, ["/c", "/a", "/b"])
        after["paths"]["/b"]["post"]["x-bookclerk-access"] = "Public."
        problems, _ = opo.compare(DOCUMENT, after)
        self.assertEqual(problems, ["path item /b differs"])

    def test_a_dropped_or_added_path_fails(self) -> None:
        after = copy.deepcopy(DOCUMENT)
        del after["paths"]["/c"]
        after["paths"]["/d"] = {"get": {}}
        problems, _ = opo.compare(DOCUMENT, after)
        self.assertEqual(problems, ["path /c is gone", "path /d is new"])

    def test_other_members_must_be_byte_equal(self) -> None:
        after = copy.deepcopy(DOCUMENT)
        after["tags"] = [{"name": "Users"}, {"name": "Books"}]
        after["components"]["schemas"]["Book"]["type"] = "string"
        problems, _ = opo.compare(DOCUMENT, after)
        self.assertEqual(problems, ["top-level member 'components' differs", "top-level member 'tags' differs"])

    def test_member_order_inside_a_path_item_counts(self) -> None:
        before = copy.deepcopy(DOCUMENT)
        before["paths"]["/a"] = {"get": {"summary": "x", "tags": ["Books"]}}
        after = copy.deepcopy(DOCUMENT)
        after["paths"]["/a"] = {"get": {"tags": ["Books"], "summary": "x"}}
        problems, _ = opo.compare(before, after)
        self.assertEqual(problems, ["path item /a differs"])


class MainTests(unittest.TestCase):
    """The command line."""

    def test_wrong_arguments_exit_2_with_usage(self) -> None:
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            self.assertEqual(opo.main([]), 2)
        self.assertEqual(stderr.getvalue().strip(), opo.USAGE)


if __name__ == "__main__":
    unittest.main()
