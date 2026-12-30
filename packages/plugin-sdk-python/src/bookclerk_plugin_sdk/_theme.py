"""Checks a theme package's ``theme.json`` and logos.

The rules and messages are the host's (``theme-cases.json``; the host's own
check is the ``bookclerk-theme`` crate).
"""

from __future__ import annotations

import json
import re
import unicodedata
import zlib
from collections.abc import Callable, Iterable, Mapping
from pathlib import Path
from typing import Any, NoReturn

from ._theme_classic import CLASSIC_THEME_JSON

_MAX_THEME_BYTES = 16 * 1024
_MAX_LOGO_BYTES = 32 * 1024
_MIN_LOGO_HEIGHT = 30
_MAX_LOGO_SIDE = 1024
_MAX_LOGO_ASPECT = 6
_MAX_FAMILIES = 8
_MAX_FAMILY_LEN = 48

_CLASSIC: dict[str, Any] = json.loads(CLASSIC_THEME_JSON)
"""The classic theme, which fills what a theme leaves out."""

_COLOR_ROLES = (
    "page",
    "bar",
    "card",
    "cardInset",
    "control",
    "panel",
    "panelStrong",
    "text",
    "textSoft",
    "accent",
    "accentText",
    "attention",
    "attentionText",
    "attentionOnText",
    "scrim",
)
"""The ``light`` / ``dark`` colour roles."""

_PLAYER_ROLES = ("page", "bar", "panel", "text", "textSoft", "accent", "mark")
"""The ``player`` colour roles."""

_EMAIL_ROLES = {
    "page": "page",
    "card": "card",
    "panel": "panel",
    "text": "text",
    "mutedText": "textSoft",
    "accent": "attention",
    "line": "panelStrong",
    "buttonBackground": "text",
    "buttonText": "page",
}
"""Each ``email`` colour role, with the ``light`` role it follows when left out."""

_FONT_KEYWORDS = frozenset(
    (
        "serif",
        "sans-serif",
        "monospace",
        "system-ui",
        "ui-serif",
        "ui-sans-serif",
        "ui-rounded",
        "ui-monospace",
        "-apple-system",
        "BlinkMacSystemFont",
    )
)
"""Font names CSS reads as keywords."""

_FONT_RESERVED = frozenset(
    ("inherit", "initial", "unset", "revert", "revert-layer", "default", "none")
)
"""Words that mean something else in ``font-family``."""

_COLOR_RE = re.compile(r"#[0-9a-fA-F]{6}")
_FAMILY_RE = re.compile(r"[A-Za-z](?:[A-Za-z0-9 -]*[A-Za-z0-9])?")
_PATH_PART_RE = re.compile(r"[A-Za-z0-9_-][A-Za-z0-9._-]*")
_PNG_DEPTHS = {0: (1, 2, 4, 8, 16), 2: (8, 16), 3: (1, 2, 4, 8), 4: (8, 16), 6: (8, 16)}
"""Bit depths the PNG format defines per colour type."""


def _error(at: str, problem: str) -> ValueError:
    """Build the error for one value.

    Args:
        at: Dotted path of the value; empty for the whole document.
        problem: The broken rule.

    Returns:
        The error to raise.
    """
    return ValueError(f"{at}: {problem}" if at else problem)


def _refuse_constant(name: str) -> NoReturn:
    """Refuse ``NaN`` and ``Infinity``, which JSON does not have.

    Args:
        name: The word found.

    Raises:
        ValueError: Always.
    """
    raise ValueError(name)


def _refuse_unknown(value: Mapping[str, Any], at: str, known: Iterable[str]) -> None:
    """Refuse keys the format does not have.

    Args:
        value: The object to look at.
        at: Its path.
        known: Keys it may have.

    Raises:
        ValueError: If it has another key.
    """
    allowed = set(known)
    for key in sorted(value):
        if key not in allowed:
            raise _error(f"{at}.{key}" if at else key, "unknown key")


def _section(document: Mapping[str, Any], key: str, known: Iterable[str]) -> dict[str, Any]:
    """Read an optional section.

    Args:
        document: The object holding it.
        key: Its key, also its path.
        known: Keys it may have.

    Returns:
        The section, empty when absent.

    Raises:
        ValueError: If it is not an object or has an unknown key.
    """
    value = document.get(key, {})
    if not isinstance(value, dict):
        raise _error(key, "must be an object")
    _refuse_unknown(value, key, known)
    return value


def _text(value: object, at: str) -> str:
    """Read a text value.

    Args:
        value: The value.
        at: Its path.

    Returns:
        The text.

    Raises:
        ValueError: If it is not text.
    """
    if not isinstance(value, str):
        raise _error(at, "must be text")
    return value


def _colors(
    section: Mapping[str, Any], at: str, roles: Iterable[str], fallback: Callable[[str], str]
) -> dict[str, str]:
    """Read the listed colours of a section, filling gaps.

    Args:
        section: The section.
        at: Its path.
        roles: Roles to read.
        fallback: Gives a role's colour when the section leaves it out.

    Returns:
        The colours by role, lower case.

    Raises:
        ValueError: If a value is not ``#rrggbb``.
    """
    out: dict[str, str] = {}
    for role in roles:
        if role not in section:
            out[role] = fallback(role)
            continue
        value = _text(section[role], f"{at}.{role}")
        if not _COLOR_RE.fullmatch(value):
            raise _error(f"{at}.{role}", "must be a color written #rrggbb")
        out[role] = value.lower()
    return out


def _is_family(name: str) -> bool:
    """Say whether a name may appear in a font stack.

    Args:
        name: The name.

    Returns:
        True for a CSS font keyword or a plain family name.
    """
    return name in _FONT_KEYWORDS or (
        len(name) <= _MAX_FAMILY_LEN
        and _FAMILY_RE.fullmatch(name) is not None
        and name.lower() not in _FONT_RESERVED
    )


def _check_fonts(section: Mapping[str, Any], at: str, key: str) -> None:
    """Check a font stack.

    Args:
        section: The section that may hold it.
        at: The section's path.
        key: The stack's key.

    Raises:
        ValueError: If it is not a list of plain names ending in a generic
            family.
    """
    if key not in section:
        return
    where = f"{at}.{key}"
    value = section[key]
    if not isinstance(value, list):
        raise _error(where, "must be a list of font names")
    names = [_text(name, where) for name in value]
    if not 1 <= len(names) <= _MAX_FAMILIES:
        raise _error(where, f"needs 1 to {_MAX_FAMILIES} font names")
    if not all(_is_family(name) for name in names):
        raise _error(
            where, f"font names are 1 to {_MAX_FAMILY_LEN} letters, digits, spaces and hyphens"
        )
    if names[-1] not in ("serif", "sans-serif", "monospace"):
        raise _error(where, "must end with serif, sans-serif or monospace")


def _check_choice(
    document: Mapping[str, Any], key: str, choices: tuple[str, ...], expected: str
) -> None:
    """Check an optional named choice.

    Args:
        document: The theme document.
        key: The choice's key.
        choices: Names it may have.
        expected: How the message lists them.

    Raises:
        ValueError: If it is another value.
    """
    if key in document and _text(document[key], key) not in choices:
        raise _error(key, f"must be {expected}")


#: Characters that break a line or change the direction of text without being
#: control characters.
_LAYOUT_CHARS = frozenset(
    "\u061c\u200e\u200f\u2028\u2029\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069"
)


def _check_label(label: str, at: str) -> None:
    """Check a name or description people read.

    Args:
        label: The text.
        at: Its path.

    Raises:
        ValueError: If it is blank, longer than 64 characters or has a control
            character or a mark that breaks a line or changes the direction of
            text.
    """
    if (
        not label.strip()
        or len(label) > 64
        or any(unicodedata.category(char) == "Cc" or char in _LAYOUT_CHARS for char in label)
    ):
        raise _error(
            at,
            "must be one line of 1 to 64 characters, "
            "without marks that change the direction of text",
        )


def _channels(color: str) -> tuple[float, float, float]:
    """Split a colour into its channels.

    Args:
        color: A checked ``#rrggbb``.

    Returns:
        Red, green and blue, 0 to 255.
    """
    return int(color[1:3], 16), int(color[3:5], 16), int(color[5:7], 16)


def _luminance(color: tuple[float, float, float]) -> float:
    """Compute WCAG relative luminance.

    Args:
        color: Channels from 0 to 255; they need not be whole.

    Returns:
        0 for black to 1 for white.
    """
    r, g, b = (
        value / 12.92 if value <= 0.04045 else ((value + 0.055) / 1.055) ** 2.4
        for value in (channel / 255 for channel in color)
    )
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def _check_pair(
    palette: Mapping[str, str], at: str, role: str, on: str, needed: float, share: float = 1.0
) -> None:
    """Refuse a pair of colours that are too close.

    Args:
        palette: Colours by role.
        at: The palette's path.
        role: The colour on top.
        on: The colour behind it.
        needed: The least contrast.
        share: The top colour's opacity, 0 to 1.

    Raises:
        ValueError: If the contrast is lower.
    """
    top, under = _channels(palette[role]), _channels(palette[on])
    r, g, b = (a * share + b * (1 - share) for a, b in zip(top, under, strict=True))
    low, high = sorted((_luminance((r, g, b)), _luminance(under)))
    found = (high + 0.05) / (low + 0.05)
    if found < needed:
        faded = "" if share == 1.0 else f" at {share:.0%} opacity"
        raise _error(
            f"{at}.{role}",
            f"contrast with {at}.{on}{faded} is {found:.2f}, needs {needed:g}",
        )


def _check_mode(palette: Mapping[str, str], at: str) -> None:
    """Check one mode's colours against each other.

    Args:
        palette: Colours by role.
        at: ``light`` or ``dark``.

    Raises:
        ValueError: If a pair is too close, or the mode is the wrong way round.
    """
    page_is_lighter = _luminance(_channels(palette["page"])) > _luminance(
        _channels(palette["text"])
    )
    if page_is_lighter != (at == "light"):
        side = "lighter" if at == "light" else "darker"
        raise _error(f"{at}.page", f"must be {side} than the text")
    for on in ("page", "bar", "card", "cardInset", "control", "panel"):
        _check_pair(palette, at, "text", on, 4.5, 0.7)
        _check_pair(palette, at, "accentText", on, 4.5)
        _check_pair(palette, at, "attentionText", on, 4.5)
        _check_pair(palette, at, "accent", on, 3)
        _check_pair(palette, at, "attention", on, 3)
    _check_pair(palette, at, "text", "panelStrong", 4.5)
    _check_pair(palette, at, "textSoft", "page", 4.5)
    _check_pair(palette, at, "attentionOnText", "text", 3)
    _check_pair(palette, at, "attentionOnText", "textSoft", 3)


def _mode(document: Mapping[str, Any], at: str) -> dict[str, str]:
    """Read the ``light`` or ``dark`` section.

    Args:
        document: The theme document.
        at: The section's key.

    Returns:
        Its colours by role, filled from the classic theme.

    Raises:
        ValueError: If a value breaks a rule.
    """
    section = _section(document, at, (*_COLOR_ROLES, "scrimOpacity"))
    palette = _colors(section, at, _COLOR_ROLES, lambda role: _CLASSIC[at][role])
    opacity = section.get("scrimOpacity", 40)
    if (
        not isinstance(opacity, (int, float))
        or isinstance(opacity, bool)
        or not 30 <= opacity <= 85
        or opacity != int(opacity)
    ):
        raise _error(f"{at}.scrimOpacity", "must be a whole number from 30 to 85")
    return palette


def _email(document: Mapping[str, Any], light: Mapping[str, str]) -> dict[str, str]:
    """Read the ``email`` section.

    Args:
        document: The theme document.
        light: The light mode's colours, which omitted ones follow.

    Returns:
        Its colours by role.

    Raises:
        ValueError: If a value breaks a rule.
    """
    section = _section(document, "email", (*_EMAIL_ROLES, "heading", "body"))

    def follow(role: str) -> str:
        """Give an omitted role the light colour the theme set, else the classic one."""
        own = light[_EMAIL_ROLES[role]]
        classic: str = _CLASSIC["email"][role]
        return classic if own == _CLASSIC["light"][_EMAIL_ROLES[role]] else own

    palette = _colors(section, "email", _EMAIL_ROLES, follow)
    _check_fonts(section, "email", "heading")
    _check_fonts(section, "email", "body")
    return palette


def _logo_files(document: Mapping[str, Any]) -> list[str]:
    """Check the ``logos`` section.

    Args:
        document: The theme document.

    Returns:
        The files it names, each once.

    Raises:
        ValueError: If a path could leave the package or a key is missing.
    """
    if "logos" not in document:
        return []
    logos = _section(document, "logos", ("light", "dark", "alt"))
    if "light" not in logos:
        raise _error("logos.light", "missing")
    light = _text(logos["light"], "logos.light")
    dark = _text(logos.get("dark", light), "logos.dark")
    if "alt" not in logos:
        raise _error("logos.alt", "missing")
    _check_label(_text(logos["alt"], "logos.alt"), "logos.alt")
    for slot, file in (("light", light), ("dark", dark)):
        plain = (
            len(file) <= 200
            and file.endswith(".png")
            and all(_PATH_PART_RE.fullmatch(part) for part in file.split("/"))
        )
        if not plain:
            raise _error(f"logos.{slot}", "must be the relative path of a .png file in the package")
    return list(dict.fromkeys((light, dark)))


def check_theme_document(document: bytes) -> list[str]:
    """Check a theme document.

    Values it leaves out come from the classic theme, and the contrast rules
    apply to the filled-in colours.

    Args:
        document: The file.

    Returns:
        The logo files it names, each once, relative to the package.

    Raises:
        ValueError: Naming the first value that breaks a rule.

    Examples:
        >>> check_theme_document(b'{"schemaVersion": 1}')
        []
    """
    if len(document) > _MAX_THEME_BYTES:
        raise _error("", f"the file is larger than {_MAX_THEME_BYTES} bytes")
    try:
        parsed = json.loads(document.decode("utf-8"), parse_constant=_refuse_constant)
        # Half of a surrogate pair is no character: the host refuses the
        # file, and this fails to encode it.
        json.dumps(parsed, ensure_ascii=False).encode("utf-8")
    except (ValueError, RecursionError):
        raise _error("", "not valid JSON") from None
    if not isinstance(parsed, dict):
        raise _error("", "must be an object")
    if "schemaVersion" not in parsed:
        raise _error("schemaVersion", "missing")
    version = parsed["schemaVersion"]
    if not isinstance(version, (int, float)) or isinstance(version, bool) or version != 1:
        raise _error("schemaVersion", "must be 1, the theme format this version of Bookclerk reads")
    _refuse_unknown(
        parsed,
        "",
        (
            "$schema",
            "schemaVersion",
            "light",
            "dark",
            "player",
            "typography",
            "corners",
            "spacing",
            "logos",
            "email",
        ),
    )
    _text(parsed.get("$schema", ""), "$schema")

    light = _mode(parsed, "light")
    dark = _mode(parsed, "dark")
    player = _colors(
        _section(parsed, "player", _PLAYER_ROLES),
        "player",
        _PLAYER_ROLES,
        lambda role: _CLASSIC["player"][role],
    )
    typography = _section(parsed, "typography", ("heading", "body"))
    _check_fonts(typography, "typography", "heading")
    _check_fonts(typography, "typography", "body")
    _check_choice(
        parsed,
        "corners",
        ("square", "subtle", "rounded", "round"),
        "square, subtle, rounded or round",
    )
    _check_choice(
        parsed, "spacing", ("compact", "comfortable", "roomy"), "compact, comfortable or roomy"
    )
    email = _email(parsed, light)

    _check_mode(light, "light")
    _check_mode(dark, "dark")
    for on in ("page", "bar", "panel"):
        _check_pair(player, "player", "text", on, 4.5)
        _check_pair(player, "player", "textSoft", on, 4.5)
        _check_pair(player, "player", "accent", on, 4.5)
        _check_pair(player, "player", "mark", on, 3)
        # The chapter list fades a chapter's number, and one already heard.
        _check_pair(player, "player", "text", on, 4.5, 0.85)
        _check_pair(player, "player", "textSoft", on, 4.5, 0.8)
    for role, on in (
        ("text", "page"),
        ("text", "card"),
        ("text", "panel"),
        ("mutedText", "page"),
        ("mutedText", "card"),
        ("buttonText", "buttonBackground"),
    ):
        _check_pair(email, "email", role, on, 4.5)
    return _logo_files(parsed)


def _header_size(data: bytes) -> tuple[int, int] | None:
    """Read the size out of a PNG header.

    Args:
        data: The ``IHDR`` chunk's data.

    Returns:
        Width and height, or None when a field has a value the format does not
        define.
    """
    if len(data) != 13:
        return None
    depth, color, compression, filtering, interlace = data[8:]
    if (
        depth not in _PNG_DEPTHS.get(color, ())
        or compression != 0
        or filtering != 0
        or interlace > 1
    ):
        return None
    return int.from_bytes(data[:4], "big"), int.from_bytes(data[4:8], "big")


def logo_problem(logo: bytes) -> str | None:
    """Check a logo: a small, well-formed, still PNG.

    Args:
        logo: The file.

    Returns:
        What is wrong with it, or None.
    """
    malformed = "is not a well-formed PNG"
    if len(logo) > _MAX_LOGO_BYTES:
        return f"is larger than {_MAX_LOGO_BYTES} bytes"
    if not logo.startswith(b"\x89PNG\r\n\x1a\n"):
        return malformed
    at = 8
    size: tuple[int, int] | None = None
    has_data = False
    while True:
        if at + 12 > len(logo):
            return malformed
        length = int.from_bytes(logo[at : at + 4], "big")
        end = at + 12 + length
        if end > len(logo):
            return malformed
        checked = logo[at + 4 : at + 8 + length]
        if zlib.crc32(checked) != int.from_bytes(logo[at + 8 + length : end], "big"):
            return malformed
        kind = checked[:4]
        if size is None:
            size = _header_size(checked[4:]) if kind == b"IHDR" else None
            if size is None:
                return malformed
        elif kind == b"IEND":
            if length != 0 or not has_data or end != len(logo):
                return malformed
            break
        elif kind == b"IDAT":
            has_data = True
        elif kind in (b"acTL", b"fcTL", b"fdAT"):
            return "is animated"
        elif kind != b"PLTE" and not kind[:1].islower():
            return malformed
        at = end
    width, height = size
    if (
        _MIN_LOGO_HEIGHT <= height <= _MAX_LOGO_SIDE
        and 1 <= width <= _MAX_LOGO_SIDE
        and width <= height * _MAX_LOGO_ASPECT
    ):
        return None
    return (
        f"must be {_MIN_LOGO_HEIGHT} to {_MAX_LOGO_SIDE} pixels high, at most "
        f"{_MAX_LOGO_SIDE} wide and at most {_MAX_LOGO_ASPECT} times as wide as high"
    )


def check_theme(document: bytes, name: str, read: Callable[[str], bytes | None]) -> list[str]:
    """Check everything a theme is made of.

    Args:
        document: The ``theme.json`` file.
        name: The plugin's name, which becomes the theme's.
        read: Returns a package file, or None when it is not there.

    Returns:
        The logo files the theme uses.

    Raises:
        ValueError: Naming the first value or logo that breaks a rule.
    """
    files = check_theme_document(document)
    _check_label(name, "name")
    for at, file in zip(("logos.light", "logos.dark"), files, strict=False):
        logo = read(file)
        if logo is None:
            raise _error(at, "missing")
        problem = logo_problem(logo)
        if problem is not None:
            raise _error(at, f"the logo {problem}")
    return files


def packaged_theme(root: Path, m: Mapping[str, Any]) -> list[str]:
    """Check the theme of a ``runtime = "data"`` package on disk.

    Args:
        root: The package's folder.
        m: Its validated manifest.

    Returns:
        The files the theme is made of, relative to the package.

    Raises:
        FileNotFoundError: If a file is missing.
        ValueError: If a file is a link, or the theme breaks a rule.
    """
    file = str(m["theme"]["file"])

    def read_file(relative: str) -> bytes:
        """Read a package file, refusing links on the way to it."""
        current = root
        for part in relative.split("/"):
            current = current / part
            if current.is_symlink():
                raise ValueError(f"refusing symlink in theme: {relative}")
        if not current.is_file():
            raise FileNotFoundError(f"theme file missing: {relative}")
        return current.read_bytes()

    document = read_file(file)
    try:
        return [file, *check_theme(document, str(m.get("name") or m["id"]), read_file)]
    except ValueError as exc:
        raise ValueError(f"{file}: {exc}") from exc
