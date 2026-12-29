"""Reads the global catalog's record files.

``tools/catalog/records.ts`` defines them: Parquet files whose rows hold a
record's id as 32 hex digits (``key``), what the row says (``kind``) and the
record as JSON (``name``).
"""

from __future__ import annotations

import enum
import hashlib
import json
from collections.abc import Collection, Iterable, Iterator
from pathlib import Path
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    import pyarrow as pa

#: Crockford's base 32, which printed catalog ids use.
DIGITS = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

#: Finds the work and the only language in an edition's JSON. An edition that
#: names several languages does not match.
ONE_LANGUAGE = r'"work":"(?P<work>W[0-9A-Z]{26})".*"languages":\["(?P<language>[a-z]{3})"\]'


class Kind(enum.IntEnum):
    """The kinds of row the steps read (``RECORD_KINDS`` in records.ts)."""

    EDITION = 1
    WORK = 2
    PERSON = 3
    WORK_DESCRIPTION = 5
    EDITION_DESCRIPTION = 6
    WORK_FACTS = 8
    PERSON_FACTS = 10
    #: Facts about a work that come from one of its editions.
    WORK_EDITION_FACTS = 15


def printed_id(letter: str, key: str) -> str:
    """Writes a record's key as the catalog prints ids.

    Args:
        letter: ``W`` for a work, ``P`` for a person.
        key: 32 hex digits.

    Returns:
        The letter and 26 base-32 digits.
    """
    number = int(key, 16)
    return letter + "".join(DIGITS[number >> shift & 31] for shift in range(125, -1, -5))


def key_of(printed: str) -> str:
    """Turns a printed id back into a record's key.

    Args:
        printed: What ``printed_id`` gave.

    Returns:
        32 hex digits.
    """
    number = 0
    for digit in printed[1:]:
        number = number << 5 | DIGITS.index(digit)
    return f"{number:032x}"


def open_library_key(name: str) -> str:
    """Derives the record key of an Open Library id, as ids.ts does.

    Args:
        name: Such as ``OL52267W``.

    Returns:
        32 hex digits.
    """
    return hashlib.sha256(f"bookclerk-catalog:ol:{name}".encode()).digest()[:16].hex()


def record_files(folder: Path, limit: int | None = None) -> list[Path]:
    """Lists a folder's record files in order.

    Args:
        folder: The folder.
        limit: Most files to give, for a trial.

    Returns:
        The files.

    Raises:
        FileNotFoundError: There is none.
    """
    found = sorted(folder.glob("*.parquet"))[:limit]
    if not found:
        raise FileNotFoundError(f"no .parquet files in {folder}")
    return found


def table(path: Path, kinds: Collection[Kind]) -> pa.Table:
    """Reads the rows of some kinds from one file.

    Args:
        path: The record file.
        kinds: The kinds wanted.

    Returns:
        A table with the columns ``key``, ``name`` and ``kind``.
    """
    import pyarrow as pa
    import pyarrow.compute as pc
    import pyarrow.parquet as pq

    rows = pq.read_table(path, columns=["key", "name", "kind"], use_threads=False)
    wanted = pa.array([int(kind) for kind in kinds], rows["kind"].type)
    return rows.filter(pc.is_in(rows["kind"], wanted))


def whole_records(tables: Iterable[pa.Table]) -> Iterator[pa.Table]:
    """Keeps all rows of a record together when files end inside it.

    Args:
        tables: What ``table`` gave for each file, in the files' order, which
            is that of the keys.

    Yields:
        The same rows. The last record of each table comes with the next one.
    """
    import pyarrow as pa
    import pyarrow.compute as pc

    held: pa.Table | None = None
    for rows in tables:
        if held is not None:
            rows = pa.concat_tables([held, rows])
        if len(rows):
            last = pc.equal(rows["key"], rows["key"][-1])
            held = rows.filter(last)
            yield rows.filter(pc.invert(last))
    if held is not None:
        yield held


def with_keys(rows: pa.Table, keys: pa.Array) -> pa.Table:
    """Keeps the rows of some records.

    Parsing every record's JSON takes far longer than looking at the keys.

    Args:
        rows: What ``table`` gave.
        keys: The records' keys, as text.

    Returns:
        Their rows.
    """
    import pyarrow.compute as pc

    return rows.filter(pc.is_in(rows["key"], value_set=keys))


def parsed(rows: pa.Table) -> Iterator[tuple[str, Kind, dict[str, Any]]]:
    """Goes through a table's rows.

    Args:
        rows: What ``table`` gave, or a part of it.

    Yields:
        Each row's key, kind and parsed record.
    """
    columns = (rows[name].to_pylist() for name in ("key", "name", "kind"))
    for key, name, kind in zip(*columns, strict=True):
        yield key, Kind(kind), json.loads(name)
