"""Saves the teachers' vectors of the training books.

A large model reads a million descriptions once; training then reads the
saved vectors, as often as it likes.
"""

from __future__ import annotations

import hashlib
import itertools
import os
from collections.abc import Sequence
from pathlib import Path

import numpy as np

from .card import check_card
from .files import read_lines
from .settings import Environment, Hub, Recipe, SettingsError

#: Rows made between two saves.
BLOCK = 4096

#: Validation books the first stage watches its loss on.
WATCHED = 5120


def vectors_path(environment: Environment, teacher: str, split: str) -> Path:
    """Says where a teacher's vectors are.

    Args:
        environment: Where the work folder is.
        teacher: The teacher's name in the recipe.
        split: ``train`` or ``val``.

    Returns:
        A NumPy file of 16-bit floats, whose rows follow ``<split>.jsonl``.
    """
    return environment.file("teachers", teacher, f"{split}.npy")


def marks(texts: Sequence[str], teacher: Hub, instruction: str) -> np.ndarray:
    """Gives each row a mark that shows what its vector was made from.

    Args:
        texts: The texts, in order.
        teacher: The model.
        instruction: What it was told.

    Returns:
        A 64-bit number for each text, which changes with the text, the
        model, its revision and the instruction.
    """
    told = "\0".join((teacher.repository, teacher.revision, instruction)).encode()
    start = hashlib.blake2b(told, digest_size=8)
    found = np.empty(len(texts), np.uint64)
    for row, text in enumerate(texts):
        mark = start.copy()
        mark.update(b"\0" + text.encode())
        found[row] = int.from_bytes(mark.digest(), "little")
    return found


def check_marks(vectors: Path, wanted: np.ndarray) -> None:
    """Refuses vectors that were made from other texts or by another model.

    Args:
        vectors: The file ``vectors_path`` names.
        wanted: The marks of the rows that will be read, from the first.

    Raises:
        SettingsError: The marks beside the file are missing or differ.
    """
    path = marks_path(vectors)
    saved = np.load(path) if path.exists() else np.empty(0, np.uint64)
    if not np.array_equal(saved[: len(wanted)], wanted):
        raise SettingsError(
            f"{vectors} was made from other books, another model or another instruction;"
            " move it away and run teach, or see trust-vectors if it has no marks"
        )


def marks_path(vectors: Path) -> Path:
    """Says where the marks of a file of vectors are.

    Args:
        vectors: The file ``vectors_path`` names.

    Returns:
        A NumPy file beside it.
    """
    return vectors.with_name(vectors.stem + "-marks.npy")


def rows_done(note: Path) -> int:
    """Reads how far an unfinished file has got.

    Args:
        note: The note beside it.

    Returns:
        Rows that are complete.
    """
    return int(note.read_text(encoding="utf-8")) if note.exists() else 0


def trust_vectors(environment: Environment, recipe: Recipe, teacher: str) -> str:
    """Writes the marks of vectors that were saved without them.

    Nothing shows what such vectors were made from. This takes them to be of
    the books in the work folder, by the recipe's teacher and instruction.
    Vectors that have marks are checked as ever, and their marks stay.

    Args:
        environment: Where the work folder is.
        recipe: The teachers and how many books are trained on.
        teacher: The teacher's name in the recipe.

    Returns:
        A summary with the counts.

    Raises:
        SettingsError: There are no vectors, their number does not fit the
            books, some were never filled in, or their marks differ.
    """
    summary = []
    for split in ("val", "train"):
        path = vectors_path(environment, teacher, split)
        if not path.exists():
            raise SettingsError(f"there is no {path}")
        vectors = np.load(path, mmap_mode="r")
        books = read_lines(environment.file("data", f"{split}.jsonl"))
        texts = [book["text"] for book in itertools.islice(books, len(vectors))]
        more = next(books, None) is not None
        most = recipe.train.books if split == "train" else WATCHED
        if len(texts) < len(vectors) or (more and len(vectors) < most):
            raise SettingsError(f"{path} has {len(vectors)} rows, which does not fit the books")
        made_from = marks(texts, recipe.teachers.models[teacher], recipe.teachers.instruction)
        if marks_path(path).exists():
            check_marks(path, made_from)
            summary.append(f"{split}: {len(texts)} rows had marks")
            continue
        for start in range(0, len(vectors), BLOCK):
            block = vectors[start : start + BLOCK]
            if not (np.isfinite(block).all() and block.any(axis=1).all()):
                raise SettingsError(f"{path} has rows that were never filled in")
        np.save(marks_path(path), made_from)
        summary.append(f"{split}: {len(texts)} rows trusted")
    return f"{teacher}: " + ", ".join(summary)


def teach(environment: Environment, recipe: Recipe, teacher: str) -> str:
    """Makes one teacher's vectors of the training and validation books.

    Can be stopped at any time and goes on where it was.

    Args:
        environment: Where to run and where the work folder is.
        recipe: The teachers and how many books are trained on.
        teacher: The teacher's name in the recipe.

    Returns:
        A summary with the counts.

    Raises:
        SettingsError: There are vectors of other books already.
    """
    from .models import load

    limit = environment.device.busy_mib
    embedder = None
    summary = []
    for split in ("val", "train"):
        path = vectors_path(environment, teacher, split)
        most = recipe.train.books if split == "train" else WATCHED
        books = read_lines(environment.file("data", f"{split}.jsonl"), most)
        texts = [book["text"] for book in books]
        made_from = marks(texts, recipe.teachers.models[teacher], recipe.teachers.instruction)
        summary.append(f"{split}: {len(texts)} rows")
        if path.exists():
            check_marks(path, made_from)
            continue
        check_card(environment.device.train, limit)
        if embedder is None:
            embedder = load(environment, recipe.teachers.models[teacher], half=True)
        part, note = path.with_suffix(".npy.part"), path.with_suffix(".rows")
        shape = (len(texts), embedder.model.get_embedding_dimension())
        done = rows_done(note) if part.exists() else 0
        if done:
            check_marks(path, made_from)
            out = np.load(part, mmap_mode="r+")
            if out.shape != shape:
                raise ValueError(f"{part} was made from other books; move it away")
        else:
            np.save(marks_path(path), made_from)
            out = np.lib.format.open_memmap(part, "w+", np.float16, shape)
        while done < len(texts):
            check_card(environment.device.train, limit)
            block = texts[done : done + BLOCK]
            out[done : done + len(block)] = embedder.embed(block, recipe.teachers.instruction)
            out.flush()
            done += len(block)
            note.write_text(str(done), encoding="utf-8")
            print(f"{teacher} {split} {done} of {len(texts)}", flush=True)
        del out
        os.replace(part, path)
        note.unlink()
    return f"{teacher}: " + ", ".join(summary)
