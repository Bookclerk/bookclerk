"""Find the calls to the bindings of ``[bindings]`` in a plugin's sources.

The calls, such as ``env.ACTIVITY.wishlist.add``, are compared with the ``[bindings]`` rows of the manifest by the
same rules as ``bookclerk-plugin check`` (``binding-scan-cases.json``).
"""

from __future__ import annotations

import re
from collections.abc import Iterable
from typing import Any

_LOOKUPS = frozenset({"list", "listStatuses", "list_statuses", "search", "get", "names"})
"""Methods that only look something up; the others change something."""

_METHODS: dict[str, frozenset[str]] = {
    "library.books": frozenset({"search", "get", "names"}),
    "library.downloads": frozenset({"list", "request"}),
    "library.holdings": frozenset({"list"}),
    "library.fingerprints": frozenset({"list", "get"}),
    "library.listings": frozenset({"list"}),
    "activity.wishlist": frozenset({"list", "add", "remove"}),
    "activity.follows": frozenset({"list", "add", "remove"}),
    "activity.progress": frozenset(
        {
            "list",
            "listStatuses",
            "list_statuses",
            "setPosition",
            "set_position",
            "setFinished",
            "set_finished",
            "setStatus",
            "set_status",
        }
    ),
    "activity.ratings": frozenset({"list", "save", "remove"}),
    "activity.reviews": frozenset({"list", "save", "remove"}),
    "discover.shelves": frozenset({"list", "get"}),
    "patrons": frozenset(
        {"list", "linkUrl", "link_url", "linked", "unlink", "redeemCode", "redeem_code"}
    ),
}
"""The methods of each part of a binding, and of ``env.PATRONS``.

``env.DISCOVER.search`` and ``env.DISCOVER.matches`` are calls of their own.
"""

_EVENT_AREAS = (
    ("edition_", "library.books"),
    ("book_", "library.downloads"),
    ("ingest_batch_finished", "library.downloads"),
    ("holding_", "library.holdings"),
    ("wishlist_", "activity.wishlist"),
    ("follow_", "activity.follows"),
    ("progress_", "activity.progress"),
    ("reading_status_", "activity.progress"),
    ("rating_", "activity.ratings"),
    ("review_", "activity.reviews"),
)
"""How an event's type starts, with the area its row asks to read."""

_MEMBER = r"\s*[?!]?\.\s*([A-Za-z0-9_$]+)"
_CALL = re.compile(
    r"(?<![A-Za-z0-9_$])(LIBRARY|ACTIVITY|DISCOVER|PATRONS)(?![A-Za-z0-9_$])"
    rf"(?:{_MEMBER}(?:{_MEMBER})?)?"
)


def _without_comments(source: str, language: str) -> str:
    """Drop comments, so that an example in one is no call.

    Args:
        source: Module text.
        language: ``js`` or ``python``.

    Returns:
        The text without block comments, docstrings and comment lines. A
        comment after code stays, since it may be in a string.
    """
    if language == "js":
        blocks, line = r"/\*.*?(?:\*/|\Z)", "//"
    else:
        blocks, line = r"""\"{3}.*?(?:\"{3}|\Z)|\'{3}.*?(?:\'{3}|\Z)""", "#"
    kept = re.sub(blocks, " ", source, flags=re.DOTALL)
    return "\n".join(text for text in kept.split("\n") if not text.lstrip().startswith(line))


def _spelled(scope: str) -> tuple[str, str, str]:
    """Return how a scope's manifest row and binding are written.

    Args:
        scope: Scope name, such as ``activity.wishlist:write``.

    Returns:
        The table, the ``env`` path and the access.
    """
    area, access = scope.split(":")
    binding, dot, part = area.partition(".")
    return f"bindings.{area}", f"env.{binding.upper()}{dot}{part}", access


def binding_warnings(m: dict[str, Any], sources: Iterable[tuple[str, str]]) -> list[str]:
    """Compare the binding calls in a plugin's sources with its manifest.

    Args:
        m: A validated manifest.
        sources: The language (``js`` or ``python``) and text of each module.

    Returns:
        One warning for each scope a call needs and no row asks for, then one
        for each a row asks for and no call needs.
    """
    from .tools import HOST_EVENT_TYPES, binding_scopes

    found: set[str] = set()
    opaque = False
    for language, source in sources:
        for match in _CALL.finditer(_without_comments(source, language)):
            binding, first, second = match.groups()
            whole = binding == "PATRONS"
            area = "patrons" if whole else f"{binding.lower()}.{first}"
            name = first if whole else second
            if area in ("discover.search", "discover.matches"):
                found.add(f"{area}:read")
                continue
            if name in _METHODS.get(area, ()):
                found.add(f"{area}:{'read' if name in _LOOKUPS else 'write'}")
            else:
                opaque = True
    rows = binding_scopes(m)
    asked = set(rows)
    for row in (m.get("events") or {}).get("consumers") or []:
        # Another plugin's event asks for that plugin's scope, whatever its name.
        if row["type"] not in HOST_EVENT_TYPES:
            continue
        asked.update(
            f"{area}:read" for prefix, area in _EVENT_AREAS if row["type"].startswith(prefix)
        )
    warnings = []
    for scope in sorted(found - asked):
        table, binding, access = _spelled(scope)
        warnings.append(
            f"warning: the plugin calls {binding}, which needs `[{table}]` with "
            f'`access = ["{access}"]` in plugin.toml; without it the call is refused.'
        )
    for scope in rows:
        if opaque or scope in found:
            continue
        table, binding, access = _spelled(scope)
        warnings.append(
            f"warning: plugin.toml asks for `{access}` in `[{table}]`, but no call to {binding} "
            "needs it. Ask only for what the plugin uses."
        )
    return warnings
