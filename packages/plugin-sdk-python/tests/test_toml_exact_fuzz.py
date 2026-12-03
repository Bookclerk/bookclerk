"""Seeded mutation fuzzing of the exact ``plugin.toml`` reader.

``read_manifest_text`` lexes manifest text itself before ``tomllib`` parses
it, so it is checked against an independent oracle: ``tomllib`` reading the
same text. Every document the oracle accepts must read to the same shape,
the same values and the same date-times (the canonical text the reader keeps
parses back to the oracle's value), or be refused only for a float the
oracle also sees. Every document the oracle refuses must be refused.

The seed corpus is shared with the TypeScript SDK's fuzz test:
``crates/bookclerk-plugin-abi/fixtures/tools/toml-exact-corpus``.
"""

from __future__ import annotations

import datetime as dt
import math
import random
import re
import tomllib
from pathlib import Path
from typing import Any

import pytest

from bookclerk_plugin_sdk._toml_exact import TomlDatetime, read_manifest_text

REPO_ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / "crates" / "bookclerk-plugin-abi").is_dir()
)
"""Repository root, found by a folder it holds (the mutation run moves tests)."""

CORPUS = REPO_ROOT / "crates" / "bookclerk-plugin-abi" / "fixtures" / "tools" / "toml-exact-corpus"
"""Seed documents shared with the TypeScript SDK."""

ITERATIONS = 3000
"""Mutated documents per run."""

ALPHABET = list("\"'#=[]{},.:-+ \n\tTZz0123456789e_") + [
    "1979-05-27",
    "07:32:00",
    "T07:32:00.5Z",
    " 12:00:00",
    "'''",
    '"""',
    "\\",
    "x = ",
    "[vars]\n",
]
"""Fragments a mutation inserts: TOML punctuation and date-time pieces."""

VALUES = [
    "1",
    "-7",
    "2.5",
    "true",
    '"s # = [ 1979-05-27"',
    "'07:00:00'",
    '"""\n12:00:00 ""\n"""',
    "'''it''s 01:02:03'''",
    "1979-05-27",
    "07:32:00",
    "00:00:00.123456789",
    "1979-05-27T07:32:00Z",
    "1979-05-27 07:32:00.5-07:00",
    "1979-05-27t07:32:00z",
    "1979-05-27T07:32:00",
]
"""Scalar values a generated document draws from."""


def _value(rng: random.Random, depth: int) -> str:
    """A random TOML value: a scalar, an array or an inline table.

    Args:
        rng: Seeded generator.
        depth: Nesting left.

    Returns:
        The value's text.
    """
    pick = rng.random()
    if depth > 0 and pick < 0.15:
        items = [_value(rng, depth - 1) for _ in range(rng.randint(0, 3))]
        sep = rng.choice([", ", ",\n  ", " , # 1979-05-27\n  "])
        return "[" + sep.join(items) + "]"
    if depth > 0 and pick < 0.25:
        pairs = [f"k{n} = {_value(rng, depth - 1)}" for n in range(rng.randint(0, 3))]
        return "{ " + ", ".join(pairs) + " }"
    return rng.choice(VALUES)


def _document(rng: random.Random) -> str:
    """A random document whose values all sit under ``[vars]``.

    Args:
        rng: Seeded generator.

    Returns:
        TOML text.
    """
    lines = ["[vars]"]
    for n in range(rng.randint(1, 8)):
        key = rng.choice([f"k{n}", f'"q{n} 12:00:00"', f"'1979-05-{n:02d}'", f"t{n}.d"])
        comment = rng.choice(["", " # 07:32:00 = [", ""])
        lines.append(f"{key} = {_value(rng, 2)}{comment}")
        if rng.random() < 0.15:
            lines.append(f"[vars.sub{n}]")
        if rng.random() < 0.1:
            lines.append(f"[[vars.rows{n}]]")
    return "\n".join(lines) + "\n"


def _mutate(rng: random.Random, text: str) -> str:
    """Apply a few random edits to ``text``.

    Args:
        rng: Seeded generator.
        text: Seed document.

    Returns:
        The edited text.
    """
    for _ in range(rng.randint(1, 4)):
        at = rng.randint(0, len(text))
        op = rng.random()
        if op < 0.4:
            text = text[:at] + rng.choice(ALPHABET) + text[at:]
        elif op < 0.7:
            text = text[:at] + text[at + rng.randint(1, 4) :]
        else:
            text = text[:at] + rng.choice(ALPHABET) + text[at + 1 :]
    return text


def _floats(value: Any, path: tuple[Any, ...] = ()) -> set[tuple[Any, ...]]:
    """Every path in the oracle's parse that holds a float.

    Args:
        value: Oracle value.
        path: Its path.

    Returns:
        The float paths.
    """
    if isinstance(value, float):
        return {path}
    out: set[tuple[Any, ...]] = set()
    items = (
        value.items()
        if isinstance(value, dict)
        else enumerate(value)
        if isinstance(value, list)
        else ()
    )
    for key, item in items:
        out |= _floats(item, (*path, key))
    return out


def _out_of_range(value: Any) -> bool:
    """Whether the oracle's parse holds an integer outside the signed 64-bit range.

    Args:
        value: Oracle value.

    Returns:
        ``True`` when some integer is below ``-2**63`` or above ``2**63 - 1``.
    """
    if isinstance(value, bool):
        return False
    if isinstance(value, int):
        return not -(2**63) <= value < 2**63
    if isinstance(value, dict):
        return any(_out_of_range(v) for v in value.values())
    if isinstance(value, list):
        return any(_out_of_range(v) for v in value)
    return False


def _same(oracle: Any, exact: Any, view: Any, where: str) -> None:
    """Assert the reader's result matches the oracle's at every leaf.

    Args:
        oracle: ``tomllib``'s value.
        exact: The reader's exact value.
        view: The reader's validator view.
        where: Path, for the failure message.
    """
    if isinstance(oracle, dict):
        assert isinstance(exact, dict) and isinstance(view, dict), where
        assert list(oracle) == list(exact) == list(view), where
        for key in oracle:
            _same(oracle[key], exact[key], view[key], f"{where}.{key}")
    elif isinstance(oracle, list):
        assert isinstance(exact, list) and len(exact) == len(oracle) == len(view), where
        for n, item in enumerate(oracle):
            _same(item, exact[n], view[n], f"{where}[{n}]")
    elif isinstance(oracle, (dt.date, dt.time)):
        assert isinstance(exact, TomlDatetime), where
        assert tomllib.loads(f"v = {exact.text}")["v"] == oracle, (where, exact.text)
        assert type(view) is type(oracle), where
        if isinstance(oracle, (dt.datetime, dt.time)):
            assert (view.tzinfo is None) == (oracle.tzinfo is None), where
    elif isinstance(oracle, float) and math.isnan(oracle):
        assert isinstance(exact, float) and math.isnan(exact), where
    else:
        assert type(exact) is type(oracle) and exact == oracle == view, where


def _check(text: str) -> None:
    """Hold ``read_manifest_text`` to the oracle for one document.

    Args:
        text: Candidate document.
    """
    try:
        oracle = tomllib.loads(text)
    except tomllib.TOMLDecodeError:
        with pytest.raises(tomllib.TOMLDecodeError):
            read_manifest_text(text)
        return
    try:
        view, exact = read_manifest_text(text)
    except ValueError as err:
        if re.search(r"` must be between -?\d+ and \d+$", str(err)):
            # A typed field's range (the oracle knows no manifest types).
            return
        if "64-bit integer range" in str(err):
            assert _out_of_range(oracle), (text, err)
            return
        assert "must be an integer, not a float" in str(err), (text, err)
        assert _floats(oracle), (text, err)
        return
    _same(oracle, exact, view, "")


@pytest.mark.parametrize("seed", sorted(p.name for p in CORPUS.glob("*.toml")))
def test_corpus_replays_against_tomllib(seed: str) -> None:
    _check((CORPUS / seed).read_text(encoding="utf-8"))


def test_mutated_documents_match_tomllib() -> None:
    rng = random.Random(0x7011)
    seeds = [p.read_text(encoding="utf-8") for p in sorted(CORPUS.glob("*.toml"))]
    for _ in range(ITERATIONS):
        base = _document(rng) if rng.random() < 0.5 else rng.choice(seeds)
        _check(_mutate(rng, base) if rng.random() < 0.7 else base)
