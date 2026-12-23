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

_MAX_DATETIMES = 3_000_000
"""Most date-time tokens one manifest may hold: a date stand-in codes its index
as days after 1000-01-01, which stays inside year 9999."""

_STAND_IN_EPOCH = _dt.date(1000, 1, 1)
"""Day 0 of a date stand-in."""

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
        Stand-in text: dates carry the index as days after 1000-01-01, a local
        time as milliseconds of the day.
    """
    m = _DATETIME_RE.fullmatch(token)
    if m is None:
        return token
    if m.group(7) is not None:
        secs, ms = divmod(index, 1000)
        return f"{secs // 3600:02d}:{secs // 60 % 60:02d}:{secs % 60:02d}.{ms:03d}"
    date = (_STAND_IN_EPOCH + _dt.timedelta(days=index)).isoformat()
    if m.group(2) is None:
        return date
    return f"{date}T12:00:00" if m.group(6) is None else f"{date}T12:00:00Z"


def _stand_in_index(value: _dt.date | _dt.time) -> int:
    """Read a stand-in's index back from its parsed value.

    Args:
        value: A parsed stand-in.

    Returns:
        The token index.
    """
    if isinstance(value, _dt.time):
        secs = value.hour * 3600 + value.minute * 60 + value.second
        return secs * 1000 + value.microsecond // 1000
    day = value.date() if isinstance(value, _dt.datetime) else value
    return (day - _STAND_IN_EPOCH).days


def _kind(value: _dt.date | _dt.time | str) -> str:
    """The TOML kind of a parsed date-time or of a token's text.

    Args:
        value: A parsed value or a token.

    Returns:
        ``"date"``, ``"time"``, ``"local"`` (local date-time) or ``"offset"``.
    """
    if isinstance(value, str):
        m = _DATETIME_RE.fullmatch(value)
        if m is None:
            return ""
        if m.group(7) is not None:
            return "time"
        if m.group(2) is None:
            return "date"
        return "local" if m.group(6) is None else "offset"
    if isinstance(value, _dt.datetime):
        return "local" if value.tzinfo is None else "offset"
    return "time" if isinstance(value, _dt.time) else "date"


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


_INTEGER_RANGES: dict[str, tuple[int, int]] = {
    "u16": (0, 65535),
    "u32": (0, 4294967295),
    "i64": (-(2**63), 2**63 - 1),
}
"""Inclusive bounds of each Rust integer type a manifest field uses."""

_INTEGER_FIELDS: tuple[tuple[tuple[str, ...], str], ...] = tuple(
    (tuple(pattern.split(".")), rust_type)
    for pattern, rust_type in (
        ("api_version", "u32"),
        ("capabilities.network.tcp.*.ports.*", "u16"),
        ("kv_namespaces.*.max_value_bytes", "u32"),
        ("kv_namespaces.*.max_keys", "u32"),
        ("events.consumers.*.schema_versions.*", "u32"),
        ("events.consumers.*.max_retries", "u32"),
        ("events.consumers.*.message_retention_period", "u32"),
        ("queues.consumers.*.max_batch_size", "u32"),
        ("queues.consumers.*.max_batch_timeout", "u32"),
        ("queues.consumers.*.max_retries", "u32"),
        ("queues.consumers.*.retry_delay", "u32"),
        ("queues.consumers.*.max_concurrency", "u32"),
        ("queues.consumers.*.message_retention_period", "u32"),
        ("workerd.limits.cpu_ms", "u32"),
        ("workerd.limits.subrequests", "u32"),
        ("webhooks.*.max_body_bytes", "u32"),
        ("webhooks.*.rate_per_minute", "u32"),
        ("webhooks.*.retention_secs", "u32"),
        ("webhooks.*.response_timeout_ms", "u32"),
        ("webhooks.*.signature.timestamp_tolerance_secs", "u32"),
        ("acquire.downloads_per_day", "i64"),
        ("acquire.min_gap_seconds", "i64"),
        ("acquire.cooldown_seconds", "i64"),
        ("settings.*.default_port", "u16"),
        ("settings.*.columns.*.default_port", "u16"),
    )
)
"""Manifest fields the host reads as integers; ``*`` is any index or key.

A float here fails the host's parse. A float anywhere else is free-form data
the host keeps (``[vars]``, an event ``filter``, a setting ``default``), a key
the host ignores, or a type error the validator reports. An integer here must
fit the field's Rust type (see :data:`_INTEGER_RANGES`), or the host's parse
fails.
"""

_I64_MIN = -(2**63)
"""Smallest signed 64-bit integer."""

_I64_MAX = 2**63 - 1
"""Largest signed 64-bit integer."""

_U64_MAX = 2**64 - 1
"""Largest unsigned 64-bit integer (a JSON value may hold up to this)."""


def _free_form_zone(path: list[str | int]) -> str | None:
    """How the host stores the free-form value at ``path``.

    Args:
        path: Keys and array indexes from the root.

    Returns:
        ``"toml"`` inside ``[vars]`` (signed 64-bit integers), ``"json"``
        inside an event consumer's ``filter`` or a setting's ``default``
        (integers from the signed 64-bit minimum to the unsigned 64-bit
        maximum), otherwise ``None``.
    """
    if path[:1] == ["vars"]:
        return "toml" if len(path) > 1 else None
    if path[:2] == ["events", "consumers"] and len(path) > 3 and path[3] == "filter":
        return "json"
    if path[:1] == ["settings"] and any(
        isinstance(path[k], int) and path[k + 1] == "default" for k in range(1, len(path) - 1)
    ):
        return "json"
    return None


def _integer_field(path: list[str | int]) -> str | None:
    """The host's integer type for ``path``, if it is one of :data:`_INTEGER_FIELDS`.

    Args:
        path: Keys and array indexes from the root.

    Returns:
        The field's Rust type (``"u16"``, ``"u32"`` or ``"i64"``), or ``None``.
    """
    for pattern, rust_type in _INTEGER_FIELDS:
        if len(pattern) == len(path) and all(
            part in ("*", str(p)) for part, p in zip(pattern, path, strict=True)
        ):
            return rust_type
    return None


def _path_text(path: list[str | int]) -> str:
    """Write a path the way manifest errors name it (``settings[0].default``).

    Args:
        path: Keys and array indexes from the root.

    Returns:
        Dotted text.
    """
    return "".join(
        f"[{p}]" if isinstance(p, int) else (p if k == 0 else f".{p}") for k, p in enumerate(path)
    )


def _refuse_numbers(value: Any, path: list[str | int]) -> None:
    """Refuse the numbers the host's parse refuses.

    Args:
        value: Parsed value.
        path: Path of ``value`` from the root.

    Raises:
        ValueError: On a float in a field the host reads as an integer, an
            integer outside that field's Rust type, or an integer outside the
            range a free-form value can hold.
    """
    if isinstance(value, float):
        if _integer_field(path) is not None:
            raise ValueError(f"plugin.toml: `{_path_text(path)}` must be an integer, not a float")
    elif isinstance(value, int) and not isinstance(value, bool):
        rust_type = _integer_field(path)
        if rust_type is not None:
            lo, hi = _INTEGER_RANGES[rust_type]
            if not lo <= value <= hi:
                raise ValueError(f"plugin.toml: `{_path_text(path)}` must be between {lo} and {hi}")
            return
        zone = _free_form_zone(path)
        if zone == "toml" and not _I64_MIN <= value <= _I64_MAX:
            raise ValueError(
                f"plugin.toml: `{_path_text(path)}` is outside the signed 64-bit integer range"
            )
        if zone == "json" and not _I64_MIN <= value <= _U64_MAX:
            raise ValueError(
                f"plugin.toml: `{_path_text(path)}` is outside the 64-bit integer range"
            )
    elif isinstance(value, list):
        for k, item in enumerate(value):
            _refuse_numbers(item, [*path, k])
    elif isinstance(value, dict):
        for k, item in value.items():
            _refuse_numbers(item, [*path, k])


def _map_datetimes(value: Any, tokens: list[str], restored: set[int] | None = None) -> Any:
    """Replace each stand-in with its original token, canonically written.

    Args:
        value: Parsed value holding stand-ins.
        tokens: Original tokens, by index.
        restored: Indexes already put back (shared across the walk).

    Returns:
        A copy with :class:`TomlDatetime` in place of each stand-in.

    Raises:
        ValueError: When a date-time is not a stand-in the scanner placed: an
            unknown or repeated index, or a kind other than its token's.
    """
    if restored is None:
        restored = set()
    if isinstance(value, dict):
        return {k: _map_datetimes(v, tokens, restored) for k, v in value.items()}
    if isinstance(value, list):
        return [_map_datetimes(v, tokens, restored) for v in value]
    if isinstance(value, (_dt.date, _dt.time)):
        index = _stand_in_index(value)
        if (
            not 0 <= index < len(tokens)
            or index in restored
            or _kind(tokens[index]) != _kind(value)
        ):
            raise ValueError("plugin.toml: a date-time value is not one the host reads")
        restored.add(index)
        return TomlDatetime(canonical_datetime(tokens[index]))
    return value


def read_manifest_text(text: str) -> tuple[dict[str, Any], dict[str, Any]]:
    """Parse ``plugin.toml`` text the way the host does.

    Syntax errors come from parsing the source as written, so their line and
    column point into it. What else the host's parse refuses is refused next:
    a float in a field the host reads as an integer, and an integer outside
    the range a free-form value (``[vars]``, an event ``filter``, a setting
    ``default``) can hold.

    Args:
        text: ``plugin.toml`` source.

    Returns:
        ``(view, exact)``: the validator's view (date-times are stand-ins of the
        right kind) and the formatter's read (date-times are
        :class:`TomlDatetime` with their full precision).

    Raises:
        tomllib.TOMLDecodeError: On a TOML syntax error.
        ValueError: On a float in an integer field or an out-of-range integer.
    """
    tomllib.loads(text)
    swapped, tokens = swap_datetimes(text)
    view = tomllib.loads(swapped)
    _refuse_numbers(view, [])
    return view, _map_datetimes(view, tokens)
