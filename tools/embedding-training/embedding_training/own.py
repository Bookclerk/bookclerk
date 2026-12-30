"""Audiobooks you own: the last training step, and the test they give.

``own/transcripts.jsonl`` holds one book a line, as ``transcribe`` writes
it::

    {"item", "title", "subtitle", "authors", "narrators",
     "series": [{"name", "sequence"}], "description": {"text"},
     "passages": [{"text", ...}, ...]}

The text of a book you own is yours to train on and not to pass on. The steps
print counts and scores only.
"""

from __future__ import annotations

import collections
import json
import random
from collections.abc import Sequence
from typing import TYPE_CHECKING, Any

import numpy as np

from .card import check_card
from .export import Groups
from .files import read_lines, write_json
from .scoring import shared, spread, unit
from .settings import Environment, Recipe, SettingsError
from .testsets import ANCHOR_BOOKS, not_trained_on
from .texts import body, book_text

if TYPE_CHECKING:
    from .evaluate import Embed

#: Fewest passages a book needs; fewer say too little about it.
FEWEST_PASSAGES = 8

#: Most characters of one passage, about two minutes of speech.
PASSAGE_CHARS = 1800

#: One in this many books is held out.
HELD_OUT = 5


def owned_books(environment: Environment) -> list[dict[str, Any]]:
    """Reads the transcribed books that can be used.

    Args:
        environment: Where the work folder is.

    Returns:
        Books with a description and enough passages.
    """
    return [
        book
        for book in read_lines(environment.file("own", "transcripts.jsonl"))
        if len(book["passages"]) >= FEWEST_PASSAGES and book["description"]["text"]
    ]


def texts_of(book: dict[str, Any]) -> tuple[str, list[str]]:
    """Gives what the model reads of a book.

    Args:
        book: A transcribed book.

    Returns:
        The text it is embedded from, and its passages.
    """
    passages = [passage["text"][:PASSAGE_CHARS] for passage in book["passages"]]
    return book_text(book["title"], book["description"]["text"]), passages


def series_of(books: Sequence[dict[str, Any]]) -> list[list[str]]:
    """Gives each book's series names.

    Args:
        books: The books.

    Returns:
        The names, in the same order.
    """
    return [[series["name"] for series in book["series"]] for book in books]


def folded(name: str) -> str:
    """Drops the case and extra spaces of a name.

    Args:
        name: An author or a series.

    Returns:
        What two spellings of it share.
    """
    return " ".join(name.lower().split())


def draw_split(books: Sequence[dict[str, Any]], seed: int) -> list[str]:
    """Chooses the books that are held out for good.

    Whole authors and whole series stay together, so that nothing about a
    held-out book is learned from its neighbors.

    Args:
        books: All the books.
        seed: Seed of the draw.

    Returns:
        The held-out books' ids, sorted.
    """
    groups = Groups()
    names = series_of(books)
    for book, series in zip(books, names, strict=True):
        keys = [f"author:{folded(a)}" for a in book["authors"]] + [
            f"series:{folded(s)}" for s in series
        ]
        groups.join([f"book:{book['item']}", *keys])
    members: dict[str, list[str]] = collections.defaultdict(list)
    for book in books:
        members[groups.find(f"book:{book['item']}")].append(book["item"])
    order = sorted(members.values(), key=lambda group: group[0])
    random.Random(seed).shuffle(order)
    held: list[str] = []
    for group in order:
        if len(held) + len(group) <= round(len(books) / HELD_OUT):
            held += group
    return sorted(held)


def split(environment: Environment, seed: int = 20261227) -> str:
    """Writes ``own/split.json`` once.

    Args:
        environment: Where the work folder is.
        seed: Seed of the draw.

    Returns:
        A summary with the counts.

    Raises:
        FileExistsError: There is a split. Another one would put books a
            model has trained on among its test.
        SettingsError: Nothing can be held out.
    """
    path = environment.file("own", "split.json")
    if path.exists():
        raise FileExistsError(f"{path} is fixed; no second split is drawn")
    books = owned_books(environment)
    held = draw_split(books, seed)
    if not held:
        raise SettingsError(
            "no book can be held out: every group of books with shared authors or series is"
            f" larger than a fifth of the {len(books)} transcribed books; add other books"
        )
    write_json(path, {"seed": seed, "books": len(books), "held": held})
    return f"{len(held)} of {len(books)} books held out for good"


def held_out(environment: Environment, books: Sequence[dict[str, Any]]) -> np.ndarray:
    """Marks the held-out books.

    Args:
        environment: Where the split is.
        books: The books.

    Returns:
        True for each held-out one.

    Raises:
        ValueError: A held-out book is missing or shares an author or a
            series with a training book.
    """
    path = environment.file("own", "split.json")
    names = set(json.loads(path.read_text(encoding="utf-8"))["held"])
    mask = np.array([book["item"] in names for book in books])
    if mask.sum() != len(names):
        raise ValueError(f"{len(names) - int(mask.sum())} held-out books are missing")
    for names_of in ([book["authors"] for book in books], series_of(books)):
        groups = [[folded(name) for name in group] for group in names_of]
        inside = {name for group, held in zip(groups, mask, strict=True) if held for name in group}
        outside = {n for group, held in zip(groups, mask, strict=True) if not held for n in group}
        if inside & outside:
            raise ValueError("a held-out book shares an author or a series with a training book")
    return mask


def content_vectors(embed: Embed, passages: Sequence[Sequence[str]]) -> np.ndarray:
    """Gives each book one vector for what is said in it.

    Args:
        embed: The model.
        passages: Each book's passages.

    Returns:
        The mean of the passages' vectors, scaled to length 1.
    """
    vectors = embed([text for texts in passages for text in texts])
    ends = np.cumsum([len(texts) for texts in passages])[:-1]
    return unit(np.stack([part.mean(0) for part in np.split(vectors, ends)]))


def library_scores(environment: Environment, embed: Embed) -> dict[str, Any]:
    """Asks each book's description which book's speech it belongs to.

    Args:
        environment: Where the work folder is.
        embed: The model.

    Returns:
        Percentages for the held-out books and for all of them. The right
        series counts when any book of it comes first; a book of no series
        has to come first itself.
    """
    books = owned_books(environment)
    held = held_out(environment, books)
    texts, passages = zip(*map(texts_of, books), strict=True)
    first = np.argmax(embed(texts) @ content_vectors(embed, passages).T, axis=1)
    place = np.arange(len(books))
    exact = (first == place).astype(float)
    right = np.maximum(exact, shared(series_of(books))[place, first])
    result: dict[str, Any] = {}
    for name, chosen in (("held-out", held), ("all owned", np.ones(len(books), bool))):
        for measure, values in (("right series", right), ("exact volume", exact)):
            low, high = spread(values[chosen])
            result[f"{measure} first, {name} books"] = round(100 * values[chosen].mean(), 2)
            result[f"{measure} first, {name} books, range"] = [
                round(100 * low, 2),
                round(100 * high, 2),
            ]
    return result


def tune(environment: Environment, recipe: Recipe, start: str, name: str) -> str:
    """Runs the last step: a description finds its own book's speech.

    Args:
        environment: Where to run and where the work folder is.
        recipe: The settings.
        start: Name of the first stage's weights.
        name: What to call the new ones.

    Returns:
        Where the weights are.
    """
    import torch

    from .models import LENGTHS, contrast, drift, freeze_tokens, load
    from .train import save

    settings = recipe.tune
    check_card(environment.device.train, environment.device.busy_mib)
    books = owned_books(environment)
    allowed = np.where(~held_out(environment, books))[0]
    texts, passages = zip(*map(texts_of, books), strict=True)
    authors = shared([book["authors"] for book in books])
    pairs: dict[str, list[dict[str, Any]]] = {"title": [], "desc": []}
    kept_out = not_trained_on(environment)
    for row in read_lines(environment.file("data", "pairs.jsonl")):
        if kept_out.allows(row):
            pairs[row["kind"]].append(row)
    catalog = [
        row["text"]
        for row in read_lines(environment.file("data", "train.jsonl"), ANCHOR_BOOKS)
        if kept_out.allows(row)
    ]

    student = load(environment, recipe.base, weights=environment.file("models", f"{start}.pt"))
    parameters = freeze_tokens(student)
    before = torch.from_numpy(student.embed(catalog))
    chance = np.random.default_rng(recipe.seed)
    torch.manual_seed(recipe.seed)
    student.network.train()
    optimizer = torch.optim.AdamW(parameters, lr=settings.rate)
    schedule = torch.optim.lr_scheduler.LinearLR(optimizer, 1.0, 0.05, settings.steps)
    count, passages_each = 40, 3
    for step in range(settings.steps):
        chosen = chance.choice(allowed, count, replace=False).tolist()
        # Another book by the same author is not a wrong answer.
        ignore = authors[np.ix_(chosen, chosen)] & ~np.eye(count, dtype=bool)
        asked = [texts[i] if chance.random() < 0.5 else body(texts[i]) for i in chosen]
        spoken = [
            passages[i][p]
            for i in chosen
            for p in chance.choice(len(passages[i]), passages_each, replace=False)
        ]
        questions = student.forward(asked, 320)
        answers = student.forward(spoken, 256).view(count, passages_each, -1).mean(1)
        mask = torch.from_numpy(ignore).to(questions.device)
        contrast(questions, answers, LENGTHS[:1], mask).backward()

        places = chance.integers(0, len(catalog), 48)
        kept = drift(student.forward([catalog[p] for p in places], 256), before[places])
        if settings.translations:
            for kind, many in (("title", 96), ("desc", 48)):
                drawn = chance.choice(len(pairs[kind]), many, replace=False)
                sides = [
                    student.forward([pairs[kind][p][side] for p in drawn], 192)
                    for side in ("a", "b")
                ]
                (settings.translations * contrast(sides[0], sides[1], LENGTHS[:1])).backward()
        (settings.anchor * kept).backward()
        torch.nn.utils.clip_grad_norm_(student.network.parameters(), 1.0)
        optimizer.step()
        schedule.step()
        optimizer.zero_grad()
        if (step + 1) % 50 == 0:
            print(f"step {step + 1} of {settings.steps}, moved {kept.item():.4f}", flush=True)
    return save(environment, student, name)
