"""Pairs of texts that should land close together.

``translations`` pairs a work's titles, or its editions' descriptions, in two
languages. ``second_descriptions`` pairs two different descriptions of one
work. Both write rows of the same shape::

    {"kind", "a", "b", "la", "lb", "work", "g", "authors"}

with the two texts, their languages, the work and its first author.
"""

from __future__ import annotations

import collections
import itertools
import random
from collections.abc import Iterator
from typing import TYPE_CHECKING, Any

from .catalog import (
    ONE_LANGUAGE,
    Kind,
    key_of,
    parsed,
    printed_id,
    record_files,
    table,
    whole_records,
    with_keys,
)
from .files import bucket, write_lines
from .settings import Environment, Recipe
from .testsets import LeftOut, left_out, owned_authors
from .texts import DESCRIPTION_CHARS, book_text, plain, runs, words

if TYPE_CHECKING:
    import numpy as np
    import pyarrow as pa

# fmt: off
#: Languages paired; rarer ones are too often mislabelled.
LANGUAGES = frozenset((
    "eng", "ger", "spa", "fre", "ita", "dut", "por", "rus", "swe", "dan", "nor", "fin", "pol",
    "cze", "hun", "tur", "ara", "chi", "jpn", "kor", "rum", "gre", "cat", "heb", "ukr", "bul",
    "hrv", "srp", "slo", "slv", "lit", "lav", "est", "ice", "ind", "vie", "hin", "per",
))
# fmt: on

#: Most pairs of titles and of descriptions that are scored.
MOST = {"title": 150_000, "desc": 40_000}

#: Largest share of common words; more says the texts are the same.
SAME_WORDS = {"title": 0.6, "desc": 0.5}

#: Least similarity by the base model; less says the texts are of two books.
LEAST_ALIKE = {"title": 0.35, "desc": 0.4}

#: Shortest edition description kept, in characters.
SHORTEST_EDITION = 50

#: Shortest description paired, in characters.
SHORTEST_PAIRED = 100

#: Largest share of common four-word runs in two "different" descriptions.
COMMON_RUNS = 0.15


def works_in_two_languages(environment: Environment) -> set[int]:
    """Finds works whose one-language editions name two or more languages.

    Args:
        environment: Where the record files are.

    Returns:
        Python's ``hash`` of each work's printed id, which only this process
        can compare with. Tens of millions of editions fit in memory as
        hashes and not as text.
    """
    import numpy as np

    works: list[np.ndarray] = []
    spoken: list[np.ndarray] = []
    numbers: dict[str, int] = {}
    for work, language, _ in one_language_editions(environment):
        works.append(np.fromiter((hash(w) for w in work.to_pylist()), np.int64, len(work)))
        found = language.to_pylist()
        spoken.append(np.array([numbers.setdefault(x, len(numbers)) for x in found], np.int16))
    work_hash, language_number = np.concatenate(works), np.concatenate(spoken)
    order = np.lexsort((language_number, work_hash))
    work_hash, language_number = work_hash[order], language_number[order]
    changes = (work_hash[1:] == work_hash[:-1]) & (language_number[1:] != language_number[:-1])
    return set(work_hash[1:][changes].tolist())


def one_language_editions(
    environment: Environment,
) -> Iterator[tuple[pa.Array, pa.Array, pa.Table]]:
    """Reads the editions that name exactly one language.

    Args:
        environment: Where the record files are.

    Yields:
        For each file, the works, the languages and the rows, side by side.
    """
    import pyarrow.compute as pc

    for path in record_files(environment.paths.open_library_records):
        rows = table(path, [Kind.EDITION])
        found = pc.extract_regex(rows["name"], ONE_LANGUAGE).combine_chunks()
        valid = pc.is_valid(found)
        found = found.filter(valid)
        yield found.field("work"), found.field("language"), rows.filter(valid)


def by_language(environment: Environment, tests: LeftOut) -> Iterator[dict[str, Any]]:
    """Gathers each work's titles and descriptions by language.

    Args:
        environment: Where the record files are.
        tests: What to leave out.

    Yields:
        ``work``, ``authors``, ``title`` (the most common one by language)
        and ``desc`` (the longest one by language).
    """
    import pyarrow as pa

    several = works_in_two_languages(environment)
    titles: dict[str, dict[str, collections.Counter[str]]] = {}
    editions: dict[str, tuple[str, str]] = {}
    for found, _, rows in one_language_editions(environment):
        wanted = [hash(work) in several and work not in tests.works for work in found.to_pylist()]
        for key, _, edition in parsed(rows.filter(pa.array(wanted, pa.bool_()))):
            language, title = edition["languages"][0], edition["title"].strip()
            if title:
                spoken = titles.setdefault(edition["work"], {})
                spoken.setdefault(language, collections.Counter())[title] += 1
                editions[key] = (edition["work"], language)

    works: dict[str, dict[str, Any]] = {}
    descriptions: dict[str, dict[str, str]] = collections.defaultdict(dict)
    longest: dict[tuple[str, str], int] = {}
    keys = pa.array([*map(key_of, titles), *editions], pa.string())
    for path in record_files(environment.paths.open_library_records):
        rows = with_keys(table(path, [Kind.WORK, Kind.EDITION_DESCRIPTION]), keys)
        for key, kind, record in parsed(rows):
            if kind is Kind.WORK:
                works[printed_id("W", key)] = record
            elif key in editions:
                work, language = editions[key]
                text = plain(record["text"])
                if len(text) >= max(SHORTEST_PAIRED, longest.get((work, language), 0) + 1):
                    longest[work, language] = len(text)
                    descriptions[work][language] = text[:DESCRIPTION_CHARS]

    for work, spoken in titles.items():
        if work not in works or not works[work]["authors"]:
            continue
        record = works[work]
        common = {language: count.most_common(1)[0][0] for language, count in spoken.items()}
        names = [record["title"], *common.values()]
        if any(tests.covers(work, name, record["authors"]) for name in names):
            continue
        texts = descriptions.get(work, {})
        if len({"".join(words(title)) for title in common.values()}) < 2 and len(texts) < 2:
            continue
        yield {
            "work": work,
            "authors": record["authors"],
            "title": common,
            "desc": texts,
        }


def candidates(work: dict[str, Any], chance: random.Random) -> Iterator[dict[str, Any]]:
    """Pairs one work's texts across languages, without copies.

    Args:
        work: What ``by_language`` gave.
        chance: The random numbers to use.

    Yields:
        At most three pairs of titles and three of descriptions.
    """
    for kind in ("title", "desc"):
        texts = work[kind]
        spoken = sorted((x for x in texts if x in LANGUAGES), key=lambda x: x != "eng")
        choices = list(itertools.combinations(spoken, 2))
        for first, second in chance.sample(choices, min(len(choices), 3)):
            a, b = words(texts[first]), words(texts[second])
            shared = len(set(a) & set(b)) / max(1, min(len(set(a)), len(set(b))))
            short = min(len(" ".join(a)), len(" ".join(b))) < 5
            if shared <= SAME_WORDS[kind] and not short:
                yield {
                    "kind": kind,
                    "a": texts[first][:DESCRIPTION_CHARS],
                    "b": texts[second][:DESCRIPTION_CHARS],
                    "la": first,
                    "lb": second,
                    "work": work["work"],
                    "g": work["authors"][0],
                    "authors": work["authors"],
                }


def translations(environment: Environment, recipe: Recipe) -> str:
    """Writes ``pairs.jsonl`` and, for testing, ``pairs-dev.jsonl``.

    The base model drops pairs it finds unlike: wrong language labels and
    editions that hold several books.

    Args:
        environment: Where the record files and the work folder are.
        recipe: Which base model to use.

    Returns:
        A summary with the counts.
    """
    from .models import load

    chance = random.Random(3)
    tests = left_out(environment).and_authors(owned_authors(environment))
    rows = [row for work in by_language(environment, tests) for row in candidates(work, chance)]
    chance.shuffle(rows)
    rows = [
        row
        for kind, most in MOST.items()
        for row in itertools.islice((r for r in rows if r["kind"] == kind), most)
    ]
    model = load(environment, recipe.base, max_tokens=192)
    sides: list[np.ndarray] = [model.embed([row[side] for row in rows]) for side in ("a", "b")]
    alike = (sides[0] * sides[1]).sum(1)
    for row, value in zip(rows, alike, strict=True):
        row["sim"] = round(float(value), 3)
    rows = [row for row in rows if row["sim"] >= LEAST_ALIKE[row["kind"]]]
    held = [row for row in rows if bucket("pairs", row["g"], 100) < 6]
    kept = [row for row in rows if bucket("pairs", row["g"], 100) >= 6]
    write_lines(environment.file("data", "pairs-dev.jsonl"), held)
    write_lines(environment.file("data", "pairs.jsonl"), kept)
    kinds = collections.Counter(row["kind"] for row in kept)
    return f"{kinds['title']} title pairs, {kinds['desc']} description pairs, {len(held)} held out"


def different(own: str, others: list[tuple[str, str | None]]) -> Iterator[tuple[Any, Any]]:
    """Pairs descriptions of one work that do not repeat each other.

    Args:
        own: The work's own description; short ones are not paired.
        others: Its editions' descriptions with their languages.

    Yields:
        At most three pairs, each side a text and its language.
    """
    texts: list[tuple[str, str | None]] = []
    if len(own) >= SHORTEST_PAIRED:
        texts.append((own[:DESCRIPTION_CHARS], None))
    texts += [other for other in others if len(other[0]) >= SHORTEST_PAIRED][:8]
    found = [runs(text, 4) for text, _ in texts]
    count = 0
    for a, b in itertools.combinations(range(len(texts)), 2):
        if len(found[a] & found[b]) <= COMMON_RUNS * min(len(found[a]), len(found[b])):
            yield texts[a], texts[b]
            count += 1
            if count == 3:
                return


def second_descriptions(environment: Environment) -> str:
    """Writes ``second.jsonl`` and, for testing, ``second-dev.jsonl``.

    Args:
        environment: Where the record files and the work folder are.

    Returns:
        A summary with the counts.
    """
    import pyarrow as pa

    tests, owned = left_out(environment), owned_authors(environment)
    files = record_files(environment.paths.open_library_records)
    descriptions: dict[str, str] = {}
    for path in files:
        for key, _, record in parsed(table(path, [Kind.EDITION_DESCRIPTION])):
            text = plain(record["text"])
            if len(text) >= SHORTEST_EDITION:
                descriptions[key] = text[:DESCRIPTION_CHARS]
    editions: dict[str, set[tuple[str, str | None]]] = collections.defaultdict(set)
    wanted = pa.array(list(descriptions), pa.string())
    for path in files:
        rows = table(path, [Kind.EDITION])
        for key, _, edition in parsed(with_keys(rows, wanted)):
            if work := edition.get("work"):
                spoken = edition["languages"]
                editions[work].add((descriptions[key], spoken[0] if len(spoken) == 1 else None))

    pairs = []
    wanted = pa.array([key_of(work) for work in editions], pa.string())
    kinds = [Kind.WORK, Kind.WORK_DESCRIPTION]
    for rows in whole_records(with_keys(table(path, kinds), wanted) for path in files):
        works: dict[str, dict[str, Any]] = {}
        own: dict[str, str] = {}
        for key, kind, record in parsed(rows):
            work = printed_id("W", key)
            if kind is Kind.WORK:
                works[work] = record
            else:
                own[work] = plain(record["text"])
        for work, record in works.items():
            title, authors = record["title"], record["authors"]
            if not authors or not title.strip() or tests.covers(work, title, authors):
                continue
            if not owned.isdisjoint(authors):
                continue
            # Longest first; the language only settles ties, unknown first.
            others = sorted(editions[work], key=lambda x: (-len(x[0]), x[0], x[1] or ""))
            for (a, la), (b, lb) in different(own.get(work, ""), others):
                first = book_text(title, a)
                row = {"kind": "second", "a": first, "b": b, "la": la, "lb": lb}
                pairs.append(row | {"work": work, "g": authors[0], "authors": authors})
    held = [row for row in pairs if bucket("second", row["g"], 20) == 0]
    kept = [row for row in pairs if bucket("second", row["g"], 20) != 0]
    write_lines(environment.file("data", "second-dev.jsonl"), held)
    write_lines(environment.file("data", "second.jsonl"), kept)
    return f"{len(kept)} pairs of descriptions, {len(held)} held out"
