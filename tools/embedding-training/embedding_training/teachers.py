"""Saves the teachers' vectors of the training books.

A large model reads a million descriptions once; training then reads the
saved vectors, as often as it likes.
"""

from __future__ import annotations

import os
from pathlib import Path

import numpy as np

from .card import check_card
from .files import read_lines
from .settings import Environment, Recipe

#: Rows made between two saves.
BLOCK = 4096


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


def rows_done(note: Path) -> int:
    """Reads how far an unfinished file has got.

    Args:
        note: The note beside it.

    Returns:
        Rows that are complete.
    """
    return int(note.read_text(encoding="utf-8")) if note.exists() else 0


def teach(environment: Environment, recipe: Recipe, teacher: str) -> str:
    """Makes one teacher's vectors of the training and validation books.

    Can be stopped at any time and goes on where it was.

    Args:
        environment: Where to run and where the work folder is.
        recipe: The teachers and how many books are trained on.
        teacher: The teacher's name in the recipe.

    Returns:
        A summary with the counts.
    """
    from .models import load

    limit = environment.device.busy_mib
    embedder = None
    summary = []
    for split in ("val", "train"):
        path = vectors_path(environment, teacher, split)
        books = read_lines(environment.file("data", f"{split}.jsonl"), recipe.train.books)
        texts = [book["text"] for book in books]
        summary.append(f"{split}: {len(texts)} rows")
        if path.exists():
            continue
        check_card(environment.device.train, limit)
        if embedder is None:
            embedder = load(environment, recipe.teachers.models[teacher], half=True)
        part, note = path.with_suffix(".npy.part"), path.with_suffix(".rows")
        shape = (len(texts), embedder.model.get_embedding_dimension())
        done = rows_done(note) if part.exists() else 0
        if done:
            out = np.load(part, mmap_mode="r+")
            if out.shape != shape:
                raise ValueError(f"{part} was made from other books; move it away")
        else:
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
