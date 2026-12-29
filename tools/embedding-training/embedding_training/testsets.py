"""The test books, and keeping them out of training.

``test-sets/`` lists the books of the tests with their labels but without
their descriptions, which come from the catalog's record files (``test-books``)
and from Wikipedia (``wikipedia``).
"""

from __future__ import annotations

import dataclasses
import json
from collections.abc import Iterable
from pathlib import Path

from .catalog import Kind, open_library_key, parsed, printed_id, record_files, table, with_keys
from .files import read_lines, write_json, write_lines
from .settings import Environment
from .texts import book_text, name_forms, plain

#: The committed lists.
LISTS = Path(__file__).resolve().parents[1] / "test-sets"

#: Where ``left-out`` keeps the authors of the owned audiobooks.
OWNED_AUTHORS = ("data", "drop-authors.json")


@dataclasses.dataclass(frozen=True)
class LeftOut:
    """What no training row may touch."""

    #: Printed ids of authors.
    authors: frozenset[str]
    #: Printed ids of works.
    works: frozenset[str]
    #: Titles in lowercase; a copy of a test book can have an id of its own.
    titles: frozenset[str]

    def covers(self, work: str, title: str, authors: Iterable[str]) -> bool:
        """Says whether a work has to stay out of training.

        Args:
            work: Its printed id.
            title: Its title.
            authors: Its authors' printed ids.

        Returns:
            True for a test's work, title or author.
        """
        return (
            work in self.works
            or title.lower() in self.titles
            or not self.authors.isdisjoint(authors)
        )

    def and_authors(self, authors: frozenset[str]) -> LeftOut:
        """Leaves out more authors.

        Args:
            authors: Their printed ids.

        Returns:
            A copy that also covers every work with one of them among its
            authors, first or not.
        """
        return dataclasses.replace(self, authors=self.authors | authors)


def left_out(environment: Environment) -> LeftOut:
    """Gathers the works, titles and authors of every test.

    Args:
        environment: Where the Wikidata record files are.

    Returns:
        What to leave out. Authors of owned audiobooks are not in it.
    """
    test = list(read_lines(LISTS / "genre-test.jsonl"))
    development = list(read_lines(LISTS / "genre-dev.jsonl"))
    novels = list(read_lines(LISTS / "translated-titles.jsonl"))
    names = (LISTS / "genre-test-authors.txt").read_text(encoding="utf-8").split()
    names += [author for book in development for author in book["authors"]]
    authors = {printed_id("P", open_library_key(name)) for name in names}
    works = {printed_id("W", open_library_key(book["work"])) for book in test + development}

    items = {novel["item"] for novel in novels}
    writers = {author for novel in novels for author in novel["authors"]}
    kinds = (Kind.WORK_FACTS, Kind.PERSON_FACTS, Kind.WORK_EDITION_FACTS)
    for path in record_files(environment.paths.wikidata_records):
        for key, kind, record in parsed(table(path, kinds)):
            if kind is Kind.PERSON_FACTS:
                if record["qid"] in writers:
                    authors.add(printed_id("P", key))
            elif record["qid"] in items:
                works.add(printed_id("W", key))
    titles = {book["title"].lower() for book in test}
    return LeftOut(frozenset(authors), frozenset(works), frozenset(titles))


def owned_authors(environment: Environment) -> frozenset[str]:
    """Reads the authors of the owned audiobooks.

    Their other books take no part in either stage, so that the held-out
    audiobooks test both fairly.

    Args:
        environment: Where the work folder is.

    Returns:
        Printed ids; empty when ``left-out`` has not run.
    """
    path = environment.file(*OWNED_AUTHORS)
    return frozenset(json.loads(path.read_text(encoding="utf-8"))) if path.exists() else frozenset()


def find_owned_authors(environment: Environment) -> str:
    """Finds the authors of the owned audiobooks in the catalog.

    People are matched by name, so those who share a name with such an author
    are left out too.

    Args:
        environment: Where the audiobooks' list and the record files are.

    Returns:
        A summary with counts only.
    """
    names: set[str] = set()
    if environment.paths.own_books is not None:
        names = {n for book in read_lines(environment.paths.own_books) for n in book["authors"]}
    wanted = {form for name in names for form in name_forms(name) if len(form) > 4}
    found: set[str] = set()
    if wanted:
        for path in record_files(environment.paths.open_library_records):
            for key, _, record in parsed(table(path, [Kind.PERSON])):
                if not wanted.isdisjoint(name_forms(record["name"])):
                    found.add(printed_id("P", key))
    write_json(environment.file(*OWNED_AUTHORS), sorted(found))
    return f"{len(names)} names, {len(found)} people left out"


def write_test_books(environment: Environment) -> str:
    """Adds the descriptions to the lists of test books.

    Args:
        environment: Where the record files and the work folder are.

    Returns:
        A summary that says how many books have no description any more.
    """
    import pyarrow as pa

    lists = {
        name: list(read_lines(LISTS / f"{name}.jsonl")) for name in ("genre-test", "genre-dev")
    }
    keys = {open_library_key(book["work"]) for books in lists.values() for book in books}
    wanted = pa.array(sorted(keys), pa.string())
    descriptions: dict[str, str] = {}
    for path in record_files(environment.paths.open_library_records):
        rows = table(path, [Kind.WORK_DESCRIPTION])
        for key, _, record in parsed(with_keys(rows, wanted)):
            descriptions[key] = plain(record["text"])
    summary = []
    for name, books in lists.items():
        kept = []
        for book in books:
            description = descriptions.get(open_library_key(book["work"]))
            if description:
                kept.append(book | {"text": book_text(book["title"], description)})
        write_lines(environment.file("data", f"{name}.jsonl"), kept)
        summary.append(f"{name}: {len(kept)} of {len(books)} books have a description")
    return "; ".join(summary)
