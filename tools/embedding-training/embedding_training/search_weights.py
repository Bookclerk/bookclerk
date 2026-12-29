"""Tries how much a spoken word counts in the library's search.

``docs/internals/library-search.md`` gives the score. This repeats it over the
transcribed books: the second half of each description asks, and the first
half is stored. Some books keep their transcript and the others are treated
as if they had none.
"""

from __future__ import annotations

import collections
import math
from collections.abc import Sequence
from typing import TYPE_CHECKING, Any

import numpy as np

from .index_words import question_stems, stems
from .own import content_vectors, owned_books, series_of, texts_of
from .scoring import shared
from .settings import Environment
from .texts import body, cut_in_half

if TYPE_CHECKING:
    from .evaluate import Embed

#: Rarest stems of a question that are looked up.
MOST_STEMS = 32

#: Draws of the books that keep a transcript.
DRAWS = 20

#: One field's stems: the books that hold each, and how much it counts there.
Field = dict[str, tuple[np.ndarray, np.ndarray]]


def standing(similarities: np.ndarray) -> np.ndarray:
    """Puts similarities on the scale of the words' scores.

    Args:
        similarities: A row for each question.

    Returns:
        How far each stands above its row's mean, 1 for eight standard
        deviations or more. A row of equal similarities gives zeros, so that
        the words alone decide.
    """
    spread = similarities.std(1, keepdims=True)
    above = similarities - similarities.mean(1, keepdims=True)
    alike = spread <= np.finfo(np.float32).eps
    result: np.ndarray = np.clip(np.where(alike, 0, above / np.where(alike, 1, spread)) / 8, 0, 1)
    return result


def field(counts: Sequence[collections.Counter[str]]) -> Field:
    """Builds one field's index.

    Args:
        counts: How often each book has each stem.

    Returns:
        BM25's share for a stem in a book, rarity left out.
    """
    lengths = np.array([sum(count.values()) for count in counts], float)
    if not lengths.any():
        return {}
    slope = 1.2 * (0.25 + 0.75 * lengths / lengths.mean())
    found: dict[str, list[tuple[int, float]]] = {}
    for book, count in enumerate(counts):
        for stem, times in count.items():
            found.setdefault(stem, []).append((book, times / (times + slope[book])))
    return {
        stem: (np.array([book for book, _ in rows]), np.array([value for _, value in rows]))
        for stem, rows in found.items()
    }


def word_scores(
    questions: Sequence[set[str]], text: Field, spoken: Field, books: int, worth: float
) -> np.ndarray:
    """Scores every book's words for every question.

    Args:
        questions: The questions' stems.
        text: What is written about the books.
        spoken: What is said in them.
        books: How many there are.
        worth: What a spoken word counts against a written one.

    Returns:
        A row for each question, from 0 to 1.
    """
    nothing = (np.array([], int), np.array([]))
    result = np.zeros((len(questions), books))
    for row, question in zip(result, questions, strict=True):
        holders = {
            stem: len({*text.get(stem, nothing)[0], *spoken.get(stem, nothing)[0]})
            for stem in question
        }
        total = 0.0
        for stem in sorted(question, key=lambda s: (holders[s], s))[:MOST_STEMS]:
            rarity = math.log(1 + (books - holders[stem] + 0.5) / (holders[stem] + 0.5))
            best = np.zeros(books)
            places, values = text.get(stem, nothing)
            best[places] = values
            places, values = spoken.get(stem, nothing)
            best[places] = np.maximum(best[places], worth * values)
            row += rarity * best
            total += rarity
        row /= total or 1
    return result


def search_weights(
    environment: Environment, embed: Embed, worths: Sequence[float], share: float
) -> str:
    """Prints how often a description finds its book, for each worth.

    Args:
        environment: Where the transcripts are.
        embed: The model.
        worths: What a spoken word may count against a written one.
        share: Share of the books that keep their transcript.

    Returns:
        A table of percentages: right series first / right book first.
    """
    books = owned_books(environment)
    everything, passages = zip(*map(texts_of, books), strict=True)
    halves = [cut_in_half(body(text)) for text in everything]
    titles = [book["title"].strip() for book in books]
    asked = embed([second for _, second in halves])
    written = embed([f"{title}\n{first}" for title, (first, _) in zip(titles, halves, strict=True)])
    content = content_vectors(embed, passages)
    questions = [question_stems(second) for _, second in halves]
    text = field(
        [
            collections.Counter(stems(stored(book, first)))
            for book, (first, _) in zip(books, halves, strict=True)
        ]
    )
    said = [
        collections.Counter(stems(" ".join(p["text"] for p in book["passages"]))) for book in books
    ]

    count, place = len(books), np.arange(len(books))
    series = shared(series_of(books)) | np.eye(count, dtype=bool)
    results: dict[float, list[tuple[np.ndarray, np.ndarray]]] = {worth: [] for worth in worths}
    masks = []
    for draw in range(1 if share in (0, 1) else DRAWS):
        has = np.zeros(count, bool)
        has[np.random.RandomState(100 + draw).permutation(count)[: round(share * count)]] = True
        masks.append(has)
        empty: collections.Counter[str] = collections.Counter()
        spoken = field([words if h else empty for words, h in zip(said, has, strict=True)])
        # The mean of both similarities. A mean vector scaled back to length
        # 1 would favor books with a transcript.
        meaning = asked @ np.where(has[:, None], (content + written) / 2, written).T
        meaning = standing(meaning)
        for worth in worths:
            words_found = word_scores(questions, text, spoken, count, worth)
            first = (0.5 * meaning + 0.5 * words_found).argmax(1)
            results[worth].append((series[place, first], first == place))

    kept = np.stack(masks)
    lines = [f"{'spoken word':>12} {'all books':>14} {'with':>14} {'without':>14}"]
    for worth, draws in results.items():
        right, exact = (np.stack(values) for values in zip(*draws, strict=True))
        cells = [
            f"{100 * right[chosen].mean():.1f} / {100 * exact[chosen].mean():.1f}"
            if chosen.any()
            else "-"
            for chosen in (np.ones_like(kept), kept, ~kept)
        ]
        lines.append(f"{worth:>12} " + " ".join(f"{cell:>14}" for cell in cells))
    return "\n".join(lines)


def stored(book: dict[str, Any], description: str) -> str:
    """Joins what the library stores about a book.

    Args:
        book: The book.
        description: The part of its description that is stored.

    Returns:
        Its names and the description.
    """
    names = [book["title"], book.get("subtitle") or "", *book["authors"], *book["narrators"]]
    return " ".join([*names, *(series["name"] for series in book["series"]), description])
