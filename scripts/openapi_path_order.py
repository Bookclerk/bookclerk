#!/usr/bin/env python3
"""Check that two OpenAPI documents differ only in the order of their paths.

A change that moves where routes are registered (for example from the
daemon's route table into the crates that own the handlers) changes the
order of ``paths`` in ``crates/bookclerkd/openapi.json``, because the
document lists paths in registration order. This script proves such a change
touched nothing else: every top-level member other than ``paths`` is
byte-equal, the two documents have the same paths, and each path item is
byte-equal (methods, parameters, responses, security, tags and
``x-bookclerk-access`` included).

It also names the tags whose operation order changed, since the rendered Web
API reference lists a tag's operations in path order.

Usage::

    python3 scripts/openapi_path_order.py BEFORE.json AFTER.json

Exit status 0 when only path order differs (or nothing does), 1 otherwise.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from typing import Any

METHODS = ("get", "put", "post", "delete", "options", "head", "patch", "trace")


def canonical(value: Any) -> str:
    """Serialize a JSON value keeping member order, so order changes show.

    Args:
        value: A parsed JSON value.

    Returns:
        Its compact serialization.
    """
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def tag_order(document: dict[str, Any]) -> dict[str, list[str]]:
    """List each tag's operations in document order.

    Args:
        document: A parsed OpenAPI document.

    Returns:
        Tag name mapped to ``"METHOD path"`` entries, in the order the
        reference renders them.
    """
    tags: dict[str, list[str]] = {}
    for path, item in document.get("paths", {}).items():
        for method in METHODS:
            operation = item.get(method)
            if not isinstance(operation, dict):
                continue
            names = operation.get("tags") or ["Other"]
            tags.setdefault(str(names[0]), []).append(f"{method.upper()} {path}")
    return tags


def compare(before: dict[str, Any], after: dict[str, Any]) -> tuple[list[str], list[str]]:
    """Compare two documents that should differ only in path order.

    Args:
        before: The document before the change.
        after: The document after it.

    Returns:
        ``(problems, reordered_tags)``: what differs beyond path order (empty
        when nothing does), and the tags whose operation order changed.
    """
    problems: list[str] = []
    if list(before) != list(after):
        problems.append(f"top-level members differ: {list(before)} != {list(after)}")
    for key in before:
        if key != "paths" and key in after and canonical(before[key]) != canonical(after[key]):
            problems.append(f"top-level member {key!r} differs")
    old_paths = before.get("paths", {})
    new_paths = after.get("paths", {})
    for path in sorted(set(old_paths) - set(new_paths)):
        problems.append(f"path {path} is gone")
    for path in sorted(set(new_paths) - set(old_paths)):
        problems.append(f"path {path} is new")
    for path in sorted(set(old_paths) & set(new_paths)):
        if canonical(old_paths[path]) != canonical(new_paths[path]):
            problems.append(f"path item {path} differs")
    old_tags = tag_order(before)
    new_tags = tag_order(after)
    reordered = sorted(
        tag for tag in old_tags if tag in new_tags and old_tags[tag] != new_tags[tag] and sorted(old_tags[tag]) == sorted(new_tags[tag])
    )
    return problems, reordered


#: The command line, printed when the arguments are wrong.
USAGE = "Usage: python3 scripts/openapi_path_order.py BEFORE.json AFTER.json"


def main(argv: list[str]) -> int:
    """Run the check on two files.

    Args:
        argv: ``[BEFORE, AFTER]``.

    Returns:
        The exit status.
    """
    if len(argv) != 2:
        print(USAGE, file=sys.stderr)
        return 2
    before, after = (json.loads(Path(name).read_text(encoding="utf-8")) for name in argv)
    problems, reordered = compare(before, after)
    for problem in problems:
        print(f"error: {problem}")
    moved = list(before.get("paths", {})) != list(after.get("paths", {}))
    print(f"paths: {len(after.get('paths', {}))}, order {'changed' if moved else 'unchanged'}")
    print("tags whose operation order changed: " + (", ".join(reordered) if reordered else "none"))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
