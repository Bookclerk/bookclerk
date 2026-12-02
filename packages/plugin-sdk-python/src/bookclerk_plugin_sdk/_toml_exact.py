"""Read ``plugin.toml`` without losing the scalar detail the host keeps.

``tomllib`` keeps microseconds of a date-time, while the host (Rust
``toml``) keeps nanoseconds, and ``datetime.isoformat`` writes offsets and
fractions differently from the host's formatter. This module swaps every
date-time token for an index-coded stand-in of the same kind before
parsing, and puts the original token back, written as the host writes it,
afterwards. It also refuses a float wherever the host reads an integer,
since the host's parse fails there before any manifest rule.
"""

from __future__ import annotations

import datetime as _dt
import re
import tomllib
from dataclasses import dataclass
from typing import Any

_DATETIME_RE = re.compile(
    r"(?:(\d{4}-\d{2}-\d{2})(?:[Tt ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?([Zz]|[+-]\d{2}:\d{2})?)?"
    r"|(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d+))?)?)"
)
"""A date-time token: optional date, optional time, optional offset."""

_MAX_DATETIMES = 8999
"""Most date-time tokens one manifest may hold (stand-ins code the index in a year)."""

_BARE = re.compile(r"[A-Za-z0-9_:.+\-]")
"""Characters of a bare key or bare value."""


@dataclass(frozen=True)
class TomlDatetime:
    """A TOML date, time or date-time, kept as the text the host writes for it.

    Attributes:
        text: Canonical token text, for example ``1979-05-27T07:32:00.5Z``.
    """

    text: str


def _canonical_time(hh: str, mm: str, ss: str | None, frac: str | None) -> str:
    """Write a time of day as Rust's ``toml_datetime`` does.

    Args:
        hh: Hours.
        mm: Minutes.
        ss: Seconds, if written.
        frac: Fraction digits, if written.

    Returns:
        ``HH:MM[:SS[.f]]``: seconds only when written (or with a fraction), and
        the fraction as nanoseconds with trailing zeros trimmed (``.0`` when
        all are zero).
    """
    out = f"{hh}:{mm}"
    if ss is not None or frac is not None:
        out += f":{ss or '00'}"
    if frac is not None:
        nanos = frac[:9].ljust(9, "0").rstrip("0")
        out += f".{nanos or '0'}"
    return out


def canonical_datetime(token: str) -> str:
    """Write a date-time token the way the host's formatter does.

    The date and time are joined with ``T``, ``z`` is written ``Z``, a numeric
    offset keeps its sign (``-00:00`` becomes ``+00:00``), and the fraction
    keeps up to nine digits with trailing zeros trimmed.

    Args:
        token: A date-time token as it appears in the source.

    Returns:
        The canonical text.

    Raises:
        ValueError: If ``token`` is not a TOML date-time.
    """
    m = _DATETIME_RE.fullmatch(token)
    if m is None:
        raise ValueError(f"plugin.toml: not a TOML date-time: {token}")
    if m.group(7) is not None:
        return _canonical_time(m.group(7), m.group(8), m.group(9), m.group(10))
    out = m.group(1)
    if m.group(2) is not None:
        out += "T" + _canonical_time(m.group(2), m.group(3), m.group(4), m.group(5))
    offset = m.group(6)
    if offset is not None:
        out += "Z" if offset in {"Z", "z"} else "+00:00" if offset == "-00:00" else offset
    return out


def _stand_in(token: str, index: int) -> str:
    """Return an index-coded stand-in for a date-time token, of the same kind.

    Args:
        token: Original token.
        index: Position of the token in the source.

    Returns:
        Stand-in text: dates carry the index in the year (``1000 + index``), a
        local time in its seconds of the day.
    """
    m = _DATETIME_RE.fullmatch(token)
    if m is None:
        return token
    if m.group(7) is not None:
        return f"{index // 3600:02d}:{index // 60 % 60:02d}:{index % 60:02d}"
    year = 1000 + index
    if m.group(2) is None:
        return f"{year}-06-15"
    return f"{year}-06-15T12:00:00" if m.group(6) is None else f"{year}-06-15T12:00:00Z"


def _stand_in_index(value: _dt.date | _dt.time) -> int:
    """Read a stand-in's index back from its parsed value.

    Args:
        value: A parsed stand-in.

    Returns:
        The token index.
    """
    if isinstance(value, _dt.time):
        return value.hour * 3600 + value.minute * 60 + value.second
    return value.year - 1000


def _skip_string(text: str, i: int) -> int:
    """Read one quoted string starting at ``i``.

    Args:
        text: Source.
        i: Index of the opening quote.

    Returns:
        Index just past the closing quote (or the end of the text).
    """
    q = text[i]
    triple = text.startswith(q * 3, i)
    close = q * 3 if triple else q
    j = i + len(close)
    while j < len(text):
        if q == '"' and text[j] == "\\":
            j += 2
            continue
        if text.startswith(close, j):
            end = j + len(close)
            extra = 0
            # A multi-line string's text may end with up to two of its quotes.
            while triple and extra < 2 and end < len(text) and text[end] == q:
                end += 1
                extra += 1
            return end
        if not triple and text[j] == "\n":
            return j
        j += 1
    return j


def swap_datetimes(text: str) -> tuple[str, list[str]]:
    """Swap every date-time value token for an index-coded stand-in.

    Strings, comments, keys and table headers are left alone, so the parse of
    the result has the same shape as the parse of ``text``.

    Args:
        text: ``plugin.toml`` source that already parsed.

    Returns:
        The rewritten source and the original tokens, by index.

    Raises:
        ValueError: If the source holds more than 8999 date-time values.
    """
    tokens: list[str] = []
    stack: list[str] = []
    out: list[str] = []
    i = 0
    mode = "key"
    line_start = True
    n = len(text)
    while i < n:
        c = text[i]
        if c == "#":
            end = text.find("\n", i)
            stop = n if end < 0 else end
            out.append(text[i:stop])
            i = stop
            continue
        if c == "\n":
            out.append(c)
            i += 1
            if not stack:
                mode = "key"
                line_start = True
            continue
        if c in " \t\r":
            out.append(c)
            i += 1
            continue
        if c in "\"'":
            end = _skip_string(text, i)
            out.append(text[i:end])
            i = end
            line_start = False
            continue
        if not stack and line_start and c == "[":
            j = i
            while j < n and text[j] != "\n":
                if text[j] in "\"'":
                    j = _skip_string(text, j)
                elif text[j] == "#":
                    break
                else:
                    j += 1
            out.append(text[i:j])
            i = j
            line_start = False
            continue
        line_start = False
        if c == "=":
            mode = "value"
        elif mode == "value" and c == "[":
            stack.append("array")
        elif mode == "value" and c == "{":
            stack.append("inline")
            mode = "key"
        elif c in "]}":
            if stack:
                stack.pop()
            mode = "value"
        elif c == ",":
            mode = "key" if stack and stack[-1] == "inline" else "value"
        elif _BARE.match(c):
            j = i
            while j < n and _BARE.match(text[j]):
                j += 1
            # A date and a time may be joined by one space.
            if (
                mode == "value"
                and re.fullmatch(r"\d{4}-\d{2}-\d{2}", text[i:j])
                and text[j : j + 1] == " "
                and re.match(r"\d{2}:\d{2}", text[j + 1 : j + 6])
            ):
                j += 1
                while j < n and _BARE.match(text[j]):
                    j += 1
            token = text[i:j]
            if mode == "value" and _DATETIME_RE.fullmatch(token):
                if len(tokens) >= _MAX_DATETIMES:
                    raise ValueError(f"plugin.toml: more than {_MAX_DATETIMES} date-time values")
                out.append(_stand_in(token, len(tokens)))
                tokens.append(token)
            else:
                out.append(token)
            i = j
            continue
        out.append(c)
        i += 1
    return "".join(out), tokens


def _free_form(path: list[str | int]) -> bool:
    """Whether ``path`` lies in a free-form value the host keeps as written.

    Args:
        path: Keys and array indexes from the root.

    Returns:
        ``True`` inside ``[vars]``, an event consumer's ``filter`` or a
        setting's ``default``.
    """
    if path[:1] == ["vars"]:
        return len(path) > 1
    if path[:2] == ["events", "consumers"] and len(path) > 3 and path[3] == "filter":
        return True
    if path[:1] == ["settings"]:
        return any(
            isinstance(path[k], int) and path[k + 1] == "default" for k in range(1, len(path) - 1)
        )
    return False


def _refuse_floats(value: Any, path: list[str | int]) -> None:
    """Refuse a float anywhere outside a free-form value.

    Args:
        value: Parsed value.
        path: Path of ``value`` from the root.

    Raises:
        ValueError: Naming the first float outside a free-form value.
    """
    if _free_form(path):
        return
    if isinstance(value, float):
        at = "".join(
            f"[{p}]" if isinstance(p, int) else (p if k == 0 else f".{p}")
            for k, p in enumerate(path)
        )
        raise ValueError(f"plugin.toml: `{at}` must be an integer, not a float")
    if isinstance(value, list):
        for k, item in enumerate(value):
            _refuse_floats(item, [*path, k])
    elif isinstance(value, dict):
        for k, item in value.items():
            _refuse_floats(item, [*path, k])


def _map_datetimes(value: Any, tokens: list[str]) -> Any:
    """Replace each stand-in with its original token, canonically written.

    Args:
        value: Parsed value holding stand-ins.
        tokens: Original tokens, by index.

    Returns:
        A copy with :class:`TomlDatetime` in place of each stand-in.
    """
    if isinstance(value, dict):
        return {k: _map_datetimes(v, tokens) for k, v in value.items()}
    if isinstance(value, list):
        return [_map_datetimes(v, tokens) for v in value]
    if isinstance(value, (_dt.date, _dt.time)):
        return TomlDatetime(canonical_datetime(tokens[_stand_in_index(value)]))
    return value


def read_manifest_text(text: str) -> tuple[dict[str, Any], dict[str, Any]]:
    """Parse ``plugin.toml`` text the way the host does.

    Syntax errors come from parsing the source as written, so their line and
    column point into it. A float in a field the host reads as an integer is
    refused next.

    Args:
        text: ``plugin.toml`` source.

    Returns:
        ``(view, exact)``: the validator's view (date-times are stand-ins of the
        right kind) and the formatter's read (date-times are
        :class:`TomlDatetime` with their full precision).

    Raises:
        tomllib.TOMLDecodeError: On a TOML syntax error.
        ValueError: On a float in an integer field.
    """
    tomllib.loads(text)
    swapped, tokens = swap_datetimes(text)
    view = tomllib.loads(swapped)
    _refuse_floats(view, [])
    return view, _map_datetimes(view, tokens)
