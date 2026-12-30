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
from typing import Any

from .catalog import Kind, open_library_key, parsed, printed_id, record_files, table, with_keys
from .files import read_lines, write_json, write_lines
from .settings import Environment, SettingsError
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

    def allows(self, row: dict[str, Any]) -> bool:
        """Says whether a row of a data file may be trained on.

        Args:
            row: The row.

        Returns:
            False for a work or an author that is left out.
        """
        work = row.get("work") or row.get("id") or ""
        return not self.covers(work, "", authors_of(row))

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
    unseen = list(read_lines(LISTS / "unseen-works.jsonl"))
    names = (LISTS / "genre-test-authors.txt").read_text(encoding="utf-8").split()
    names += [author for book in development for author in book["authors"]]
    authors = {printed_id("P", open_library_key(name)) for name in names}
    works = {printed_id("W", open_library_key(book["work"])) for book in test + development}
    authors.update(author for row in unseen for author in row["authors"])
    works.update(work for row in unseen for work in row["works"])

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
        Printed ids; empty when no audiobooks are listed.

    Raises:
        SettingsError: Audiobooks are listed, and ``left-out`` has not run.
    """
    path = environment.file(*OWNED_AUTHORS)
    if environment.paths.own_books is not None and not path.exists():
        raise SettingsError("paths.own_books is set: run left-out first")
    return frozenset(json.loads(path.read_text(encoding="utf-8"))) if path.exists() else frozenset()


def find_owned_authors(environment: Environment) -> str:
    """Finds the authors of the owned audiobooks in the catalog.

    People are matched by any of their names, so those who share one with
    such an author are left out too.

    Args:
        environment: Where the audiobooks' list and the record files are.

    Returns:
        A summary with counts only.
    """
    if environment.paths.own_books is None:
        return "no audiobooks are listed in paths.own_books"
    names = {n for book in read_lines(environment.paths.own_books) for n in book["authors"]}
    wanted = {form for name in names for form in name_forms(name)}
    found: set[str] = set()
    for path in record_files(environment.paths.open_library_records):
        for key, _, record in parsed(table(path, [Kind.PERSON])):
            known = (record["name"], *record.get("alternateNames", ()))
            if any(not wanted.isdisjoint(name_forms(name)) for name in known):
                found.add(printed_id("P", key))
    write_json(environment.file(*OWNED_AUTHORS), sorted(found))
    return f"{len(names)} names, {len(found)} people left out"


#: Books from the start of ``train.jsonl`` that the last step holds the model
#: steady on, whatever number the first stage trained on.
ANCHOR_BOOKS = 20_000

#: Files in ``data/`` that scores are taken on while a model is made. Each is
#: drawn on its own, so a book of one can be a training row of another goal.
DEVELOPMENT = (
    "val.jsonl",
    "series-dev.jsonl",
    "pairs-dev.jsonl",
    "second-dev.jsonl",
    "phrases-dev.jsonl",
)


def authors_of(row: dict[str, Any]) -> list[str]:
    """Gives a row's authors.

    Args:
        row: A row of any data file.

    Returns:
        Printed ids. Rows of pairs once named only the first author, ``g``;
        general text has none.
    """
    return row.get("authors") or ([row["g"]] if row.get("g") else [])


def not_trained_on(environment: Environment) -> LeftOut:
    """Gathers what no goal of either stage may train on.

    Args:
        environment: Where the work folder is.

    Returns:
        The owned audiobooks' authors, and the works and all authors of every
        development file. Files of steps that did not run are passed over.
    """
    authors = set(owned_authors(environment))
    works: set[str] = set()
    for name in DEVELOPMENT:
        path = environment.file("data", name)
        if path.exists():
            for row in read_lines(path):
                authors.update(authors_of(row))
                works.update(row[key] for key in ("id", "work") if key in row)
    return LeftOut(frozenset(authors), frozenset(works), frozenset())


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
