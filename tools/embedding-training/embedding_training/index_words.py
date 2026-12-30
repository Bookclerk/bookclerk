"""Splits text into words as the library's search index does.

``crates/bookclerk-search/src/text.rs`` has the rules. This follows them
closely enough to compare scores; it is not used by the library.
"""

from __future__ import annotations

import re
import unicodedata

#: Words a question is not asked for (``COMMON_WORDS`` in matching.rs).
COMMON = frozenset(
    ["a", "an", "and", "at", "by", "for", "from", "in", "is", "of", "on", "or", "the", "to", "with"]
)

#: Longest word that is indexed, in characters.
LONGEST_WORD = 40

#: Marks that belong to a word.
APOSTROPHES = "'‘’ʼ`"

#: Letters that are no base letter with a mark, as the index folds them.
PLAIN = str.maketrans(
    {"ø": "o", "ł": "l", "đ": "d", "ð": "d", "þ": "th", "ß": "ss", "æ": "ae", "œ": "oe", "ı": "i"}
)


def letters_of(text: str) -> str:
    """Keeps a text's letters and digits."""
    return "".join(letter for letter in text if letter.isalnum())


def pieces(text: str) -> list[tuple[str, list[str]]]:
    """Splits text into words as ``Folder::pieces`` of ``bookclerk-search`` does.

    Args:
        text: Any text.

    Returns:
        Each word with its other spellings: a compound's parts as one word,
        and the rest of a word after a short elision. Initials in a row are
        one word.
    """
    folded = unicodedata.normalize("NFKD", text.lower()).translate(PLAIN)
    folded = "".join(letter for letter in folded if not unicodedata.combining(letter))
    found: list[tuple[str, list[str]]] = []
    initials = 0
    for chunk in folded.split():
        start, joined, parts = len(found), "", 0
        for part in re.split(rf"(?:[^\w{APOSTROPHES}]|_)+", chunk):
            word = letters_of(part)
            if not word:
                continue
            parts += 1
            joined += word
            if len(word) > LONGEST_WORD:
                initials = 0
                continue
            single = len(word) == 1 and word.isalpha()
            if single and initials and len(found[-1][0]) < LONGEST_WORD:
                found[-1] = (found[-1][0] + word, found[-1][1])
                initials += 1
                continue
            initials = int(single)
            before, *after = re.split(f"[{APOSTROPHES}]", part, maxsplit=1)
            rest = letters_of(after[0]) if after else ""
            elided = 1 <= len(letters_of(before)) <= 2 and 3 <= len(rest) <= LONGEST_WORD
            found.append((word, [rest] if elided else []))
        if not parts:
            initials = 0
        if parts > 1 and len(found) > start + 1 and len(joined) <= LONGEST_WORD:
            found[start][1].append(joined)
    return found


def stems(text: str) -> list[str]:
    """Gives what the search index holds of a text.

    Args:
        text: Any text.

    Returns:
        The English stem of each word and of its other spellings.
    """
    return stemmed([form for word, also in pieces(text) for form in (word, *also)])


def question_stems(text: str) -> set[str]:
    """Gives what the search looks up for a question.

    Args:
        text: The question.

    Returns:
        The stems of its words without the most common ones, unless it has
        no others.
    """
    asked = [word for word, _ in pieces(text)]
    return set(stemmed([word for word in asked if word not in COMMON] or asked))


def stemmed(found: list[str]) -> list[str]:
    """Reduces words to their English stems."""
    import snowballstemmer

    result: list[str] = snowballstemmer.stemmer("english").stemWords(found)
    return result
