"""The first stage: the base model learns from catalog data.

The main goal copies how the teachers compare the books of a batch with each
other, not the teachers' vectors, which have another length. The other goals
keep or teach what that one alone loses: titles, other languages, series,
and finding a book from other words than its own.
"""

from __future__ import annotations

import json
import os
import time
from collections.abc import Sequence
from typing import Any

import numpy as np
import torch
import torch.nn.functional as F

from .card import check_card
from .evaluate import quick
from .files import read_lines
from .models import LENGTHS, Embedder, contrast, drift, freeze_tokens, load
from .settings import Environment, Recipe, SettingsError
from .teachers import WATCHED, check_marks, marks, vectors_path
from .testsets import not_trained_on
from .texts import body

#: Where a book's text is cut in training, in tokens.
BOOK_TOKENS = 320

#: Sharpness of the teachers' and of the student's comparisons.
TEACHER_HEAT, STUDENT_HEAT = 0.03, 0.05

#: Rows in a batch of search phrases, and in one of second descriptions, each
#: by another author.
AUTHORS = 64


def compare(scores: torch.Tensor, target: torch.Tensor) -> torch.Tensor:
    """Measures how differently two models compare the books of a batch.

    Args:
        scores: The student's similarity of every book to every other.
        target: The teachers'.

    Returns:
        The divergence, a book's similarity to itself left out.
    """
    self_match = torch.eye(len(scores), dtype=torch.bool, device=scores.device)
    ours = F.log_softmax((scores / STUDENT_HEAT).masked_fill(self_match, -1e4), 1)
    theirs = F.softmax((target / TEACHER_HEAT).masked_fill(self_match, -1e4), 1)
    return F.kl_div(ours, theirs, reduction="batchmean")


def copy_loss(vectors: torch.Tensor, target: torch.Tensor) -> torch.Tensor:
    """Applies ``compare`` at each vector length.

    Args:
        vectors: The student's vectors of a batch.
        target: The teachers' similarities of the same books.

    Returns:
        The mean divergence.
    """
    total = vectors.new_zeros(())
    for length in LENGTHS:
        short = F.normalize(vectors[:, :length], dim=-1)
        total = total + compare(short @ short.T, target)
    return total / len(LENGTHS)


class TeacherVectors:
    """The saved vectors of all teachers for one file of books."""

    def __init__(
        self, environment: Environment, recipe: Recipe, split: str, texts: Sequence[str]
    ) -> None:
        """Opens the files.

        Args:
            environment: Where they are, and the device to compare on.
            recipe: The teachers.
            split: ``train`` or ``val``.
            texts: The books that will be asked for, from the first.

        Raises:
            SettingsError: A file's vectors are of other books.
        """
        self.device = environment.device.train
        self.files = []
        for teacher, hub in recipe.teachers.models.items():
            path = vectors_path(environment, teacher, split)
            check_marks(path, marks(texts, hub, recipe.teachers.instruction))
            self.files.append(np.load(path, mmap_mode="r"))

    def similarities(self, places: np.ndarray) -> torch.Tensor:
        """Compares books as the teachers see them.

        Args:
            places: The books' rows.

        Returns:
            The mean of the teachers' similarity matrices.
        """
        order = np.sort(places)  # reading a mapped file in order is far faster
        back = np.argsort(np.argsort(places))
        total = torch.zeros((len(places), len(places)), device=self.device)
        for file in self.files:
            rows = torch.from_numpy(file[order][back].astype(np.float32)).to(self.device)
            rows = F.normalize(rows, dim=-1)
            total = total + rows @ rows.T
        return total / len(self.files)


def enough_authors(name: str, rows: Sequence[dict[str, Any]], count: int) -> None:
    """Refuses rows by too few authors to fill a batch.

    Args:
        name: The rows' file, for the message.
        rows: The rows a goal draws from.
        count: First authors a batch needs.

    Raises:
        SettingsError: There are fewer.
    """
    found = len({row["g"] for row in rows})
    if found < count:
        raise SettingsError(
            f"{name} has rows by {found} authors that may be trained on, and a batch needs"
            f" {count}: make more, or set the goal's weight to 0"
        )


def different_authors(
    rows: Sequence[dict[str, Any]], count: int, chance: np.random.RandomState
) -> list[dict[str, Any]]:
    """Draws rows whose first authors (``g``) all differ.

    Another book by the same author is then never counted as a wrong answer.

    Args:
        rows: What to draw from; ``enough_authors`` has checked them.
        count: How many.
        chance: The random numbers to use.

    Returns:
        The rows.
    """
    drawn: list[dict[str, Any]] = []
    seen: set[str] = set()
    while len(drawn) < count:
        row = rows[chance.randint(len(rows))]
        if row["g"] not in seen:
            drawn.append(row)
            seen.add(row["g"])
    return drawn


class Goals:
    """The goals that have batches of their own.

    Each gives a loss that is added to the gradients by itself, so that only
    one batch is held in memory at a time.
    """

    def __init__(
        self,
        environment: Environment,
        recipe: Recipe,
        student: Embedder,
        chance: np.random.RandomState,
    ) -> None:
        """Reads the goals' data; a goal of weight 0 needs none.

        Args:
            environment: Where the work folder is.
            recipe: The weights.
            student: The model, still untrained.
            chance: The random numbers to use.
        """
        self.student = student
        self.chance = chance
        self.weights = recipe.train.weights
        kept_out = not_trained_on(environment)

        def rows(name: str, weight: float) -> list[dict[str, Any]]:
            """Reads one file without the tests' works and authors."""
            if not weight:
                return []
            found = read_lines(environment.file("data", name))
            return [row for row in found if kept_out.allows(row)]

        self.general = [row["text"] for row in rows("general.jsonl", self.weights.general_anchor)]
        if self.general:
            self.general_before = torch.from_numpy(student.embed(self.general)).half()
        pairs = rows("pairs.jsonl", self.weights.translations)
        self.titles = [row for row in pairs if row["kind"] == "title"]
        self.descriptions = [row for row in pairs if row["kind"] == "desc"]
        self.second = rows("second.jsonl", self.weights.second_descriptions)
        self.phrases = rows("phrases.jsonl", self.weights.phrases)
        if self.weights.second_descriptions:
            enough_authors("second.jsonl", self.second, AUTHORS)
        if self.weights.phrases:
            enough_authors("phrases.jsonl", self.phrases, AUTHORS)

    def backward(self) -> None:
        """Adds every goal's gradients for one step."""
        weights = self.weights
        if weights.general_anchor:
            (weights.general_anchor * self.stay()).backward()
        if weights.translations:
            (weights.translations * self.translate(self.titles, 128)).backward()
            (weights.translations * 0.5 * self.translate(self.descriptions, 32)).backward()
        if weights.phrases:
            (weights.phrases * self.search()).backward()
        if weights.second_descriptions:
            (weights.second_descriptions * self.describe()).backward()

    def stay(self) -> torch.Tensor:
        """General text keeps the vectors the base model gives it."""
        places = self.chance.randint(0, len(self.general), 128)
        found = self.student.forward([self.general[p] for p in places], BOOK_TOKENS, 64)
        return drift(found, self.general_before[torch.from_numpy(places)])

    def translate(self, pairs: Sequence[dict[str, Any]], count: int) -> torch.Tensor:
        """A title or description finds itself in the other language."""
        places = self.chance.choice(len(pairs), count, replace=False)
        first = self.student.forward([pairs[p]["a"] for p in places], 192)
        second = self.student.forward([pairs[p]["b"] for p in places], 192)
        return contrast(first, second)

    def search(self) -> torch.Tensor:
        """A phrase finds the book it was written for."""
        rows = different_authors(self.phrases, AUTHORS, self.chance)
        phrases = [row["phrases"][self.chance.randint(len(row["phrases"]))] for row in rows]
        books = [row["text"] for row in rows]
        return contrast(
            self.student.forward(phrases, 48), self.student.forward(books, BOOK_TOKENS, 64)
        )

    def describe(self) -> torch.Tensor:
        """A description finds another one of the same work.

        Half of the time it has no title, so that the words do the work.
        """
        rows = different_authors(self.second, AUTHORS, self.chance)
        first = [row["a"] if self.chance.rand() < 0.5 else body(row["a"]) for row in rows]
        second = [row["b"] for row in rows]
        return contrast(
            self.student.forward(first, BOOK_TOKENS, 64),
            self.student.forward(second, BOOK_TOKENS, 64),
        )


def train(environment: Environment, recipe: Recipe, name: str) -> str:
    """Runs the first stage and saves ``models/<name>.pt``.

    Args:
        environment: Where to run and where the work folder is.
        recipe: The settings.
        name: What to call the weights.

    Returns:
        Where the weights are.
    """
    settings, weights, limit = recipe.train, recipe.train.weights, environment.device.busy_mib
    check_card(environment.device.train, limit)
    torch.manual_seed(recipe.seed)
    chance = np.random.RandomState(recipe.seed)
    student = load(environment, recipe.base)
    if environment.device.checkpointing:
        student.network.activation_checkpointing_enable()
    parameters = freeze_tokens(student)

    books = list(read_lines(environment.file("data", "train.jsonl"), settings.books))
    watched = list(read_lines(environment.file("data", "val.jsonl"), WATCHED))
    texts = [book["text"] for book in books]
    kept_out = not_trained_on(environment)
    used = np.array([i for i, book in enumerate(books) if kept_out.allows(book)])
    teachers = TeacherVectors(environment, recipe, "train", texts)
    watching = TeacherVectors(environment, recipe, "val", [book["text"] for book in watched])
    goals = Goals(environment, recipe, student, chance)
    before = torch.from_numpy(student.embed(texts)).half() if weights.book_anchor else None

    def validation() -> float:
        """Gives the main loss on books that are not trained on."""
        student.network.eval()
        losses = []
        with torch.inference_mode():
            for start in range(0, len(watched) - 255, 256):
                places = np.arange(start, start + 256)
                found = student.forward([watched[p]["text"] for p in places], BOOK_TOKENS)
                losses.append(copy_loss(found, watching.similarities(places)).item())
        return round(float(np.mean(losses)), 4) if losses else float("nan")

    steps = settings.epochs * (len(used) // settings.batch)
    optimizer = torch.optim.AdamW(parameters, lr=settings.rate, weight_decay=0.01)
    schedule = torch.optim.lr_scheduler.OneCycleLR(
        optimizer, settings.rate, total_steps=steps, pct_start=0.1
    )
    print(f"{len(used)} books, {steps} steps, validation loss {validation()}", flush=True)
    step, started = 0, time.time()
    for epoch in range(settings.epochs):
        student.network.train()
        order = chance.permutation(used)
        for start in range(0, len(order) - settings.batch + 1, settings.batch):
            places = order[start : start + settings.batch]
            found = student.forward([texts[p] for p in places], BOOK_TOKENS, 128)
            loss = weights.teachers * copy_loss(found, teachers.similarities(places))
            if before is not None:
                loss = loss + weights.book_anchor * drift(found, before[torch.from_numpy(places)])
            if weights.title:
                titles = student.forward([books[p]["title"] for p in places], 64)
                loss = loss + weights.title * contrast(titles, found, LENGTHS[:1])
            optimizer.zero_grad()
            loss.backward()
            goals.backward()
            torch.nn.utils.clip_grad_norm_(student.network.parameters(), 1.0)
            optimizer.step()
            schedule.step()
            step += 1
            if step % 200 == 0:
                rate = step * settings.batch / (time.time() - started)
                print(
                    f"step {step} of {steps}, loss {loss.item():.4f}, {rate:.0f} books/s",
                    flush=True,
                )
                check_card(environment.device.train, limit)
        scores = quick(environment, student.embed) | {"validation loss": validation()}
        print(f"after pass {epoch + 1}: {json.dumps(scores)}", flush=True)
    return save(environment, student, name)


def save(environment: Environment, student: Embedder, name: str) -> str:
    """Saves a model's weights.

    Args:
        environment: Where the work folder is.
        student: The model.
        name: What to call the weights.

    Returns:
        Where they are.
    """
    path = environment.file("models", f"{name}.pt")
    part = path.with_suffix(".pt.part")
    torch.save(student.network.state_dict(), part)
    os.replace(part, path)
    return str(path)
