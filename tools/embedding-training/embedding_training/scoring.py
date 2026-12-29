"""What the tests measure, from vectors alone.

Every function takes rows of length 1, so that a product of two matrices
holds cosine similarities. Shares are between 0 and 1.
"""

from __future__ import annotations

from collections.abc import Iterable, Sequence

import numpy as np

#: Similarity given to a pair that must never count as an answer.
NEVER = -9.0


def unit(vectors: np.ndarray) -> np.ndarray:
    """Scales every row to length 1.

    Args:
        vectors: One vector a row.

    Returns:
        The scaled rows.
    """
    scaled: np.ndarray = vectors / np.linalg.norm(vectors, axis=1, keepdims=True)
    return scaled


def finds(questions: np.ndarray, answers: np.ndarray) -> np.ndarray:
    """Says where each question's own answer is the nearest of all.

    Args:
        questions: Vectors.
        answers: Their answers, in the same order.

    Returns:
        1 for a question that finds its answer, else 0.
    """
    nearest = np.argmax(questions @ answers.T, axis=1)
    return np.asarray(nearest == np.arange(len(questions)), float)


def shared(groups: Sequence[Iterable[str]]) -> np.ndarray:
    """Says which books have something in common.

    Args:
        groups: What each book has, such as its authors.

    Returns:
        A square matrix, true where two books share an entry. A book with
        entries shares them with itself.
    """
    members: dict[str, list[int]] = {}
    for place, names in enumerate(groups):
        for name in names:
            members.setdefault(name, []).append(place)
    result = np.zeros((len(groups), len(groups)), bool)
    for places in members.values():
        result[np.ix_(places, places)] = True
    return result


def same_label(
    vectors: np.ndarray, labels: np.ndarray, blocked: np.ndarray, answers: np.ndarray | None = None
) -> float:
    """Gives the share of the ten nearest books that have the same label.

    Args:
        vectors: The books.
        labels: Their labels.
        blocked: True for pairs that never count, such as books by one author.
        answers: True for the books that may be an answer; None means all.

    Returns:
        The mean over all answers. With ``answers``, the books that ask are
        those that may not be an answer. A book with fewer than ten possible
        answers gives those it has.
    """
    scores = np.where(blocked, NEVER, vectors @ vectors.T)
    np.fill_diagonal(scores, NEVER)
    asking = np.ones(len(vectors), bool) if answers is None else ~answers
    offered = np.ones(len(vectors), bool) if answers is None else answers
    scores = scores[np.ix_(asking, offered)]
    nearest = np.argsort(-scores, axis=1)[:, :10]
    counts = np.take_along_axis(scores, nearest, axis=1) > NEVER
    return float(np.mean((labels[offered][nearest] == labels[asking][:, None])[counts]))


def places(scores: np.ndarray, own: np.ndarray) -> np.ndarray:
    """Says where each question's own answer stands.

    Args:
        scores: A row of scores for each question.
        own: The column of each question's answer.

    Returns:
        How many answers come before it. Of equal scores the first column
        comes first, as in ``finds``.
    """
    mine = scores[np.arange(len(own)), own][:, None]
    earlier = np.arange(scores.shape[1])[None, :] < own[:, None]
    return np.asarray(((scores > mine) | ((scores == mine) & earlier)).sum(1))


def five_books(vectors: np.ndarray, labels: np.ndarray, blocked: np.ndarray) -> float:
    """Gives the same-genre test: five books of one genre ask for ten more.

    This is what Discover asks, given books a reader liked.

    Args:
        vectors: The books.
        labels: Their genres.
        blocked: True for books by one author, who may not answer.

    Returns:
        The mean share of the ten that are of the genre, over 4,000 draws.
    """
    vectors = vectors.astype(np.float64)
    chance = np.random.RandomState(1)
    genres = np.unique(labels)
    shares = []
    for _ in range(4000):
        genre = chance.choice(genres)
        liked = chance.choice(np.where(labels == genre)[0], 5, replace=False)
        scores = vectors @ vectors[liked].mean(0)
        order = np.argsort(-scores)
        allowed = ~blocked[liked].any(0)
        allowed[liked] = False
        shares.append(np.mean(labels[order[allowed[order]][:10]] == genre))
    return float(np.mean(shares))


def nearest_shares(vectors: np.ndarray, groups: np.ndarray) -> np.ndarray:
    """Says whether each book's nearest other book is of a group with it.

    Args:
        vectors: The books.
        groups: True where two books share a group.

    Returns:
        1 or 0 for each book.
    """
    scores = vectors @ vectors.T
    np.fill_diagonal(scores, NEVER)
    return groups[np.arange(len(vectors)), scores.argmax(1)].astype(float)


def spread(values: np.ndarray, groups: Sequence[int] | None = None) -> tuple[float, float]:
    """Gives a 95% range for a mean by drawing the values again.

    Args:
        values: One value a question.
        groups: What each question belongs to. Whole groups are drawn, since
            the questions about one book are not independent.

    Returns:
        The low and the high end.
    """
    places = np.arange(len(values)) if groups is None else np.unique(groups, return_inverse=True)[1]
    sums = np.bincount(places, values)
    sizes = np.bincount(places)
    drawn = np.random.RandomState(0).randint(0, len(sums), (2000, len(sums)))
    means = sums[drawn].sum(1) / sizes[drawn].sum(1)
    low, high = np.percentile(means, [2.5, 97.5])
    return float(low), float(high)
