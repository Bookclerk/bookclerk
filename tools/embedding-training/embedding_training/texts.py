"""The text a book is embedded from, and small tools over text."""

from __future__ import annotations

import html
import re
import unicodedata
from collections.abc import Sequence

#: Most characters of a description the model is given.
DESCRIPTION_CHARS = 1600


def plain(text: str | None) -> str:
    """Removes markup from a description.

    Args:
        text: A description that may hold HTML.

    Returns:
        The words on one line, single spaces between them.
    """
    return " ".join(html.unescape(re.sub(r"<[^>]*>", " ", text or "")).split())


def book_text(title: str, description: str) -> str:
    """Builds the text a book is embedded from.

    Args:
        title: The book's title.
        description: Its description, which may hold HTML.

    Returns:
        The title and, on a line of its own, the start of the description.
    """
    words = plain(description)[:DESCRIPTION_CHARS]
    return title.strip() + (f"\n{words}" if words else "")


def body(text: str) -> str:
    """Drops the title line of a book's text.

    Args:
        text: What ``book_text`` gave.

    Returns:
        The description, or the title when there is none.
    """
    return text.split("\n", 1)[-1]


def words(text: str) -> list[str]:
    """Splits text into lowercase words.

    Args:
        text: Any text.

    Returns:
        The words in order.
    """
    return re.findall(r"\w+", text.lower())


def runs(text: str, length: int) -> set[tuple[str, ...]]:
    """Gives every run of consecutive words in a text.

    Args:
        text: Any text.
        length: Words in one run.

    Returns:
        The runs. A text with fewer words gives one run of all of them.
    """
    found = words(text)
    return {tuple(found[i : i + length]) for i in range(max(1, len(found) - length + 1))}


def name_forms(name: str) -> set[str]:
    """Gives the spellings under which two mentions of a person meet.

    Args:
        name: A person's name, as "First Last" or "Last, First".

    Returns:
        The name in lowercase without accents, in both orders, with and
        without spaces. Letters of other scripts are kept; a name that mixes
        scripts is also given by its Latin letters alone. Never holds an
        empty form.
    """

    def folds(text: str) -> set[str]:
        """Drops accents, punctuation and case."""
        apart = unicodedata.normalize("NFKD", text)
        bare = "".join(letter for letter in apart if not unicodedata.combining(letter))
        latin = apart.encode("ascii", "ignore").decode()
        return {" ".join(words(bare)), " ".join(words(latin))}

    forms = folds(name)
    parts = name.split(",")
    if len(parts) == 2:
        forms |= folds(f"{parts[1]} {parts[0]}")
    forms.discard("")
    return forms | {form.replace(" ", "") for form in forms}


def cut_in_half(text: str) -> tuple[str, str]:
    """Splits a description at the sentence end nearest after its middle.

    Args:
        text: A description on one line.

    Returns:
        Both halves. A single sentence is cut at its middle character.
    """
    sentences: Sequence[str] = re.split(r"(?<=[.!?])\s+", text)
    if len(sentences) == 1:
        return text[: len(text) // 2], text[len(text) // 2 :]
    count = 1
    while count < len(sentences) - 1 and len(" ".join(sentences[:count])) < len(text) / 2:
        count += 1
    return " ".join(sentences[:count]), " ".join(sentences[count:])
