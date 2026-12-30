"""A test of descriptions in two languages, on works no goal trains on.

A description in one language looks for the same work's description in
another, among 100,000 other books in the catalog's own mix of languages.
``test-sets/unseen-works.jsonl`` lists the works by ids; their texts come from
the record files.
"""

from __future__ import annotations

import collections
import dataclasses
import hashlib
import random
import re
from collections.abc import Iterable
from typing import Any

from .catalog import Kind, key_of, parsed, printed_id, record_files, table, with_keys
from .export import SHORTEST
from .files import read_lines, write_lines
from .settings import Environment, Recipe
from .testsets import ANCHOR_BOOKS, LISTS, owned_authors
from .texts import DESCRIPTION_CHARS, book_text, plain

#: Files in ``data/`` that hold a goal's rows, besides ``train.jsonl``.
GOALS = ("pairs.jsonl", "second.jsonl", "phrases.jsonl")

#: Other books the test's own are hidden among.
OTHERS = 100_000

#: Shortest description a test may ask with, in characters.
SHORTEST_ASKED = 100

#: Languages a test prefers, first to last; the others follow by their code.
PREFERRED = ("eng", "ger", "spa", "fre")

#: Languages that are taken for one, because their letters tell too little.
ALIKE = {
    "bul": "rus",
    "glg": "por",
    "hrv": "srp",
    "nor": "dan",
    "slo": "cze",
    "slv": "srp",
    "ukr": "rus",
}


@dataclasses.dataclass(frozen=True)
class Text:
    """A description and the record it is from."""

    #: Key of the work or the edition.
    key: str
    #: The record's title.
    title: str
    #: The start of the description, as the model is given it.
    description: str


@dataclasses.dataclass
class Records:
    """What the record files say about described works that no goal trains on."""

    #: Titles and authors by printed work id.
    works: dict[str, tuple[str, list[str]]]
    #: The work's own description, for the works that have one.
    own: dict[str, Text]
    #: The descriptions of each work's editions.
    editions: dict[str, list[Text]]
    #: Prints of the trained works' descriptions.
    trained_texts: set[bytes]
    #: Prints of the trained works' authors and titles.
    trained_books: set[bytes]

    def texts(self, work: str) -> list[Text]:
        """Gives a work's descriptions, its own first."""
        return [*([self.own[work]] if work in self.own else []), *self.editions.get(work, ())]

    def shown(self, work: str) -> Text:
        """Gives the description that stands for a work: its own or the longest."""
        if work in self.own:
            return self.own[work]
        return max(
            self.editions[work], key=lambda t: (len(t.description), t.title, t.description, t.key)
        )


def text_print(text: str) -> bytes:
    """Marks a text by its first 300 letters and digits.

    Args:
        text: A description.

    Returns:
        The same bytes for copies that differ in case, spaces or signs.
    """
    letters = "".join(re.findall(r"\w", text.lower()))[:300]
    return hashlib.blake2b(letters.encode(), digest_size=8).digest()


def book_print(title: str, authors: Iterable[str]) -> bytes:
    """Marks a book by its title and authors, since a copy can have its own id.

    Args:
        title: Its title.
        authors: Its authors' printed ids.

    Returns:
        The same bytes for two records of one book.
    """
    return text_print("|".join(sorted(authors))) + text_print(title)


def trained_works(environment: Environment, recipe: Recipe) -> set[str]:
    """Reads which works any goal of either stage trains on.

    Args:
        environment: Where the work folder is.
        recipe: How many books the first stage uses.

    Returns:
        Printed ids.
    """
    most = max(recipe.train.books, ANCHOR_BOOKS)
    books = read_lines(environment.file("data", "train.jsonl"), most)
    works = {row["id"] for row in books}
    for name in GOALS:
        works.update(row["work"] for row in read_lines(environment.file("data", name)))
    return works


def read_records(environment: Environment, trained: set[str]) -> Records:
    """Reads the descriptions of the works that no goal trains on.

    The descriptions are read first, and then only the works and editions
    that have one: the catalog's other works would not fit in memory.

    Args:
        environment: Where the record files are.
        trained: Printed ids of the works to leave out.

    Returns:
        The works with an author, a title and a description.
    """
    import pyarrow as pa

    files = record_files(environment.paths.open_library_records)
    found = Records({}, {}, collections.defaultdict(list), set(), set())
    of_editions: dict[str, str] = {}
    of_works: dict[str, str] = {}
    for path in files:
        rows = table(path, [Kind.WORK_DESCRIPTION, Kind.EDITION_DESCRIPTION])
        for key, kind, record in parsed(rows):
            words = plain(record["text"])
            if kind is Kind.WORK_DESCRIPTION and printed_id("W", key) in trained:
                found.trained_texts.add(text_print(words))
            elif len(words) >= SHORTEST:
                kept = of_works if kind is Kind.WORK_DESCRIPTION else of_editions
                kept[key] = words[:DESCRIPTION_CHARS]
    keys = pa.array(list(of_editions), pa.string())
    for path in files:
        for key, _, record in parsed(with_keys(table(path, [Kind.EDITION]), keys)):
            work, words = record.get("work"), of_editions.pop(key)
            if work in trained:
                found.trained_texts.add(text_print(words))
            elif work:
                found.editions[work].append(Text(key, record["title"].strip(), words))
    wanted = set(of_works) | {key_of(work) for work in (*found.editions, *trained)}
    keys = pa.array(list(wanted), pa.string())
    for path in files:
        for key, _, record in parsed(with_keys(table(path, [Kind.WORK]), keys)):
            work, title, authors = printed_id("W", key), record["title"].strip(), record["authors"]
            if work in trained:
                found.trained_books.add(book_print(title, authors))
            elif title and authors:
                found.works[work] = title, authors
                if key in of_works:
                    found.own[work] = Text(key, title, of_works[key])
    found.editions = {
        work: [dataclasses.replace(t, title=t.title or found.works[work][0]) for t in texts]
        for work, texts in found.editions.items()
        if work in found.works
    }
    return found


def usable(records: Records, owned: frozenset[str]) -> dict[str, list[Text]]:
    """Picks the works that are new to a model, and their texts that are.

    Args:
        records: What the record files say.
        owned: Authors of the audiobooks of the last step.

    Returns:
        The texts by work. A work goes when an owned audiobook's author wrote
        it, or a trained work has its title and authors. A text goes when a
        trained work or another of these has it too.
    """
    works = [
        work
        for work, (title, authors) in records.works.items()
        if owned.isdisjoint(authors) and book_print(title, authors) not in records.trained_books
    ]
    marks = {work: [text_print(t.description) for t in records.texts(work)] for work in works}
    count = collections.Counter(mark for found in marks.values() for mark in set(found))
    return {
        work: [
            text
            for text, mark in zip(records.texts(work), marks[work], strict=True)
            if count[mark] == 1 and mark not in records.trained_texts
        ]
        for work in works
    }


def two_languages(texts: Iterable[tuple[str | None, Text]]) -> list[tuple[str, Text]]:
    """Picks the two descriptions a work is tested with.

    Args:
        texts: The work's descriptions with their languages.

    Returns:
        The longest one in each of the two most preferred languages; nothing
        when there are no two languages that differ enough.
    """
    longest: dict[str, Text] = {}
    for language, text in texts:
        known = longest.get(language) if language else None
        if language and (known is None or len(text.description) > len(known.description)):
            longest[language] = text
    order = {name: place for place, name in enumerate(PREFERRED)}
    names = sorted(longest, key=lambda name: (order.get(name, len(order)), name))
    for name in names[1:]:
        if ALIKE.get(name, name) != ALIKE.get(names[0], names[0]):
            return [(names[0], longest[names[0]]), (name, longest[name])]
    return []


def find_works(environment: Environment, records: Records, new: dict[str, list[Text]]) -> str:
    """Lists the works that have descriptions in two languages.

    This made the committed list, except for six works whose translation
    is a work of its own in the catalog. No embedding model takes part, since that
    would favor the model that picks.

    Args:
        environment: Where the general text is and the list goes.
        records: What the record files say.
        new: What ``usable`` gave.

    Returns:
        A summary with counts only.
    """
    from .languages import Languages

    general = read_lines(environment.file("data", "general.jsonl"))
    languages = Languages((row["src"], row["text"]) for row in general)
    rows: list[dict[str, Any]] = []
    for work in sorted(new):
        long = [t for t in new[work] if len(t.description) >= SHORTEST_ASKED]
        both = two_languages((languages.of(t.description), t) for t in long)
        if both:
            texts = [[language, text.key] for language, text in both]
            rows.append({"works": [work], "authors": records.works[work][1], "texts": texts})
    write_lines(environment.file("data", "unseen-works.jsonl"), rows)
    pairs = collections.Counter("-".join(name for name, _ in row["texts"]) for row in rows)
    return f"{len(rows)} works found: {dict(pairs.most_common(10))}"


def unseen(environment: Environment, recipe: Recipe, find: bool = False) -> str:
    """Writes ``unseen.jsonl`` and ``unseen-others.jsonl`` to ``data/``.

    Args:
        environment: Where the record files and the work folder are.
        recipe: How many books the first stage trains on.
        find: Write a new list of works instead, for ``test-sets/``.

    Returns:
        A summary with counts only.
    """
    records = read_records(environment, trained_works(environment, recipe))
    new = usable(records, owned_authors(environment))
    if find:
        return find_works(environment, records, new)
    listed = list(read_lines(LISTS / "unseen-works.jsonl"))
    tests = []
    for row in listed:
        texts = {text.key: text for work in row["works"] for text in new.get(work, ())}
        if all(key in texts for _, key in row["texts"]):
            tests.append(row | {"texts": [filled(name, texts[key]) for name, key in row["texts"]]})
    taken = {work for row in listed for work in row["works"]}
    free = sorted(work for work in new if work not in taken and records.shown(work) in new[work])
    random.Random(1).shuffle(free)
    write_lines(environment.file("data", "unseen.jsonl"), tests)
    others = write_lines(
        environment.file("data", "unseen-others.jsonl"),
        (filled(None, records.shown(work)) | {"work": work} for work in free[:OTHERS]),
    )
    return (
        f"{len(tests)} of {len(listed)} listed works are unseen and still described, "
        f"among {others} of {len(free)} other books"
    )


def filled(language: str | None, text: Text) -> dict[str, Any]:
    """Writes a description as the tests read it.

    Args:
        language: Its language, when the list names one.
        text: The description.

    Returns:
        The language and the text a book is embedded from.
    """
    return {"language": language, "text": book_text(text.title, text.description)}
