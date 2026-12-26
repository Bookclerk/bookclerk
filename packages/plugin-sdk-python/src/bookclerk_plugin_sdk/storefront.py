"""Record helpers for storefront plugins.

The same name splitting, entity decoding, identifier and language
normalization the Rust storefront crate (``bookclerk-storefront``) and the
TypeScript SDK's ``storefront`` module apply, so a store listed by a plugin
in any language produces the same credits, identifiers and languages. The
shared vectors in ``packages/plugin-sdk/scripts/fixtures/
storefront-text-vectors.json`` check all three. Inside a workerd isolate,
import it as ``from bookclerk_plugin_sdk.storefront import ...``.
"""

from __future__ import annotations

import re
import unicodedata
from collections.abc import Iterable
from html.entities import html5
from typing import Any, Literal

__all__ = [
    "DEFAULT_PREFERRED_LANGUAGE",
    "NAME_SEPARATOR",
    "abridgement_from_flag",
    "credit",
    "credits_from_display",
    "credits_from_names",
    "decode_html_entities",
    "identifier",
    "language_rank",
    "normalize_identifier",
    "normalize_language",
    "sample_url",
    "series_entries",
    "entity_page_window",
    "MAX_ENTITY_PAGE",
    "DEFAULT_ENTITY_PAGE",
    "split_display_names",
]

NAME_SEPARATOR = ", "
"""Joins a name and its suffix ("Martin King, Jr.")."""

DEFAULT_PREFERRED_LANGUAGE = "en"

MAX_ENTITY_PAGE = 100
"""Most books one page of a ``listSeries`` / ``listContributor`` reply may carry."""

DEFAULT_ENTITY_PAGE = 20
"""Books per entity page when the host sends no page size."""
"""The language a person is assumed to want when they set none."""

_NAME_SUFFIXES = frozenset(
    ["jr", "jr.", "sr", "sr.", "ii", "iii", "iv", "phd", "ph.d.", "md", "m.d.", "esq", "esq."]
)
"""Pieces that finish the name before them instead of starting a new one."""

_ENTITY = re.compile(r"&([^&;]*);")
"""One ``&...;`` reference: no ``&`` or ``;`` inside."""

_WS = "\t\n\v\f\r \u0085   -     　"
"""Unicode ``White_Space``, the set Rust's ``char::is_whitespace`` uses."""

_WS_RUN = re.compile(f"[{_WS}]+")
"""A run of white space."""

_WS_EDGES = re.compile(f"^[{_WS}]+|[{_WS}]+$")
"""Leading or trailing white space."""

_WS_OR_CONTROL = re.compile(f"[{_WS}\x00-\x1f\x7f-\x9f]")
"""White space or a control character (Rust's ``is_whitespace || is_control``)."""

_LANGUAGE_NAMES: dict[str, str] = {
    name: code
    for code, names in [
        ("en", "english eng"),
        ("es", "spanish español espanol spa"),
        ("fr", "french français francais fra fre"),
        ("de", "german deutsch deu ger"),
        ("it", "italian italiano ita"),
        ("pt", "portuguese português portugues por"),
        ("ja", "japanese 日本語 jpn"),
        (
            "zh",
            "chinese 中文 chi zho mandarin cantonese chinese_simplified chinese_traditional "
            "simplified_chinese traditional_chinese",
        ),
        ("ko", "korean 한국어 kor"),
        ("nl", "dutch nederlands nld dut"),
        ("sv", "swedish svenska swe"),
        ("da", "danish dansk dan"),
        ("no", "norwegian norsk nor"),
        ("fi", "finnish suomi fin"),
        ("pl", "polish polski pol"),
        ("ru", "russian русский rus"),
        ("ar", "arabic العربية ara"),
        ("hi", "hindi हिन्दी hin"),
        ("tr", "turkish türkçe turkce tur"),
    ]
    for name in names.split(" ")
}
"""Store spellings of a language, by primary subtag, to its code."""


def _trim(text: str) -> str:
    """Strip Unicode white space the way Rust's ``str::trim`` does.

    Args:
        text: The input.

    Returns:
        The input without leading or trailing white space.
    """
    return _WS_EDGES.sub("", text)


def _ascii_lower(text: str) -> str:
    """Lowercase ASCII letters only, like Rust's ``to_ascii_lowercase``.

    Args:
        text: The input.

    Returns:
        The input with ``A``-``Z`` lowered.
    """
    return re.sub(r"[A-Z]", lambda m: m.group(0).lower(), text)


def _character(code: int) -> str | None:
    """The character a numeric reference names.

    Args:
        code: The code point.

    Returns:
        The character, or ``None`` for a surrogate, a value past U+10FFFF, or
        a C0 control other than tab, LF, FF and CR.
    """
    if code > 0x10FFFF or 0xD800 <= code <= 0xDFFF:
        return None
    if code < 0x20 and code not in (0x09, 0x0A, 0x0C, 0x0D):
        return None
    return chr(code)


def _decode_reference(body: str) -> str | None:
    """The text one reference body stands for.

    Args:
        body: What sits between ``&`` and ``;``.

    Returns:
        The decoded text, or ``None`` when it does not decode.
    """
    if body.startswith(("#x", "#X")):
        digits = body[2:]
        if re.fullmatch(r"[0-9A-Fa-f]+", digits) is None:
            return None
        return _character(int(digits, 16))
    if body.startswith("#"):
        digits = body[1:]
        if re.fullmatch(r"[0-9]+", digits) is None:
            return None
        return _character(int(digits))
    if body == "":
        return None
    return html5.get(body + ";")


def decode_html_entities(raw: str) -> str:
    """Decode HTML character references that end in ``;``.

    Named ones come from the WHATWG table, plus decimal (``&#39;``) and hex
    (``&#x27;``). A reference that does not decode is left as written.

    Args:
        raw: Text as the store sent it.

    Returns:
        The decoded text.
    """
    if "&" not in raw:
        return raw
    return _ENTITY.sub(lambda m: _decode_reference(m.group(1)) or m.group(0), raw)


def _split_on_and(part: str) -> list[str]:
    """Split on the word `` and `` in any ASCII case.

    Args:
        part: One comma-separated piece.

    Returns:
        The pieces around each `` and ``.
    """
    lower = _ascii_lower(part)
    pieces: list[str] = []
    start = 0
    at = lower.find(" and ")
    while at >= 0:
        pieces.append(part[start:at])
        start = at + len(" and ")
        at = lower.find(" and ", start)
    pieces.append(part[start:])
    return pieces


def split_display_names(display: str) -> list[str]:
    """Split a store's display list of names into names, after decoding entities.

    Names split on ``,``, ``;``, ``&`` and the word ``and``; a suffix such as
    ``Jr.`` stays with the name before it. White space runs read as one space.

    Args:
        display: The list as the store shows it.

    Returns:
        The names, trimmed, in order; empty pieces are dropped.
    """
    text = " ".join(piece for piece in _WS_RUN.split(decode_html_entities(display)) if piece)
    names: list[str] = []
    for part in re.split(r"[,;&]", text):
        for raw in _split_on_and(part):
            piece = _trim(raw)
            if not piece:
                continue
            if names and _ascii_lower(piece) in _NAME_SUFFIXES:
                names[-1] += NAME_SEPARATOR + piece
            else:
                names.append(piece)
    return names


def credit(name: str, role: str) -> dict[str, Any] | None:
    """One credit at the role's default level, or none for a blank name.

    Args:
        name: The person's name.
        role: What they did (a ``CreditRole`` wire name).

    Returns:
        The credit, or ``None`` when the name is blank.
    """
    trimmed = _trim(name)
    return {"name": trimmed, "role": role, "level": "roleDefault"} if trimmed else None


def credits_from_names(names: Iterable[str], role: str) -> list[dict[str, Any]]:
    """Credits for a list of names, all with one role.

    Args:
        names: The names.
        role: What they did.

    Returns:
        A credit per non-blank name, in order.
    """
    return [made for name in names if (made := credit(name, role)) is not None]


def credits_from_display(display: str | None, role: str) -> list[dict[str, Any]]:
    """Credits for a store's display list ("Jane Doe & John Roe").

    Args:
        display: The list, if the store sent one.
        role: What they did.

    Returns:
        A credit per name :func:`split_display_names` finds.
    """
    return [] if display is None else credits_from_names(split_display_names(display), role)


def identifier(scheme: str, value: str, marketplace: str | None = None) -> dict[str, Any] | None:
    """An identifier, or none for a blank value.

    Args:
        scheme: The identifier's scheme (an ``IdentifierScheme`` wire name).
        value: Its value.
        marketplace: The marketplace it belongs to (ASINs), if any.

    Returns:
        The identifier with value and marketplace trimmed, or ``None``.
    """
    trimmed = _trim(value)
    if not trimmed:
        return None
    market = _trim(marketplace) if marketplace is not None else ""
    out: dict[str, Any] = {"scheme": scheme, "value": trimmed}
    if market:
        out["marketplace"] = market
    return out


RESERVED_SOURCE_LABELS: tuple[str, ...] = (
    "asin",
    "catalog",
    "hardcover",
    "isbn",
    "lccn",
    "oclc",
    "olid",
    "openlibrary",
)
"""Labels no source id may carry: each names a kind of identifier with a scheme of its own."""

_NUMBERED_SOURCE_LABELS: tuple[str, ...] = ("goodreads", "gutenberg", "librarything", "librivox")
"""Labels whose values are numbers: digits without a leading zero."""

SOURCE_LABEL = re.compile(r"[a-z0-9_-]{1,64}")
"""The length and characters of a source id's label."""

_MAX_SOURCE_VALUE_BYTES = 128
"""Longest value of a source id, in UTF-8 bytes."""


def _source_id(raw: str) -> str | None:
    """A source id, ``label:value``, in its one spelling.

    Args:
        raw: The id, without space around it.

    Returns:
        The id, or ``None`` when its label is reserved or has another form, or
        its value is blank, longer than 128 bytes, holds a control character,
        or is not a number where the label's ids are numbers.
    """
    label, colon, rest = raw.partition(":")
    if not colon or SOURCE_LABEL.fullmatch(label) is None or label in RESERVED_SOURCE_LABELS:
        return None
    value = unicodedata.normalize("NFC", _trim(rest))
    if not value or any(unicodedata.category(c) == "Cc" for c in value):
        return None
    if len(value.encode("utf-8", "replace")) > _MAX_SOURCE_VALUE_BYTES:
        return None
    if label in _NUMBERED_SOURCE_LABELS and re.fullmatch(r"[1-9][0-9]{0,11}", value) is None:
        return None
    return f"{label}:{value}"


def _isbn10_to_13(isbn10: str) -> str | None:
    """The ISBN-13 for a valid ISBN-10.

    Args:
        isbn10: Nine digits and a digit or ``X`` check.

    Returns:
        The ``978`` ISBN-13, or ``None`` when not a valid ISBN-10.
    """
    if re.fullmatch(r"[0-9]{9}[0-9X]", isbn10) is None:
        return None
    total = sum((10 - i) * (10 if c == "X" else int(c)) for i, c in enumerate(isbn10))
    if total % 11:
        return None
    body = "978" + isbn10[:9]
    check = sum(int(c) * (1 if i % 2 == 0 else 3) for i, c in enumerate(body))
    return f"{body}{(10 - check % 10) % 10}"


def normalize_identifier(scheme: str, raw: str) -> str | None:
    """An identifier in the form the library compares.

    ASINs are upper-cased; ISBNs lose separators and become ISBN-13 when they
    are a valid ISBN-10; catalog ids are upper-cased. A source id is
    ``label:value``, its value kept but for Unicode composition (NFC).

    Args:
        scheme: The identifier's scheme.
        raw: The value as the store gave it.

    Returns:
        The normalized value, or ``None`` when blank or a catalog or source id
        that is not in its form.
    """
    value = _trim(raw)
    if not value:
        return None
    if scheme == "asin":
        out = re.sub(r"[a-z]", lambda m: m.group(0).upper(), value)
    elif scheme == "isbn":
        compact = re.sub(r"[- ‐-―]", "", value)
        compact = re.sub(r"[a-z]", lambda m: m.group(0).upper(), compact)
        out = _isbn10_to_13(compact) or compact
    elif scheme in ("catalogEdition", "catalogWork"):
        out = re.sub(r"[a-z]", lambda m: m.group(0).upper(), value)
        letter = "E" if scheme == "catalogEdition" else "W"
        if re.fullmatch(letter + r"[0-7][0-9A-HJKMNP-TV-Z]{25}", out) is None:
            return None
    elif scheme in ("sourceEdition", "sourceWork"):
        return _source_id(value)
    else:
        out = value
    return out or None


def series_entries(
    name: str | None, position: str | None = None, store_series_id: str | None = None
) -> list[dict[str, Any]]:
    """The series a title belongs to, as a list of at most one entry.

    Args:
        name: The series name, if any.
        position: The title's place in it ("3", "1.5"), if any.
        store_series_id: The store's own id for the series, if it has one;
            the host lists the series by it (``listSeries``).

    Returns:
        One entry for a non-blank name, else none.
    """
    series = _trim(name) if name is not None else ""
    if not series:
        return []
    entry: dict[str, Any] = {"name": series}
    place = _trim(position) if position is not None else ""
    if place:
        entry["position"] = place
    sid = _trim(store_series_id) if store_series_id is not None else ""
    if sid:
        entry["storeSeriesId"] = sid
    return [entry]


def entity_page_window(total: int, page: int, limit: int) -> tuple[int, int, int | None]:
    """The slice of a store's full entity list that one page names.

    For a store that answers a whole series or author list at once.

    Args:
        total: How many books the store listed.
        page: The page asked for (1-based; 0 is read as 1).
        limit: The page size asked for; 0 is ``DEFAULT_ENTITY_PAGE``, and it
            never exceeds ``MAX_ENTITY_PAGE``.

    Returns:
        ``(start, end, next_page)``: the slice, and the next page when one
        follows (else ``None``).
    """
    size = DEFAULT_ENTITY_PAGE if limit <= 0 else min(limit, MAX_ENTITY_PAGE)
    index = max(1, page) - 1
    start = min(index * size, total)
    end = min(start + size, total)
    return start, end, (index + 2 if end < total else None)


def sample_url(raw: str) -> str | None:
    """A sample link, kept only when it is a clean absolute ``https://`` URL.

    Args:
        raw: The link as the store gave it.

    Returns:
        The trimmed link, or ``None`` without a host, or with white space or
        control characters.
    """
    url = _trim(raw)
    if not url.startswith("https://"):
        return None
    host = re.split(r"[/?#]", url[len("https://") :])[0]
    return url if host and _WS_OR_CONTROL.search(url) is None else None


def normalize_language(raw: str) -> str | None:
    """A language as a two- or three-letter code.

    BCP 47 tags keep their primary subtag; common names and MARC codes map to
    ISO 639-1 ("English", "eng", "fre"); any other two- or three-byte subtag
    stays as it is.

    Args:
        raw: The language as the store gave it.

    Returns:
        The code, lowercased, or ``None`` when unknown or blank.
    """
    lower = _ascii_lower(_trim(raw))
    if not lower:
        return None
    primary = _trim(re.split(r"[-_]", lower)[0])
    if not primary:
        return None
    named = _LANGUAGE_NAMES.get(primary)
    if named is not None:
        return named
    return primary if len(primary.encode()) in (2, 3) else None


def language_rank(hit_language: str | None, preferred: str) -> Literal[0, 1, 2]:
    """How well a listing's language fits a preference, for ordering hits.

    Args:
        hit_language: The listing's language, if known.
        preferred: The person's preferred language.

    Returns:
        ``0`` for the preferred language, ``1`` for unknown, ``2`` for another.
    """
    pref = normalize_language(preferred) or DEFAULT_PREFERRED_LANGUAGE
    code = normalize_language(hit_language) if hit_language is not None else None
    if code is None:
        return 1
    return 0 if code == pref else 2


def abridgement_from_flag(is_abridged: bool | None) -> str:
    """Whether an edition is abridged, from a store's flag.

    Args:
        is_abridged: The store's flag, if it sent one.

    Returns:
        ``unknown`` without a flag, else ``abridged`` or ``unabridged``.
    """
    if is_abridged is None:
        return "unknown"
    return "abridged" if is_abridged else "unabridged"
