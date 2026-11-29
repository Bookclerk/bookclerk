"""Paging and hash-delta helpers for a storefront's ``scan``.

A store page can hold more titles than one reply may carry
(``MAX_SCAN_PAGE_BOOKS``). :func:`scan_page` fetches the store page the cursor
names, returns the next slice of it, and writes a cursor that names both the
store page and the slice, so the plugin pages once and stays stateless
between calls. Cursors match the TypeScript SDK's ``scanPage``. Inside a
workerd isolate, import it as ``from bookclerk_plugin_sdk.scan_page import
scan_page``.

:class:`ScanDelta` sends the host only the titles that changed since the
account's last pass, for a store with no "changed since" query. The plugin
declares a ``SCAN_STATE`` database, returns :func:`scan_delta_migrations`
from ``databaseMigrations``, opens a :class:`ScanDelta` at the top of
``scan`` and runs each store page through :meth:`ScanDelta.page` inside
:func:`scan_page`. Tokens, generations and column keys match the Rust
``bookclerk-scan-delta`` crate and the TypeScript SDK's ``ScanDelta``; a
fingerprint only has to match the same plugin's earlier passes.
"""

from __future__ import annotations

import hashlib
import json
import re
import time
from collections.abc import Awaitable, Callable
from typing import TYPE_CHECKING, Any, TypedDict

from ._abi import MAX_SCAN_CURSOR_BYTES, MAX_SCAN_PAGE_BOOKS
from .db_value import streams_results
from .workerd import PluginError

if TYPE_CHECKING:
    # Types only: a workerd isolate holds `_abi.py` and `workerd.py`, not `abi.py`.
    from .abi import ScanBook, ScanPage, ScanParams
    from .db_value import DatabaseBinding, DbValue

__all__ = [
    "SCAN_DELTA_RETENTION_SECONDS",
    "SCAN_STATE_BINDING",
    "DeltaPage",
    "FetchStorePage",
    "ScanDelta",
    "StorePage",
    "parse_scan_delta_token",
    "read_keyed",
    "scan_book_fingerprint",
    "scan_delta_generation",
    "scan_delta_key",
    "scan_delta_migrations",
    "scan_delta_migrations_for",
    "scan_page",
]

_CURSOR_PREFIX = "sp1."
"""Prefix of every cursor :func:`scan_page` writes; bumps if the layout changes."""

_OFFSET = re.compile(r"(0|[1-9][0-9]{0,15})")
"""Offset digits a cursor carries: no sign, no leading zero."""


class _StorePageRequired(TypedDict):
    """Fields every :class:`StorePage` carries.

    Attributes:
        books: Titles on this store page, in the store's order; any number.
    """

    books: list[ScanBook]


class StorePage(_StorePageRequired, total=False):
    """One page of a storefront's own library listing, as the plugin fetched it.

    Attributes:
        removed: Product ids gone from the account since
            ``ScanParams.syncToken``, on a delta pass only; any number.
        next: The storefront's own cursor for the store page after this one;
            empty or absent when this is the last store page.
        syncToken: On the last store page, the token the host sends as
            ``ScanParams.syncToken`` on the account's next pass.
        complete: On the last store page, whether the pass listed every title
            the account holds (a full pass).
        storePages: Storefront requests this fetch took; 1 when absent.
    """

    removed: list[str]
    next: str
    syncToken: str
    complete: bool
    storePages: int


FetchStorePage = Callable[[str, "ScanParams"], Awaitable[StorePage]]
"""Fetches the store page a storefront cursor names (empty for the first)."""


def _write_cursor(store_cursor: str, offset: int) -> str:
    """Cursor naming ``offset`` into the store page ``store_cursor`` names.

    Args:
        store_cursor: The storefront's own cursor for the store page.
        offset: Index of the first title the next reply carries.

    Returns:
        The cursor, at most ``MAX_SCAN_CURSOR_BYTES`` UTF-8 bytes.

    Raises:
        PluginError: ``internal`` when the store cursor is too long to fit.
    """
    cursor = f"{_CURSOR_PREFIX}{offset}.{store_cursor}"
    if len(cursor.encode()) > MAX_SCAN_CURSOR_BYTES:
        raise PluginError(
            "internal",
            f"store cursor too long: a scan cursor is at most {MAX_SCAN_CURSOR_BYTES} bytes",
        )
    return cursor


def _read_cursor(cursor: str) -> tuple[str, int]:
    """Store cursor and offset a scan cursor names.

    Args:
        cursor: ``ScanParams.cursor``; empty starts a pass.

    Returns:
        The storefront's cursor (empty for the first store page) and the
        offset into that store page.

    Raises:
        PluginError: ``invalid_cursor`` for a cursor this helper did not
            write, so the host restarts the pass.
    """
    if cursor == "":
        return "", 0
    stale = PluginError("invalid_cursor", "scan cursor was not written by scan_page")
    if not cursor.startswith(_CURSOR_PREFIX):
        raise stale
    digits, dot, store_cursor = cursor[len(_CURSOR_PREFIX) :].partition(".")
    if not dot or not _OFFSET.fullmatch(digits):
        raise stale
    offset = int(digits)
    if offset % MAX_SCAN_PAGE_BOOKS != 0:
        raise stale
    return store_cursor, offset


async def scan_page(params: ScanParams, fetch_store_page: FetchStorePage) -> ScanPage:
    """Answers one ``scan`` call from the storefront's own pages.

    Fetches the store page ``params["cursor"]`` names and returns at most
    ``MAX_SCAN_PAGE_BOOKS`` of its titles and removed ids. A larger store page
    is returned over several calls, each fetching it again. The pass ends on
    the last slice of the store page whose ``next`` is empty, which carries
    that page's ``syncToken`` and ``complete``.

    Args:
        params: The scan call's params.
        fetch_store_page: Fetches one store page from its storefront cursor.

    Returns:
        The reply for this call.

    Raises:
        PluginError: ``invalid_cursor`` when the cursor was not written by
            this helper or no longer fits the store page (the store changed
            mid-pass), so the host restarts the pass; ``internal`` when a
            store cursor is too long for a scan cursor.
    """
    store_cursor, offset = _read_cursor(params["cursor"])
    page = await fetch_store_page(store_cursor, params)
    books = page["books"]
    removed = page.get("removed", [])
    if offset > 0 and offset >= len(books) and offset >= len(removed):
        raise PluginError("invalid_cursor", "the store page shrank during the pass")
    end = offset + MAX_SCAN_PAGE_BOOKS
    reply: ScanPage = {
        "books": books[offset:end],
        "removed": removed[offset:end],
        "nextCursor": "",
        "syncToken": "",
        "complete": False,
        "storePages": page.get("storePages", 1),
    }
    if len(books) > end or len(removed) > end:
        reply["nextCursor"] = _write_cursor(store_cursor, end)
    elif page.get("next"):
        reply["nextCursor"] = _write_cursor(page.get("next", ""), 0)
    else:
        reply["syncToken"] = page.get("syncToken", "")
        reply["complete"] = page.get("complete", False)
    return reply


SCAN_STATE_BINDING = "SCAN_STATE"
"""Binding name a storefront declares for its scan fingerprints."""

SCAN_DELTA_RETENTION_SECONDS = 21 * 24 * 60 * 60
"""How long, in seconds, an idle account's passes are kept: 21 days."""

_LAYOUT = "hd1"
"""Prefix of every token :class:`ScanDelta` writes; bumps if the layout changes."""

_FINGERPRINT_DOMAIN = b"bookclerk-scan-delta-fingerprint-v1\0"
"""Domain separator of a title fingerprint's hash."""

_GENERATION_DOMAIN = b"bookclerk-scan-delta-generation-v1\0"
"""Domain separator of a pass generation's hash."""

_KEY_DOMAIN = b"bookclerk-scan-delta-key-v1\0"
"""Domain separator of a column key's hash (account ids, store cursors)."""

_TOKEN = re.compile(r"hd1\.([0-9a-f]{32})")
"""The only sync-token shape :class:`ScanDelta` accepts."""

_I64_MAX = 2**63 - 1
"""The paging limit bound on a database that streams results."""

_SCHEMA = (
    "CREATE TABLE IF NOT EXISTS scan_delta_titles ("
    "account TEXT NOT NULL, "
    "generation TEXT NOT NULL, "
    "page TEXT NOT NULL, "
    "product_id TEXT NOT NULL, "
    "fingerprint INTEGER NOT NULL, "
    "PRIMARY KEY (account, generation, product_id))",
    "CREATE INDEX IF NOT EXISTS scan_delta_titles_page "
    "ON scan_delta_titles (account, generation, page, product_id)",
    "CREATE TABLE IF NOT EXISTS scan_delta_passes ("
    "account TEXT NOT NULL, "
    "generation TEXT NOT NULL, "
    "finished INTEGER NOT NULL, "
    "touched_at INTEGER NOT NULL, "
    "PRIMARY KEY (account, generation))",
    "CREATE INDEX IF NOT EXISTS scan_delta_passes_touched ON scan_delta_passes (touched_at)",
)
"""The ``SCAN_STATE`` schema, statement by statement."""


def scan_delta_migrations() -> list[dict[str, Any]]:
    """The schema of the ``SCAN_STATE`` database, as one migration.

    Returns:
        The migration list ``databaseMigrations("SCAN_STATE")`` returns.
    """
    return [
        {
            "id": "scan-delta-v1",
            "operations": [{"schema": sql} for sql in _SCHEMA],
        }
    ]


def scan_delta_migrations_for(binding: str) -> list[dict[str, Any]]:
    """:func:`scan_delta_migrations` for ``binding``, or none for any other.

    Args:
        binding: The binding name the host asked about.

    Returns:
        The scan-state migrations for ``SCAN_STATE``, else an empty list.
    """
    return scan_delta_migrations() if binding == SCAN_STATE_BINDING else []


class DeltaPage(TypedDict):
    """One store page after the delta filter.

    Attributes:
        books: Titles to send: all on a full pass, the changed ones on a delta pass.
        removed: On a delta pass's last page, product ids gone since the base pass.
        syncToken: On the last page with the binding granted, the next sync token.
        complete: True when the reply replaces the whole listing (a full
            pass's last page).
    """

    books: list[ScanBook]
    removed: list[str]
    syncToken: str
    complete: bool


class ScanDelta:
    """One pass of one account's scan, with or without the scan-state database."""

    def __init__(
        self,
        db: DatabaseBinding | None,
        account: str,
        base: str | None,
        generation: str,
    ) -> None:
        """Hold one pass; use :meth:`open` instead.

        Args:
            db: The ``SCAN_STATE`` binding, or ``None`` when not granted.
            account: Hashed account column key (16 hex digits).
            base: Generation of the pass this one compares against, if any.
            generation: This pass's generation (32 hex digits).
        """
        self._db = db
        self._account = account
        self._base = base
        self._generation = generation

    @classmethod
    async def open(cls, db: DatabaseBinding | None, params: ScanParams) -> ScanDelta:
        """Open the pass ``params`` names, recording it on its first page.

        Args:
            db: The ``SCAN_STATE`` binding, or ``None`` when not granted.
            params: The host's scan request.

        Returns:
            The pass.

        Raises:
            PluginError: ``invalid_cursor`` when the sync token is not one this
                plugin can use (malformed, unfinished, expired, or issued while
                the binding was granted and it no longer is).
        """
        token = params.get("syncToken", "")
        base = parse_scan_delta_token(token) if token else None
        delta = cls(
            db,
            scan_delta_key(params["accountId"].encode()),
            base,
            scan_delta_generation(params["accountId"], token),
        )
        if db is None:
            # A token from when the binding was granted: start over.
            if base is not None:
                raise _stale_token()
            return delta
        if not params.get("cursor", ""):
            await delta._start(db)
        if base is not None:
            row = (
                await db.prepare(
                    "SELECT finished FROM scan_delta_passes WHERE account = ? AND generation = ?"
                )
                .bind(_text(delta._account), _text(base))
                .first()
            )
            if not _finished(row):
                raise _stale_token()
        return delta

    async def page(self, store_cursor: str, books: list[ScanBook], last: bool) -> DeltaPage:
        """Record one store page's titles and filter them to what changed.

        Args:
            store_cursor: The store's own cursor for this page (``""`` for the first).
            books: Every title the store listed on this page.
            last: True on the account's last store page.

        Returns:
            The titles to send, and on the last page the removals and token.

        Raises:
            PluginError: ``invalid_cursor`` when another pass of the account
                started meanwhile and cleared this one.
        """
        db = self._db
        if db is None:
            return {"books": books, "removed": [], "syncToken": "", "complete": last}
        page_key = scan_delta_key(store_cursor.encode())
        inserts = [
            db.prepare(
                "INSERT OR IGNORE INTO scan_delta_titles "
                "(account, generation, page, product_id, fingerprint) VALUES (?, ?, ?, ?, ?)"
            )
            .bind(
                _text(self._account),
                _text(self._generation),
                _text(page_key),
                _text(book["productId"]),
                _int(scan_book_fingerprint(book)),
            )
            .as_run()
            for book in books
        ]
        async for batch in db.chunk(inserts):
            await db.batch(batch)
        sent = books
        if self._base is not None:
            changed = set(
                await _read_ids(
                    db,
                    "SELECT p.product_id AS product_id FROM scan_delta_titles p "
                    "LEFT JOIN scan_delta_titles b "
                    "ON b.account = p.account AND b.generation = ? "
                    "AND b.product_id = p.product_id AND b.fingerprint = p.fingerprint "
                    "WHERE p.account = ? AND p.generation = ? AND p.page = ? "
                    "AND b.product_id IS NULL AND p.product_id > ? "
                    "ORDER BY p.product_id LIMIT ?",
                    [
                        _text(self._base),
                        _text(self._account),
                        _text(self._generation),
                        _text(page_key),
                    ],
                )
            )
            sent = [book for book in books if book["productId"] in changed]
        page: DeltaPage = {"books": sent, "removed": [], "syncToken": "", "complete": False}
        if last:
            await self._finish(db, page)
        return page

    async def _start(self, db: DatabaseBinding) -> None:
        """Drop the account's other passes and expired passes, then record this one.

        Args:
            db: The scan-state binding.
        """
        now = _now_seconds()
        keep = _text(self._base or "")
        expired = _int(now - SCAN_DELTA_RETENTION_SECONDS)
        statements = [
            db.prepare("DELETE FROM scan_delta_titles WHERE account = ? AND generation <> ?")
            .bind(_text(self._account), keep)
            .as_run(),
            db.prepare("DELETE FROM scan_delta_passes WHERE account = ? AND generation <> ?")
            .bind(_text(self._account), keep)
            .as_run(),
            db.prepare(
                "DELETE FROM scan_delta_titles WHERE generation IN "
                "(SELECT generation FROM scan_delta_passes WHERE touched_at < ?)"
            )
            .bind(expired)
            .as_run(),
            db.prepare("DELETE FROM scan_delta_passes WHERE touched_at < ?").bind(expired).as_run(),
            db.prepare(
                "INSERT OR IGNORE INTO scan_delta_passes "
                "(account, generation, finished, touched_at) VALUES (?, ?, 0, ?)"
            )
            .bind(_text(self._account), _text(self._generation), _int(now))
            .as_run(),
        ]
        async for batch in db.chunk(statements):
            await db.batch(batch)

    async def _finish(self, db: DatabaseBinding, page: DeltaPage) -> None:
        """Work out the removals, mark the pass finished and issue its token.

        Args:
            db: The scan-state binding.
            page: The last page's reply, completed in place.

        Raises:
            PluginError: ``invalid_cursor`` when another pass cleared this one.
        """
        page["complete"] = self._base is None
        # Another pass of the account that started meanwhile deleted this
        # pass's row and the titles it had recorded, so `removed` worked out
        # now would name titles the account still holds.
        live = (
            await db.prepare(
                "SELECT finished FROM scan_delta_passes WHERE account = ? AND generation = ?"
            )
            .bind(_text(self._account), _text(self._generation))
            .first()
        )
        if live is None:
            raise _cleared_pass()
        if self._base is not None:
            page["removed"] = await _read_ids(
                db,
                "SELECT b.product_id AS product_id FROM scan_delta_titles b "
                "LEFT JOIN scan_delta_titles p "
                "ON p.account = b.account AND p.generation = ? "
                "AND p.product_id = b.product_id "
                "WHERE b.account = ? AND b.generation = ? "
                "AND p.product_id IS NULL AND b.product_id > ? "
                "ORDER BY b.product_id LIMIT ?",
                [_text(self._generation), _text(self._account), _text(self._base)],
            )
        marked = (
            await db.prepare(
                "UPDATE scan_delta_passes SET finished = 1, touched_at = ? "
                "WHERE account = ? AND generation = ?"
            )
            .bind(_int(_now_seconds()), _text(self._account), _text(self._generation))
            .run()
        )
        # No row: another pass cleared this one while `removed` was being
        # read, so that list cannot be trusted either.
        if marked["meta"]["changes"] == 0:
            raise _cleared_pass()
        page["syncToken"] = f"{_LAYOUT}.{self._generation}"


async def read_keyed(
    db: DatabaseBinding, sql: str, binds: list[DbValue], key: str
) -> list[dict[str, Any]]:
    """Read every row of a keyset-paged query, in pages the binding can return.

    ``sql`` ends with ``AND <key> > ? ORDER BY <key> LIMIT ?``; this appends
    those two binds. On a database that streams results it reads once with no
    limit; otherwise it pages by ``maxResultRows``, halving the page when a
    page runs into ``maxResultBytes``.

    Args:
        db: The binding to read.
        sql: The query, ending in the key comparison and limit.
        binds: Binds before the two this appends.
        key: The text column the query orders and pages by.

    Returns:
        Every row, in key order.

    Raises:
        PluginError: From the database, or ``internal`` for a row without a
            text ``key``.
    """
    caps = await db.limits()
    if streams_results(caps):
        stmt = db.prepare(sql).bind(*binds, _text(""), _int(_I64_MAX))
        return [row async for row in stmt.iterate()]
    max_page = max(1, caps["maxResultRows"])
    page_size = max_page
    after = ""
    out: list[dict[str, Any]] = []
    while True:
        try:
            read = await db.prepare(sql).bind(*binds, _text(after), _int(page_size)).all()
        except PluginError as err:
            limit = err.limit
            if limit is not None and limit["limit"] == "maxResultBytes" and page_size > 1:
                page_size //= 2
                continue
            raise
        rows = read["results"] or []
        for row in rows:
            cell = row.get(key)
            if not (isinstance(cell, dict) and cell.get("kind") == "text"):
                raise PluginError("internal", f"keyed read row has no text {key}")
            after = cell["value"]
            out.append(row)
        if len(rows) < page_size:
            return out
        page_size = min(page_size * 2, max_page)


async def _read_ids(db: DatabaseBinding, sql: str, binds: list[DbValue]) -> list[str]:
    """The ``product_id`` column of every row a keyed query returns.

    Args:
        db: The binding to read.
        sql: The query (see :func:`read_keyed`).
        binds: Binds before the paging pair.

    Returns:
        Product ids, in key order.
    """
    rows = await read_keyed(db, sql, binds, "product_id")
    return [row["product_id"]["value"] for row in rows]


def parse_scan_delta_token(token: str) -> str:
    """The generation a sync token names, if it is one :class:`ScanDelta` writes.

    Args:
        token: ``ScanParams.syncToken`` (non-empty).

    Returns:
        32 lowercase hex digits.

    Raises:
        PluginError: ``invalid_cursor`` for any other text.
    """
    match = _TOKEN.fullmatch(token)
    if match is None:
        raise _stale_token()
    return match.group(1)


def scan_delta_generation(account_id: str, sync_token: str) -> str:
    """The generation of the pass that starts from ``sync_token`` for ``account_id``.

    Args:
        account_id: The store account.
        sync_token: The token the pass starts from (``""`` on a full pass).

    Returns:
        32 lowercase hex digits: the first 16 bytes of a domain-separated SHA-256.
    """
    digest = hashlib.sha256(
        _GENERATION_DOMAIN + account_id.encode() + b"\0" + sync_token.encode()
    ).digest()
    return digest[:16].hex()


def scan_delta_key(raw: bytes) -> str:
    """The column key stored for raw text, so the database never holds it.

    Args:
        raw: The bytes to key (an account id or a store cursor).

    Returns:
        16 lowercase hex digits: the first 8 bytes of a domain-separated SHA-256.
    """
    return hashlib.sha256(_KEY_DOMAIN + raw).digest()[:8].hex()


def scan_book_fingerprint(book: ScanBook) -> int:
    """A title's fingerprint: any change to any field changes it.

    Args:
        book: The title as the scan lists it.

    Returns:
        The first 8 bytes of a domain-separated SHA-256 of its JSON, as a
        signed big-endian 64-bit integer.
    """
    body = json.dumps(book, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    digest = hashlib.sha256(_FINGERPRINT_DOMAIN + body.encode()).digest()
    return int.from_bytes(digest[:8], "big", signed=True)


def _finished(row: Any) -> bool:
    """Whether a ``scan_delta_passes`` row says the pass finished.

    Args:
        row: What ``first()`` returned.

    Returns:
        True for a row whose ``finished`` is ``1``.
    """
    if not isinstance(row, dict):
        return False
    cell = row.get("finished")
    return isinstance(cell, dict) and cell.get("kind") == "int64" and cell.get("value") == 1


def _text(value: str) -> DbValue:
    """A TEXT bind.

    Args:
        value: The text.

    Returns:
        The bind value.
    """
    return {"kind": "text", "value": value}


def _int(value: int) -> DbValue:
    """An INTEGER bind.

    Args:
        value: The integer.

    Returns:
        The bind value.
    """
    return {"kind": "int64", "value": value}


def _now_seconds() -> int:
    """Seconds since the Unix epoch.

    Returns:
        The current time, whole seconds.
    """
    return int(time.time())


def _cleared_pass() -> PluginError:
    """The error for a pass another pass of the same account cleared.

    Returns:
        ``invalid_cursor``, so the host starts over.
    """
    return PluginError(
        "invalid_cursor", "another scan of this account replaced this one; start over"
    )


def _stale_token() -> PluginError:
    """The error for a sync token this plugin cannot use.

    Returns:
        ``invalid_cursor``, so the host starts over with a full listing.
    """
    return PluginError("invalid_cursor", "scan sync token is not one this plugin can use")
