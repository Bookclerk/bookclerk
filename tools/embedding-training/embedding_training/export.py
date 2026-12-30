"""Writes the books the first stage trains on.

Reads every work with a description from the record files, leaves out the
tests' books and authors, and splits the rest by author.
"""

from __future__ import annotations

import collections
import random
from collections.abc import Iterable
from typing import TYPE_CHECKING, Any

from .catalog import Kind, parsed, printed_id, record_files, table, whole_records
from .files import bucket, write_json, write_lines
from .settings import Environment, Recipe
from .testsets import left_out
from .texts import book_text, plain

if TYPE_CHECKING:
    import pyarrow as pa

#: Shortest description worth training on, in characters.
SHORTEST = 50

#: Held-out share of the author groups, in thousandths.
HELD_OUT = 20

#: Groups with more works stay in training. Shared pen names and "Anonymous"
#: join thousands of authors into one group.
LARGEST_GROUP = 5000


class Groups:
    """Joins authors who share a work, directly or through others."""

    def __init__(self) -> None:
        """Starts with nobody joined."""
        self.parent: dict[str, str] = {}

    def find(self, name: str) -> str:
        """Gives the name that stands for a member's group.

        Args:
            name: A member; a new one starts a group of its own.

        Returns:
            One member, the same for everybody in the group.
        """
        while self.parent.setdefault(name, name) != name:
            self.parent[name] = self.parent[self.parent[name]]
            name = self.parent[name]
        return name

    def join(self, names: Iterable[str]) -> None:
        """Puts several members in one group.

        Args:
            names: The members.
        """
        first, *others = names
        for other in others:
            self.parent[self.find(other)] = self.find(first)


def wikidata_series(environment: Environment) -> dict[str, list[str]]:
    """Reads which series each work belongs to.

    Facts stated about the work itself come first. Without them, those of the
    edition with the lowest Wikidata number count, as in records.ts.

    Args:
        environment: Where the Wikidata record files are.

    Returns:
        Series ids by the work's key.
    """
    own: dict[str, dict[str, Any]] = {}
    through: dict[str, dict[str, Any]] = {}
    for path in record_files(environment.paths.wikidata_records):
        for key, kind, record in parsed(table(path, [Kind.WORK_FACTS, Kind.WORK_EDITION_FACTS])):
            if kind is Kind.WORK_FACTS:
                own[key] = record
            elif key not in through or int(record["qid"][1:]) < int(through[key]["qid"][1:]):
                through[key] = record
    facts = through | own
    return {
        key: [name for s in record.get("series", []) if (name := s.get("id") or s.get("qid"))]
        for key, record in facts.items()
    }


def languages(
    environment: Environment, works: dict[str, dict[str, Any]], limit: int | None
) -> dict[str, str]:
    """Finds each work's language: the one most of its editions name.

    Args:
        environment: Where the record files are.
        works: The works wanted, by printed id.
        limit: Most record files to read, for a trial.

    Returns:
        Three-letter language codes by work; unknown ones are left out.
    """
    import pyarrow as pa
    import pyarrow.compute as pc

    counts: dict[str, collections.Counter[str]] = collections.defaultdict(collections.Counter)
    wanted = pa.array(list(works), pa.string())
    for path in record_files(environment.paths.open_library_records, limit):
        rows = table(path, [Kind.EDITION])
        found = pc.extract_regex(rows["name"], r'"work":"(?P<work>W[0-9A-Z]{26})"')
        of_wanted: pa.Table = rows.filter(pc.is_in(pc.struct_field(found, "work"), wanted))
        for _, _, edition in parsed(of_wanted):
            counts[edition["work"]].update(edition["languages"])
    return {work: found.most_common(1)[0][0] for work, found in counts.items() if found}


def export(environment: Environment, recipe: Recipe, limit: int | None = None) -> str:
    """Writes ``train.jsonl``, ``val.jsonl``, ``series-dev.jsonl`` and counts.

    The order of the rows is random, so that the first million are a fair
    sample. The series test takes books past the last row that is trained on.

    Args:
        environment: Where the record files and the work folder are.
        recipe: How many rows are trained on.
        limit: Most Open Library record files to read, for a trial.

    Returns:
        A summary with the counts.
    """
    tests = left_out(environment)
    series = wikidata_series(environment)
    counts: collections.Counter[str] = collections.Counter()
    works: dict[str, dict[str, Any]] = {}
    files = record_files(environment.paths.open_library_records, limit)
    for rows in whole_records(table(path, [Kind.WORK, Kind.WORK_DESCRIPTION]) for path in files):
        descriptions: dict[str, str] = {}
        records: dict[str, dict[str, Any]] = {}
        for key, kind, record in parsed(described(rows)):
            if kind is Kind.WORK:
                records[key] = record
            else:
                descriptions[key] = plain(record["text"])
        for key, record in records.items():
            work, title, authors = printed_id("W", key), record["title"], record["authors"]
            description = descriptions[key]
            counts["described"] += 1
            if len(description) < SHORTEST or not title.strip():
                counts["too short or untitled"] += 1
            elif not authors:
                counts["no author"] += 1
            elif tests.covers(work, title, authors):
                counts["of a test"] += 1
            else:
                works[work] = {
                    "id": work,
                    "title": title,
                    "authors": authors,
                    "text": book_text(title, description),
                    "series": series.get(key, []),
                    "chars": len(description),
                }
    known = languages(environment, works, limit)
    groups = Groups()
    for work, row in works.items():
        row["lang"] = known.get(work)
        groups.join(row["authors"])
    sizes = collections.Counter(groups.find(row["authors"][0]) for row in works.values())

    train: list[dict[str, Any]] = []
    held: list[dict[str, Any]] = []
    order = list(works)
    random.Random(7).shuffle(order)
    for work in order:
        group = groups.find(works[work]["authors"][0])
        out = sizes[group] <= LARGEST_GROUP and bucket("split1", group, 1000) < HELD_OUT
        (held if out else train).append(works[work])
    write_lines(environment.file("data", "train.jsonl"), train)
    write_lines(environment.file("data", "val.jsonl"), held)
    unseen = in_series(train[recipe.train.books :])
    write_lines(environment.file("data", "series-dev.jsonl"), unseen)
    counts.update({"training": len(train), "validation": len(held), "series test": len(unseen)})
    spoken = collections.Counter(row["lang"] or "unknown" for row in works.values())
    write_json(
        environment.file("data", "counts.json"),
        {"works": counts, "languages": dict(spoken.most_common(40))},
    )
    return ", ".join(f"{name} {count}" for name, count in counts.items())


def described(rows: pa.Table) -> pa.Table:
    """Keeps the works that have a description, with their descriptions.

    Parsing the JSON of every work takes far longer than looking at the keys.

    Args:
        rows: Works and work descriptions, both rows of a work together.

    Returns:
        The rows of works with both.
    """
    import pyarrow.compute as pc

    keys = {
        kind: rows.filter(pc.equal(rows["kind"], int(kind)))["key"].combine_chunks()
        for kind in (Kind.WORK, Kind.WORK_DESCRIPTION)
    }
    both = pc.and_(*(pc.is_in(rows["key"], value_set=found) for found in keys.values()))
    return rows.filter(both)


def in_series(rows: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Picks the books of the series test.

    Args:
        rows: Books that are not trained on.

    Returns:
        Those that share a series with another of them.
    """
    counts = collections.Counter(name for row in rows for name in set(row["series"]))
    return [
        {name: row[name] for name in ("id", "text", "series", "authors")}
        for row in rows
        if any(counts[name] > 1 for name in row["series"])
    ]
