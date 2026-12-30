"""Scores a model on every test.

A model is any function from texts to vectors, so that the same code scores
the model in training, the 32-bit graph and the 8-bit one.
"""

from __future__ import annotations

from collections.abc import Callable, Sequence
from typing import Any

import numpy as np

from . import scoring
from .files import read_lines
from .settings import Environment
from .texts import body, book_text

#: Makes one vector of length 1 for each text.
Embed = Callable[[Sequence[str]], np.ndarray]

#: Languages of the title test, as Wikipedia and as the catalog call them.
LANGUAGES = {"de": "ger", "es": "spa", "fr": "fre"}


def rows(environment: Environment, name: str) -> list[dict[str, Any]]:
    """Reads one of the tests' files.

    Args:
        environment: Where the work folder is.
        name: The file's name in ``data/``.

    Returns:
        Its rows.
    """
    return list(read_lines(environment.file("data", name)))


def percent(value: float) -> float:
    """Turns a share into percent, to two places."""
    return round(100 * value, 2)


def quick(environment: Environment, embed: Embed) -> dict[str, float]:
    """Runs the tests that settings may be chosen on.

    Args:
        environment: Where the work folder is.
        embed: The model.

    Returns:
        Percentages by the name of the measure.
    """
    result = {}
    books = rows(environment, "genre-dev.jsonl")
    labels = np.array([book["label"] for book in books])
    blocked = scoring.shared([book["authors"] for book in books])
    vectors = embed([book["text"] for book in books])
    result["same genre, development books"] = percent(scoring.same_label(vectors, labels, blocked))

    series = rows(environment, "series-dev.jsonl")
    vectors = embed([book["text"] for book in series])
    same = scoring.shared([book["series"] for book in series])
    result["next in series"] = percent(scoring.nearest_shares(vectors, same).mean())

    once = {row["work"]: row for row in rows(environment, "second-dev.jsonl")}.values()
    found = scoring.finds(
        embed([body(row["a"]) for row in once]), embed([row["b"] for row in once])
    )
    result["another description"] = percent(found.mean())

    pairs = rows(environment, "pairs-dev.jsonl")
    kinds = {"description, other language": [p for p in pairs if p["kind"] == "desc"]}
    for short, long in LANGUAGES.items():
        kinds[f"held-out titles en-{short}"] = [
            p for p in pairs if p["kind"] == "title" and {p["la"], p["lb"]} == {"eng", long}
        ]
    for name, chosen in kinds.items():
        chosen = chosen[:700]
        found = scoring.finds(embed([p["a"] for p in chosen]), embed([p["b"] for p in chosen]))
        result[name] = percent(found.mean())
    return result


def novels(environment: Environment, embed: Embed) -> dict[str, float]:
    """Runs the tests on novels with Wikipedia articles in four languages.

    Args:
        environment: Where the work folder is.
        embed: The model.

    Returns:
        Percentages by the name of the measure.
    """
    result = {}
    books = rows(environment, "wikipedia.jsonl")
    for other in LANGUAGES:
        both = [
            (book["titles"]["en"], book["titles"][other])
            for book in books
            if {"en", other} <= set(book["titles"])
            and book["titles"]["en"].lower() != book["titles"][other].lower()
        ]
        found = scoring.finds(embed([a for a, _ in both]), embed([b for _, b in both]))
        result[f"titles en-{other}"] = percent(found.mean())

    entries = [
        (place, language, book_text(book["titles"][language], book["intros"][language]))
        for place, book in enumerate(books)
        for language in ("en", *LANGUAGES)
        if language in book["intros"]
    ]
    work = np.array([place for place, _, _ in entries])
    spoken = np.array([language for _, language, _ in entries])
    labels = np.array([books[place]["label"] for place in work])
    vectors = embed([text for _, _, text in entries])
    blocked = scoring.shared([[books[p]["item"], *books[p]["authors"]] for p in work])
    for language in ("en", *LANGUAGES):
        inside = spoken == language
        score = scoring.same_label(vectors[inside], labels[inside], blocked[np.ix_(inside, inside)])
        result[f"same genre, introductions {language}"] = percent(score)
    for other in ("de", "es"):
        inside = np.isin(spoken, ("en", other))
        score = scoring.same_label(
            vectors[inside],
            labels[inside],
            blocked[np.ix_(inside, inside)],
            spoken[inside] == other,
        )
        result[f"same genre, introductions en-{other}"] = percent(score)

    # Without the title, which a translation often keeps, the words count.
    for other in LANGUAGES:
        intros = [book["intros"] for book in books if {"en", other} <= set(book["intros"])]
        found = scoring.finds(embed([i["en"] for i in intros]), embed([i[other] for i in intros]))
        result[f"introduction alone en-{other}"] = percent(found.mean())

    spanish = spoken == "es"
    english = (spoken == "en") & np.isin(work, work[spanish])
    nearest = np.argmax(vectors[english] @ vectors[spanish].T, axis=1)
    result["same work en-es"] = percent(np.mean(work[spanish][nearest] == work[english]))
    return result


def many_books(environment: Environment, embed: Embed) -> dict[str, Any]:
    """Looks for a description in another language among 100,000 other books.

    With few candidates, or with those of one language only, a model that
    prefers books in the question's own language does not show it.

    Args:
        environment: Where the work folder is.
        embed: The model.

    Returns:
        How often the same work comes first and in the first ten, asked from
        both sides, with the 95% range over the works' first authors. Then the
        same without titles, and for each pair of languages of 100 works.
    """
    tests = rows(environment, "unseen.jsonl")
    others = [book["text"] for book in rows(environment, "unseen-others.jsonl")]
    authors = np.unique([test["authors"][0] for test in tests], return_inverse=True)[1]
    pairs = np.array(["-".join(text["language"] for text in test["texts"]) for test in tests])
    names, counts = np.unique(pairs, return_counts=True)
    result: dict[str, Any] = {}
    for form, shape in (("", str), (" without titles", body)):
        pool = embed([shape(text) for text in others])
        sides = [embed([shape(test["texts"][side]["text"]) for test in tests]) for side in (0, 1)]
        before = [
            np.concatenate(
                [
                    scoring.places(asked[i : i + 256] @ candidates.T, own[i : i + 256])
                    for i in range(0, len(asked), 256)
                ]
            )
            for asked, found in (sides, sides[::-1])
            for candidates, own in [(np.concatenate([found, pool]), np.arange(len(found)))]
        ]
        for name, most in (("", 1), (", first ten", 10)):
            hits = np.mean([side < most for side in before], axis=0)
            measure = f"description, other language, many books{form}{name}"
            result[measure] = percent(hits.mean())
            low, high = scoring.spread(hits, authors.tolist())
            result[f"{measure}, range"] = [percent(low), percent(high)]
            for pair in names[counts >= 100]:
                result[f"{measure}, {pair}"] = percent(hits[pairs == pair].mean())
    return result


def genres(environment: Environment, embed: Embed) -> dict[str, float]:
    """Runs the final same-genre test; no setting is chosen on it.

    Args:
        environment: Where the work folder is.
        embed: The model.

    Returns:
        Percentages by the name of the measure.
    """
    books = rows(environment, "genre-test.jsonl")
    labels = np.array([book["label"] for book in books])
    blocked = scoring.shared([book["authors"] for book in books])
    vectors = embed([book["text"] for book in books])
    listings = embed([book["title"] + "\n" + ", ".join(book["authors"]) for book in books])
    return {
        "same genre": percent(scoring.five_books(vectors, labels, blocked)),
        "same genre, one book": percent(scoring.same_label(vectors, labels, blocked)),
        "title and author find the book": percent(scoring.finds(listings, vectors).mean()),
    }


def phrases(environment: Environment, embed: Embed) -> dict[str, Any]:
    """Asks written search phrases of every validation book.

    Args:
        environment: Where the work folder is.
        embed: The model.

    Returns:
        How often the phrase's own book comes first and in the first ten,
        with 95% ranges over the books.
    """
    books = rows(environment, "val.jsonl")
    place = {book["id"]: i for i, book in enumerate(books)}
    asked = [
        (place[row["work"]], phrase)
        for row in rows(environment, "phrases-dev.jsonl")
        for phrase in row["phrases"]
    ]
    own = np.array([place for place, _ in asked])
    scores = embed([phrase for _, phrase in asked]) @ embed([book["text"] for book in books]).T
    before = scoring.places(scores, own)
    result: dict[str, Any] = {}
    for name, most in (("first", 1), ("in the first ten", 10)):
        found = (before < most).astype(float)
        low, high = scoring.spread(found, own.tolist())
        result[f"a phrase's book {name}"] = percent(found.mean())
        result[f"a phrase's book {name}, range"] = [percent(low), percent(high)]
    return result


def everything(environment: Environment, embed: Embed, with_phrases: bool) -> dict[str, Any]:
    """Runs every test that needs no private text.

    Args:
        environment: Where the work folder is.
        embed: The model.
        with_phrases: Whether to run the phrase test, which embeds every
            validation book and takes as long as all the others together.

    Returns:
        Percentages by the name of the measure.
    """
    result: dict[str, Any] = {}
    for part in (genres, quick, novels, many_books, *([phrases] if with_phrases else [])):
        result |= part(environment, embed)
    return result
