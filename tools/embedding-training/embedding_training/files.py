"""JSON-lines files, written whole or not at all, and their checksums."""

from __future__ import annotations

import contextlib
import hashlib
import json
import os
import random
from collections.abc import Iterable, Iterator
from pathlib import Path
from typing import Any, TextIO


def read_lines(path: Path, limit: int | None = None) -> Iterator[Any]:
    """Reads a file of one JSON value a line.

    Args:
        path: The file.
        limit: Most lines to read, or None for all.

    Yields:
        Each line's value.
    """
    with path.open(encoding="utf-8") as file:
        for count, line in enumerate(file):
            if count == limit:
                return
            yield json.loads(line)


@contextlib.contextmanager
def replacing(path: Path) -> Iterator[TextIO]:
    """Opens a file to write that takes its name only when it is complete.

    Args:
        path: The file to make or replace.

    Yields:
        The open file. When the block fails, ``path`` stays as it was.
    """
    part = path.with_name(path.name + ".part")
    with part.open("w", encoding="utf-8") as file:
        yield file
    os.replace(part, path)


def write_lines(path: Path, rows: Iterable[Any]) -> int:
    """Writes one JSON value a line.

    Args:
        path: The file to make or replace.
        rows: The values.

    Returns:
        How many were written.
    """
    count = 0
    with replacing(path) as file:
        for row in rows:
            file.write(json.dumps(row, ensure_ascii=False) + "\n")
            count += 1
    return count


def drop_unfinished(path: Path) -> None:
    """Cuts off a last line that was not written to its end.

    For files that a step adds lines to and that it may be stopped in. What
    was on that line is made again.

    Args:
        path: The file; nothing happens when there is none.
    """
    if not path.exists():
        return
    with path.open("rb+") as file:
        end = file.seek(0, os.SEEK_END)
        while end:
            start = max(0, end - 65_536)
            file.seek(start)
            newline = file.read(end - start).rfind(b"\n")
            if newline >= 0:
                file.truncate(start + newline + 1)
                return
            end = start
        file.truncate(0)


def write_json(path: Path, value: Any) -> None:
    """Writes one indented JSON value.

    Args:
        path: The file to make or replace.
        value: The value.
    """
    with replacing(path) as file:
        json.dump(value, file, indent=1, ensure_ascii=False)
        file.write("\n")


def digest(path: Path) -> str:
    """Gives the SHA-256 of a file in hex.

    Args:
        path: The file.

    Returns:
        64 lowercase hex digits.
    """
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def bucket(kind: str, author: str, parts: int) -> int:
    """Puts an author in one of several groups, the same way every time.

    Held-out rows are chosen by author with this, so that no author has books
    on both sides of a split.

    Args:
        kind: Which split, so that two splits are independent.
        author: The author's catalog id.
        parts: How many groups there are.

    Returns:
        The group, from 0.
    """
    head = hashlib.sha256(f"{kind}:{author}".encode()).hexdigest()[:8]
    return int(head, 16) % parts


class Reservoir:
    """Keeps a fair sample of each kind of text while reading a long stream."""

    def __init__(self, most: int, chance: random.Random) -> None:
        """Starts empty.

        Args:
            most: Most texts to keep of one kind.
            chance: The random numbers to use.
        """
        self.most = most
        self.chance = chance
        self.kept: dict[str, list[str]] = {}
        self.seen: dict[str, int] = {}

    def add(self, kind: str, text: str) -> None:
        """Offers one text.

        Args:
            kind: What the sample is fair within, such as a language.
            text: The text.
        """
        kept = self.kept.setdefault(kind, [])
        self.seen[kind] = self.seen.get(kind, 0) + 1
        if len(kept) < self.most:
            kept.append(text)
            return
        place = self.chance.randrange(self.seen[kind])
        if place < self.most:
            kept[place] = text


def manifest(folder: Path) -> dict[str, dict[str, Any]]:
    """Lists what a work folder holds, to keep with a copy of it.

    Args:
        folder: The work folder.

    Returns:
        Each file's size and SHA-256 by its path below the folder. Unfinished
        files and the manifest itself are left out.
    """
    return {
        path.relative_to(folder).as_posix(): {
            "bytes": path.stat().st_size,
            "sha256": digest(path),
        }
        for path in sorted(folder.rglob("*"))
        if path.is_file() and path.suffix != ".part" and path != folder / "manifest.json"
    }


def differences(folder: Path, expected: dict[str, dict[str, Any]]) -> list[str]:
    """Compares a work folder with a manifest.

    Args:
        folder: The work folder.
        expected: What ``manifest`` gave for the original.

    Returns:
        One line for each listed file that is missing or differs. Files that
        the manifest does not list are not looked at.
    """
    problems = []
    for name, entry in expected.items():
        path = folder / name
        if not path.is_file():
            problems.append(f"missing: {name}")
        elif path.stat().st_size != entry["bytes"] or digest(path) != entry["sha256"]:
            problems.append(f"differs: {name}")
    return problems
