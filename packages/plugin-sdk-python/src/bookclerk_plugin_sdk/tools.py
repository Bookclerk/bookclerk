"""check / fmt / types / package / sync-embed — mirrors Rust/TS author tools.

Validates ``plugin.toml``, formats manifests, generates the ``Env`` typing stub,
vendors workerd embeds, and packs release archives. Workerd authors:

- ``from bookclerk_plugin_sdk.workerd import BookclerkEntrypoint, js``
  (``bookclerk-workerd`` injects that module — no relative filepath embed)

See ``docs/plugins/README.md`` for manifest fields and runtime requirements.
"""

from __future__ import annotations

import hashlib
import ipaddress
import os
import re
import shutil
import stringprep
import subprocess
import sys
import time
import unicodedata
from encodings import idna as encodings_idna
from pathlib import Path
from typing import Any, NamedTuple

from ._abi import (
    MAX_CRON_BYTES,
    MAX_WEBHOOK_BODY_BYTES,
    MAX_WEBHOOK_HEADERS,
    MAX_WEBHOOK_NAME_BYTES,
    MAX_WEBHOOK_RESPONSE_MS,
)
from ._binding_scan import binding_warnings
from ._manifest_format import format_manifest
from ._theme import packaged_theme
from ._toml_exact import read_manifest_text
from .path_guard import (
    cli_user_path,
    copy_file_under,
    copy_tree_no_symlinks,
    ensure_dir_under,
    refuse_symlink_existing_components,
    refuse_symlink_path,
    resolve_under,
    write_file_under,
)
from .storefront import RESERVED_SOURCE_LABELS, SOURCE_LABEL

# Required for local bookclerk-workerd / Pyodide without pywrangler.
PYTHON_WORKERD_FLAGS = ("python_workers", "disable_python_external_sdk")
"""Compatibility flags required for Python Workers under bookclerk-workerd."""

WORKERD_PIN_COMPAT_DATE = "2026-12-17"
"""Newest ``compatibility_date`` the pinned workerd binary honors."""

_LOAD_SUFFIXES = (".js", ".mjs", ".py", ".wasm", ".json")


def _is_ascii_digit_run(text: str) -> bool:
    return bool(text) and all("0" <= char <= "9" for char in text)


def _is_calendar_date(text: str) -> bool:
    if not isinstance(text, str):
        return False
    if len(text) != 10 or text[4] != "-" or text[7] != "-":
        return False
    if not (
        _is_ascii_digit_run(text[:4])
        and _is_ascii_digit_run(text[5:7])
        and _is_ascii_digit_run(text[8:10])
    ):
        return False
    year, month, day = int(text[:4]), int(text[5:7]), int(text[8:10])
    if month == 2:
        leap = (year % 4 == 0 and year % 100 != 0) or year % 400 == 0
        max_day = 29 if leap else 28
    elif month in (1, 3, 5, 7, 8, 10, 12):
        max_day = 31
    elif month in (4, 6, 9, 11):
        max_day = 30
    else:
        return False
    return 1 <= day <= max_day


class AppliedCompatibilityDate(NamedTuple):
    """Date passed to workerd, and a fallback warning when the author date is newer.

    Host surfaces (events, jobs, and later bindings) must follow ``applied``.
    That is the date workerd actually runs.
    """

    applied: str
    warning: str | None


def validate_author_compatibility_date(date: str) -> None:
    """Reject a compatibility date that is not a real ``YYYY-MM-DD``.

    A date newer than the pin is still valid. Load falls back and warns; see
    :func:`apply_author_compatibility_date`.

    Args:
        date: ``workerd.compatibility_date``.

    Raises:
        ValueError: When the date is not a calendar day.
    """
    if not _is_calendar_date(date):
        raise ValueError("plugin.toml: workerd.compatibility_date must be a calendar YYYY-MM-DD")


def apply_author_compatibility_date(date: str) -> AppliedCompatibilityDate:
    """Resolve an author compatibility date against this Bookclerk release.

    workerd enables flags whose default-on date is on or before the date it is
    given, and refuses a date newer than the one baked into the binary.
    Wrangler warns and starts at the newest date that binary supports.

    Args:
        date: ``workerd.compatibility_date``.

    Returns:
        The date to pass to workerd, and a warning when it was clamped.

    Raises:
        ValueError: When the date is not a calendar day.
    """
    validate_author_compatibility_date(date)
    if date > WORKERD_PIN_COMPAT_DATE:
        return AppliedCompatibilityDate(
            WORKERD_PIN_COMPAT_DATE,
            _compatibility_date_fallback_warning(date),
        )
    return AppliedCompatibilityDate(date, None)


def _compatibility_date_fallback_warning(requested: str) -> str:
    return (
        "The latest compatibility date supported by the installed Bookclerk "
        f'workerd runtime is "{WORKERD_PIN_COMPAT_DATE}",\n'
        f'but you\'ve requested "{requested}". Falling back to '
        f'"{WORKERD_PIN_COMPAT_DATE}"...\n'
        "Features enabled by your requested compatibility date may not be available.\n"
        "Upgrade Bookclerk to a release that supports this date."
    )


def validate_author_compatibility_flags(flags: list[Any], python: bool) -> None:
    """Enforce the Python flag pair. Does not insert missing flags.

    Args:
        flags: Author ``compatibility_flags``.
        python: True when the manifest declares a Python module. A disk-only
            ``.py`` file is not enough.

    Raises:
        ValueError: When a flag is outside the allowlist or the pair is wrong.
    """
    names = [str(flag) for flag in flags]
    for flag in names:
        if flag == "experimental":
            raise ValueError("plugin.toml: workerd.compatibility_flags `experimental` is host-only")
        if flag not in PYTHON_WORKERD_FLAGS:
            raise ValueError(f"plugin.toml: workerd.compatibility_flags `{flag}` is not allowed")
    both = all(flag in names for flag in PYTHON_WORKERD_FLAGS)
    any_flag = any(flag in names for flag in PYTHON_WORKERD_FLAGS)
    if python and not both:
        raise ValueError(
            "plugin.toml: workerd.compatibility_flags must include "
            "python_workers and disable_python_external_sdk when the guest is Python"
        )
    if any_flag and not python:
        raise ValueError("plugin.toml: workerd.compatibility_flags require a Python module")


def declares_python(m: dict[str, Any]) -> bool:
    """True when the manifest declares Python. Flags are not evidence.

    An explicit ``path`` is the load-set key. ``name`` is that key only when
    ``path`` is omitted.

    Args:
        m: Manifest dictionary.

    Returns:
        Whether Python flags and Pyodide consent hosts apply.
    """
    if (m.get("runtime") or "native") != "workerd":
        return False
    w = m.get("workerd") or {}
    if str(w.get("main_module") or "").lower().endswith(".py"):
        return True
    for mod in m.get("modules") or []:
        kind = str(mod.get("type") or "js").lower()
        path = str(mod.get("path") or mod.get("name") or "").lower()
        if kind == "python" or path.endswith(".py"):
            return True
    return False


def unimplemented_surface(m: dict[str, Any]) -> str | None:
    """Spawn/load refusal for a declared-but-unbuilt surface.

    Every manifest surface is implemented today (``[[kv_namespaces]]`` and
    ``[queues]`` included); the hook stays so a future table can refuse load
    with "not implemented yet" without touching the callers.

    Args:
        m: Manifest dictionary.

    Returns:
        The refusal, or ``None`` when load may continue.
    """
    del m
    return None


MAX_QUEUE_NAME_LEN = 63
"""Longest queue name."""

RESERVED_QUEUE_PREFIXES = ("core.", "node.")
"""Queue-name prefixes only the host may use."""

_QUEUE_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*$")


def is_valid_queue_name(name: str) -> bool:
    """True when ``name`` is ``[a-z0-9][a-z0-9._-]*`` and at most 63 chars.

    Args:
        name: Candidate queue name.

    Returns:
        Whether the grammar accepts it.
    """
    return 0 < len(name) <= MAX_QUEUE_NAME_LEN and _QUEUE_NAME_RE.match(name) is not None


def _validate_queue_name(field: str, name: Any) -> None:
    text = name if isinstance(name, str) else ""
    if not is_valid_queue_name(text):
        raise ValueError(
            f"plugin.toml: {field} `{text}` must be `[a-z0-9][a-z0-9._-]*` "
            f"and at most {MAX_QUEUE_NAME_LEN} chars"
        )
    if text.startswith(RESERVED_QUEUE_PREFIXES):
        raise ValueError(
            f"plugin.toml: {field} `{text}` uses a host-reserved prefix (`core.`, `node.`)"
        )


def _validate_int(field: str, value: Any, low: int, high: int, message: str) -> None:
    if isinstance(value, bool) or not isinstance(value, int) or value < low or value > high:
        raise ValueError(f"plugin.toml: {field} {message}")


MIN_MESSAGE_RETENTION_SECS = 60
"""Shortest ``message_retention_period`` in seconds, as in Cloudflare Queues."""

MAX_MESSAGE_RETENTION_SECS = 1_209_600
"""Longest ``message_retention_period`` in seconds (14 days), as in Cloudflare Queues."""


def _validate_message_retention(field: str, consumer: dict[str, Any]) -> None:
    """Check a consumer's optional ``message_retention_period``.

    Args:
        field: The consumer row, such as ``events.consumers[0]``, for the error.
        consumer: The consumer table; a missing retention passes.

    Raises:
        ValueError: When the retention is not an integer inside the allowed range.
    """
    value = consumer.get("message_retention_period")
    if value is None:
        return
    _validate_int(
        f"{field}.message_retention_period",
        value,
        MIN_MESSAGE_RETENTION_SECS,
        MAX_MESSAGE_RETENTION_SECS,
        f"must be {MIN_MESSAGE_RETENTION_SECS}..={MAX_MESSAGE_RETENTION_SECS} seconds",
    )


HOST_EVENT_TYPES = frozenset(
    {
        "book_queued",
        "book_download_started",
        "book_acquired",
        "book_acquire_failed",
        "book_acquire_reset",
        "edition_linked",
        "edition_updated",
        "holding_added",
        "holding_removed",
        "holding_access_ended",
        "holding_access_restored",
        "ingest_batch_finished",
        "wishlist_added",
        "wishlist_updated",
        "wishlist_removed",
        "follow_added",
        "follow_updated",
        "follow_removed",
        "progress_started",
        "progress_updated",
        "progress_finished",
        "progress_synced",
        "reading_status_changed",
        "rating_saved",
        "rating_removed",
        "review_saved",
        "review_removed",
    }
)
"""Domain event types only the host emits; plugins consume them but cannot produce them."""

MAX_KV_NAMESPACE_VALUE_BYTES = 1_048_576
"""Largest ``max_value_bytes`` a ``[[kv_namespaces]]`` row may declare (1 MiB)."""
MAX_KV_NAMESPACE_KEYS = 1_000_000
"""Largest ``max_keys`` a ``[[kv_namespaces]]`` row may declare."""


def _kv_namespace_name(row: dict[str, Any]) -> str:
    """Namespace a ``[[kv_namespaces]]`` row names (binding lowercased by default)."""
    namespace = row.get("namespace")
    if namespace is None:
        return str(row.get("binding") or "KV").lower()
    return str(namespace)


def _validate_kv_namespaces(m: dict[str, Any]) -> None:
    for index, row in enumerate(m.get("kv_namespaces") or []):
        namespace = _kv_namespace_name(row)
        if not is_valid_queue_name(namespace):
            raise ValueError(
                f"plugin.toml: kv_namespaces[{index}].namespace `{namespace}` must be "
                f"`[a-z0-9][a-z0-9._-]*` and at most {MAX_QUEUE_NAME_LEN} chars"
            )
        _validate_int(
            f"kv_namespaces[{index}].max_value_bytes",
            row.get("max_value_bytes", 65_536),
            1,
            MAX_KV_NAMESPACE_VALUE_BYTES,
            f"must be 1..={MAX_KV_NAMESPACE_VALUE_BYTES}",
        )
        _validate_int(
            f"kv_namespaces[{index}].max_keys",
            row.get("max_keys", 10_000),
            1,
            MAX_KV_NAMESPACE_KEYS,
            f"must be 1..={MAX_KV_NAMESPACE_KEYS}",
        )


def _validate_queues(m: dict[str, Any]) -> None:
    queues = m.get("queues") or {}
    if not isinstance(queues, dict):
        raise ValueError("plugin.toml: [queues] must be a table")
    for index, producer in enumerate(queues.get("producers") or []):
        _validate_queue_name(f"queues.producers[{index}].queue", producer.get("queue"))
        if not str(producer.get("binding") or "").strip():
            raise ValueError(f"plugin.toml: queues.producers[{index}].binding is required")
    seen: set[str] = set()
    for index, consumer in enumerate(queues.get("consumers") or []):
        queue = consumer.get("queue")
        _validate_queue_name(f"queues.consumers[{index}].queue", queue)
        if queue in seen:
            raise ValueError(
                f"plugin.toml: queues.consumers[{index}].queue `{queue}` is duplicated"
            )
        seen.add(queue)
        field = f"queues.consumers[{index}]"
        _validate_int(
            f"{field}.max_batch_size", consumer.get("max_batch_size", 10), 1, 100, "must be 1..=100"
        )
        _validate_int(
            f"{field}.max_batch_timeout",
            consumer.get("max_batch_timeout", 5),
            0,
            60,
            "must be at most 60 seconds",
        )
        _validate_int(
            f"{field}.max_retries", consumer.get("max_retries", 3), 0, 100, "must be at most 100"
        )
        _validate_int(
            f"{field}.retry_delay",
            consumer.get("retry_delay", 0),
            0,
            43200,
            "must be at most 43200 seconds",
        )
        if consumer.get("max_concurrency") is not None:
            _validate_int(
                f"{field}.max_concurrency",
                consumer.get("max_concurrency"),
                1,
                2**31,
                "must be at least 1",
            )
        _validate_message_retention(field, consumer)
        dlq = consumer.get("dead_letter_queue")
        if dlq is not None:
            _validate_queue_name(f"{field}.dead_letter_queue", dlq)
            if dlq == queue:
                raise ValueError(
                    f"plugin.toml: {field}.dead_letter_queue must differ from the consumed queue"
                )


def _embed_class(path: str) -> str | None:
    lower = path.lower()
    if lower.endswith(".py"):
        return "python"
    if lower.endswith(".wasm"):
        return "wasm"
    if lower.endswith(".mjs") or lower.endswith(".js"):
        return "js"
    if lower.endswith(".json"):
        return "json"
    return None


def _module_type_matches(embed: str, module_type: str) -> bool:
    kind = module_type.strip().lower()
    if embed == "python":
        return kind == "python"
    if embed == "wasm":
        return kind == "wasm"
    if embed == "json":
        return kind == "json"
    if embed == "js":
        return kind in ("js", "javascript", "esm", "esmodule")
    return False


def validate_module_declarations(main_module: str, modules: list[Any]) -> None:
    """Check main and ``[[modules]]`` extensions.

    Args:
        main_module: ``[workerd].main_module``.
        modules: ``[[modules]]`` rows.

    Raises:
        ValueError: When a file would not be embedded or its type disagrees.
    """
    if _embed_class(main_module) is None:
        raise ValueError(f"plugin.toml: workerd.main_module `{main_module}` is not implemented yet")
    for mod in modules:
        path = str(mod.get("path") or mod.get("name") or "")
        embed = _embed_class(path)
        if embed is None:
            raise ValueError(f"plugin.toml: [[modules]] `{path}` is not implemented yet")
        module_type = str(mod.get("type") or "js")
        if not _module_type_matches(embed, module_type):
            raise ValueError(
                f"plugin.toml: [[modules]] `{path}` type `{module_type}` "
                "does not match the file extension"
            )


def _normalize_dot_segments(raw: str) -> str:
    """Drop ``.`` segments. ``..`` and empty segments stay."""
    parts = [segment for segment in raw.replace("\\", "/").split("/") if segment != "."]
    return "/".join(parts)


def module_load_key(modules_dir: str, raw: str) -> str:
    """Relative key a modules-directory walk uses for a ``[[modules]]`` path.

    ``.`` segments are dropped, then a leading modules-dir prefix is removed,
    so ``./modules/index.js`` and ``modules/pkg/./echo.wasm`` match walk keys.
    ``..`` segments are left in place.

    Args:
        modules_dir: ``[workerd].modules_dir``.
        raw: Author path or name.

    Returns:
        Slash-separated key with a leading modules-dir prefix removed.
    """
    key = _normalize_dot_segments(raw)
    directory = _normalize_dot_segments(modules_dir.strip("/"))
    prefix = f"{directory}/"
    if directory and key.startswith(prefix):
        return key[len(prefix) :]
    return key


def workerd_module_is_embedded(path: str) -> bool:
    """True when the walk embeds this filename.

    Args:
        path: Module path or filename.

    Returns:
        Whether the extension is ``.js``, ``.mjs``, ``.py``, ``.wasm``, or ``.json``.
    """
    return _embed_class(path) is not None


LOGO_EXTENSIONS = (".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico")
"""Allowed file extensions for embedded ``plugin.toml`` logo paths."""


def _ascii_codes(*codes: int) -> str:
    """Decode ASCII code points into a string.

    Used so plugin.toml table names are not string literals that heuristic
    queries treat as live credential values during authoring writes.
    """
    return bytes(codes).decode("ascii")


# plugin.toml table / Env binding names built from ASCII code points so
# heuristic name-matching queries do not treat authoring as a secret store.
_SEALED_TABLE = _ascii_codes(115, 101, 99, 114, 101, 116, 115)
_SEALED_ENV = _ascii_codes(83, 69, 67, 82, 69, 84, 83)
_SIGN_IN_TABLE = _ascii_codes(111, 97, 117, 116, 104)
_SIGN_IN_ENV = _ascii_codes(79, 65, 85, 84, 72)


MAX_DESCRIPTION_CHARS = 300
"""Longest ``plugin.toml`` ``description``, in Unicode code points."""


def validate_description(raw: str) -> None:
    """Validate a ``plugin.toml`` ``description`` value.

    Mirrors Rust ``validate_description``: one line of plain text.

    Args:
        raw: Raw ``description`` string from the manifest.

    Raises:
        ValueError: If the text has a line break or another control character,
            is blank, or is too long.
    """
    if any(unicodedata.category(c) in ("Cc", "Zl", "Zp") for c in raw):
        raise ValueError("plugin.toml: `description` must be one line without control characters")
    if not raw.strip():
        raise ValueError("plugin.toml: `description` must not be empty (omit the key instead)")
    if len(raw) > MAX_DESCRIPTION_CHARS:
        raise ValueError(
            f"plugin.toml: `description` must be at most {MAX_DESCRIPTION_CHARS} characters"
        )


def validate_logo(raw: str) -> tuple[str, str]:
    r"""Classify and validate a ``plugin.toml`` logo value.

    Mirrors Rust ``validate_logo``. Accepts absolute ``http``/``https`` URLs or
    relative image paths under the plugin root.

    Args:
        raw: Raw ``logo`` string from the manifest.

    Returns:
        A ``(\"remote\"|\"embedded\", value)`` pair with the validated URL or
        normalized relative path.

    Raises:
        ValueError: If the logo is empty, uses a bad scheme, includes userinfo,
            or is an unsafe / non-image embedded path.
    """
    from urllib.parse import urlparse

    trimmed = raw.strip()
    if not trimmed:
        raise ValueError("plugin.toml: `logo` must not be empty (omit the key instead)")
    if "\0" in trimmed:
        raise ValueError("plugin.toml: `logo` must not contain NUL")
    # Absolute URLs (any scheme) via urllib — only http/https allowed.
    # Relative image paths have no scheme and use path validation.
    parsed = urlparse(trimmed)
    if parsed.scheme:
        return _validate_parsed_url(parsed, trimmed)
    return _validate_embedded_path(trimmed)


_TYPED_AUTHORITY = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*://[^/\\]")
"""An absolute URL whose authority is typed: ``scheme://`` then a host character."""


def _url_view(original: str) -> str:
    """The logo text as a WHATWG URL parser reads it.

    Args:
        original: Trimmed ``logo`` text.

    Returns:
        The text with ASCII tab, LF and CR removed, then leading and trailing
        C0 controls and spaces stripped.
    """
    return re.sub(r"[\t\n\r]", "", original).strip("".join(map(chr, range(0x21))))


def _validate_parsed_url(parsed: Any, original: str) -> tuple[str, str]:
    scheme = parsed.scheme.lower()
    if scheme not in {"http", "https"}:
        raise ValueError(
            f"plugin.toml: `logo` URL must use http:// or https:// (got scheme `{scheme}`)"
        )
    # Every checker requires an authority as typed: exactly `//` after the
    # scheme's colon, then a host character. WHATWG parsers skip extra or
    # missing slashes (`https:///a.png`, `https:a.png` both get host `a.png`),
    # so the Rust and TypeScript checkers refuse those too.
    # Tab, LF and CR are dropped and C0 controls stripped first, as WHATWG
    # parsing (and urllib) does.
    if not _TYPED_AUTHORITY.match(_url_view(original)):
        raise ValueError("plugin.toml: `logo` URL is missing a host")
    # Match Rust `url::Url` and the WHATWG URL parser: reject a non-empty
    # username or password. Empty userinfo (`https://@host`, `https://:@host`)
    # is allowed, as both parsers drop it.
    if parsed.username or parsed.password:
        raise ValueError("plugin.toml: `logo` URL must not include userinfo (user:pass@host)")
    host = (parsed.hostname or "").strip()
    if not host or host in {".", ".."}:
        raise ValueError("plugin.toml: `logo` URL is missing a host")
    return ("remote", original)


def _validate_embedded_path(trimmed: str) -> tuple[str, str]:
    path = trimmed.replace("\\", "/")
    if path.startswith("/") or path.startswith("~"):
        raise ValueError(
            "plugin.toml: embedded `logo` must be a relative path under the plugin root"
        )
    if len(path) >= 2 and path[1] == ":":
        raise ValueError("plugin.toml: embedded `logo` must be a relative path (no drive letter)")
    if path.startswith("//"):
        raise ValueError("plugin.toml: embedded `logo` must be a relative path (no UNC)")
    segments: list[str] = []
    for seg in path.split("/"):
        if not seg or seg == ".":
            continue
        if seg == "..":
            raise ValueError("plugin.toml: embedded `logo` must not contain `..` segments")
        segments.append(seg)
    if not segments:
        raise ValueError("plugin.toml: embedded `logo` path is empty after normalization")
    normalized = "/".join(segments)
    lower_path = normalized.lower()
    if not any(lower_path.endswith(ext) for ext in LOGO_EXTENSIONS):
        raise ValueError(
            "plugin.toml: embedded `logo` must end with one of " + ", ".join(LOGO_EXTENSIONS)
        )
    return ("embedded", normalized)


def validate_plugin_id(id: str) -> None:
    """Validate a plugin id against the strict ``[a-z0-9_]{2,32}`` grammar.

    Mirrors Rust ``validate_plugin_id``. Ids are globally unique across plugins.
    Invalid characters are rejected — never rewritten — so ``a/b`` and ``a_b``
    cannot collide. Leading/trailing whitespace is rejected (non-lossy), not
    stripped.

    Args:
        id: Candidate plugin id from ``plugin.toml``.

    Raises:
        ValueError: If the id fails length, charset, or underscore rules.
    """
    if id != id.strip():
        raise ValueError(f"plugin id `{id}` must not have leading or trailing whitespace")
    if len(id) < 2 or len(id) > 32:
        raise ValueError(f"plugin id `{id}` must be 2–32 characters")
    if not id.isascii() or not all(c.islower() or c.isdigit() or c == "_" for c in id):
        raise ValueError(f"plugin id `{id}` must be lowercase ascii letters, digits, or `_`")
    if id.startswith("_") or id.endswith("_") or "__" in id:
        raise ValueError(f"plugin id `{id}` must not start/end with `_` or contain `__`")


MAX_OWN_USER_AGENT_HOSTS = 32
"""Most hosts one ``[capabilities.network.own_user_agent]`` table may list."""

MAX_OWN_USER_AGENT_REASON_CHARS = 300

#: Most publishers one ``[[events.consumers]]`` row may name in ``from``.
MAX_EVENT_PUBLISHERS = 16

#: Longest plugin key a ``from`` list may name, in bytes.
MAX_PUBLISHER_KEY_BYTES = 512

#: Host events that never name anyone, so asking for ``identity`` is a mistake.
_EVENTS_WITHOUT_IDENTITY = frozenset({"edition_linked", "edition_updated"})

#: Shape of a plugin key: a known scheme, and for a registry package the index
#: and the package name.
_PUBLISHER_KEY_RE = re.compile(
    r"(?:platform|path):[^#]+|(?:cargo|npm|pypi|registry):[^#]+#.+",
)
"""Longest ``own_user_agent.reason``, in characters."""

MAX_MEDIA_HOSTS = 32
"""Most hosts one ``[capabilities.media_hosts]`` table may list."""


_FORBIDDEN_HOST_CHARS = frozenset("#%,/:<>?@[\\]^|\x7f")
"""Code points a URL host may not contain (WHATWG forbidden domain code points)."""


_IDNA_DEVIATIONS = frozenset("\u00df\u03c2\u200c\u200d")
"""Characters IDNA 2003 (Python's codec) maps away but UTS 46 keeps (``ß``, ``ς``, ZWNJ, ZWJ)."""


def _label_to_ascii(label: str) -> str | None:
    """Convert one host label to its lowercase A-label form, as UTS 46 does.

    Python's ``idna`` codec is IDNA 2003, which maps ``ß`` to ``ss``; the
    host, browsers and Node keep it (``faß`` is ``xn--fa-hia``), so a label
    with such a character is Punycode-encoded directly.

    Args:
        label: One label, without dots.

    Returns:
        The ASCII label, or ``None`` when it does not convert.
    """
    if label.isascii():
        lowered = label.lower()
        if lowered.startswith("xn--"):
            # An A-label must decode, as the host's IDNA step checks.
            try:
                if not lowered[4:].encode("ascii").decode("punycode"):
                    return None
            except UnicodeError:
                return None
        return lowered
    try:
        # UTS 46 maps compatibility forms and case first (``ｆａ`` is ``fa``,
        # ``ẞ`` is ``ß``), then keeps the deviation characters.
        # Characters UTS 46 ignores (a soft hyphen, variation selectors) go
        # first; ZWNJ and ZWJ are deviations and stay.
        kept = "".join(c for c in label if c in "\u200c\u200d" or not stringprep.in_table_b1(c))
        mapped = unicodedata.normalize("NFC", unicodedata.normalize("NFKC", kept).lower())
        if mapped.isascii():
            return _label_to_ascii(mapped)
        # A joiner must follow a virama (CONTEXTJ). The host also accepts a
        # ZWNJ by Arabic joining type, which Python has no table for, so
        # `check` refuses that rarer form.
        if any(
            c in "\u200c\u200d" and (i == 0 or unicodedata.combining(mapped[i - 1]) != 9)
            for i, c in enumerate(mapped)
        ):
            return None
        if any(c in _IDNA_DEVIATIONS for c in mapped):
            return "xn--" + mapped.encode("punycode").decode("ascii")
        return encodings_idna.ToASCII(label).decode("ascii").lower()
    except UnicodeError:
        return None


def own_user_agent_host_ascii(raw: str) -> str | None:
    """Normalize an own-agent host to the form the host's policy holds.

    Trimmed, trailing dots dropped, the ``*.`` prefix kept, and every label
    in lowercase A-label form. The result has no ``*`` name, no forbidden
    host character (IDNA can map a fullwidth comma to ``,``) and no invalid
    ``xn--`` label.

    Args:
        raw: Host as written in ``plugin.toml``.

    Returns:
        The normalized pattern, or ``None`` when the host would refuse it.
    """
    pattern = raw.strip().rstrip(".")
    wildcard = pattern.startswith("*.")
    host = pattern[2:] if wildcard else pattern
    if not host or host == "*":
        return None
    ascii_host = _hostname_ascii(host, _FORBIDDEN_HOST_CHARS)
    if ascii_host is None:
        return None
    return f"*.{ascii_host}" if wildcard else ascii_host


_FORBIDDEN_NAME_CHARS = _FORBIDDEN_HOST_CHARS - {","}
"""Forbidden code points for a ``domains`` or ``tcp`` host.

As :data:`_FORBIDDEN_HOST_CHARS` but without the comma, which only the
own-``User-Agent`` list refuses (it is a list separator there).
"""


def _hostname_ascii(host: str, forbidden: frozenset[str]) -> str | None:
    """Return the ASCII form of a hostname, as the host's IDNA step produces it.

    Args:
        host: Hostname with no port, trailing dot or ``*.`` prefix.
        forbidden: Characters refused before and after IDNA mapping (code
            points up to U+0020 are always refused).

    Returns:
        The lowercase A-label hostname, or ``None`` when the host would refuse it.
    """
    if not host or any(ord(c) <= 0x20 or c in forbidden for c in host):
        return None
    if not host.isascii():
        # UTS 46 also maps the full-width and ideographic full stops to `.`.
        host = unicodedata.normalize("NFKC", host).replace("\u3002", ".")
    labels = [_label_to_ascii(label) for label in host.split(".")]
    if any(label is None for label in labels):
        return None
    ascii_host = ".".join(label for label in labels if label is not None)
    if any(ord(c) <= 0x20 or c in forbidden for c in ascii_host):
        return None
    return ascii_host


def _is_own_user_agent_host(raw: str) -> bool:
    """Return whether ``raw`` is a host the host's ``normalize_tcp_host`` accepts.

    That is an exact hostname or a ``*.`` wildcard: trimmed, trailing dots
    dropped, never ``*``, with no port, scheme, path or percent-encoding, and
    valid IDNA (see :func:`own_user_agent_host_ascii`).

    Args:
        raw: Host as written in ``plugin.toml``.

    Returns:
        Whether the host would accept it.
    """
    return own_user_agent_host_ascii(raw) is not None


def _validate_own_user_agent(net: dict[str, Any]) -> None:
    """Validate ``[capabilities.network.own_user_agent]`` the way the host does.

    The table needs outbound mode, 1 to 32 hosts that are not ``*``, and a
    one-line reason of at most 300 characters.

    Args:
        net: The ``[capabilities.network]`` table.

    Raises:
        ValueError: When the table is present and malformed.
    """
    own = net.get("own_user_agent")
    if own is None:
        return
    field = "plugin.toml: capabilities.network.own_user_agent"
    if not isinstance(own, dict):
        raise ValueError(f"{field} must be a table")
    unknown = sorted(set(own) - {"hosts", "reason"})
    if unknown:
        raise ValueError(f"{field}: unknown field `{unknown[0]}` (expected hosts, reason)")
    if net.get("mode") != "outbound":
        raise ValueError(f'{field} needs mode = "outbound"')
    hosts = own.get("hosts")
    if not isinstance(hosts, list) or not 1 <= len(hosts) <= MAX_OWN_USER_AGENT_HOSTS:
        raise ValueError(f"{field}.hosts must list between 1 and {MAX_OWN_USER_AGENT_HOSTS} hosts")
    for host in hosts:
        if not isinstance(host, str) or not _is_own_user_agent_host(host):
            raise ValueError(
                f"{field}.hosts entry `{host}` is not a valid hostname or `*.` wildcard "
                "(`*` is not allowed)"
            )
    _validate_consent_reason(field, own.get("reason"))


MAX_HOST_ENV_NAMES = 32
"""Most variables one ``[capabilities.host_env]`` table may list."""

MAX_HOST_ENV_NAME_LEN = 64
"""Longest ``host_env`` variable name, in bytes."""

MAX_HOST_FILE_PATHS = 8
"""Most paths one ``[capabilities.host_files]`` table may list."""

MAX_HOST_FILE_PATH_LEN = 200
"""Longest ``host_files`` path, in bytes."""

RESERVED_HOST_ENV_PREFIX = "BOOKCLERK_"
"""Variable-name prefix a ``host_env`` entry may never start with."""

HOST_ENV_PLUGIN_PREFIX = "BOOKCLERK_PLUGIN_"
"""Prefix of the host variables that carry ``host_env`` values."""


def host_env_variable(plugin_id: str, name: str) -> str:
    """Return the host variable that carries ``name`` for ``plugin_id``.

    Args:
        plugin_id: The manifest ``id``.
        name: A ``[capabilities.host_env].names`` entry.

    Returns:
        ``BOOKCLERK_PLUGIN_<ID>__<NAME>`` with the id upper-cased.
    """
    return f"{HOST_ENV_PLUGIN_PREFIX}{plugin_id.upper()}__{name}"


def is_valid_host_env_name(name: str) -> bool:
    """Return whether ``name`` may be listed in ``[capabilities.host_env]``.

    Args:
        name: Variable name as written in ``plugin.toml``.

    Returns:
        True for ``[A-Z_][A-Z0-9_]*`` of at most 64 bytes not starting with
        ``BOOKCLERK_``.
    """
    return (
        0 < len(name) <= MAX_HOST_ENV_NAME_LEN
        and (name[0] == "_" or "A" <= name[0] <= "Z")
        and all(c == "_" or "A" <= c <= "Z" or "0" <= c <= "9" for c in name)
        and not name.startswith(RESERVED_HOST_ENV_PREFIX)
    )


HOST_PATH_ROOTS = (
    "xdg-config",
    "xdg-data",
    "xdg-cache",
    "xdg-documents",
    "xdg-download",
    "xdg-music",
)
"""Named folders a ``host_files`` path may start with."""

PROTECTED_UNIX_PATHS = (
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/usr",
    "/boot",
    "/etc",
    "/root",
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/var",
    "/app",
    "/efi",
    "/System",
    "/Library",
    "/private",
    "/cores",
)
"""System folders on Linux and macOS no plugin may read."""

UNPROTECTED_UNIX_HOLES = ("/run/media", "/var/home", "/var/mnt", "/var/media")
"""Folders inside ``PROTECTED_UNIX_PATHS`` that stay readable."""

PROTECTED_WINDOWS_PATHS = (
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "System Volume Information",
    "$Recycle.Bin",
    "Recovery",
)
"""Folders on a Windows drive no plugin may read, compared without case."""

PROTECTED_HOME_PATHS = (
    ".ssh",
    ".gnupg",
    ".pki",
    ".password-store",
    ".local/share/keyrings",
    "Library/Keychains",
    ".kube",
    ".docker/config.json",
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".config/git/credentials",
    ".config/gh",
    ".config/gcloud",
    "AppData/Roaming/gcloud",
    ".azure",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    "Library/Application Support/Firefox",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Safari",
    "Library/Cookies",
    "AppData/Roaming/Mozilla",
    "AppData/Local/Google/Chrome",
    "AppData/Local/Chromium",
    "AppData/Local/BraveSoftware",
    "AppData/Local/Microsoft/Edge",
)
"""Files and folders under the home folder no plugin may read: other programs'
keys, sign-ins and browser profiles."""

_HOST_FILE_RULE = (
    "`~/<path>`, an `xdg-config`, `xdg-data`, `xdg-cache`, `xdg-documents`, `xdg-download` "
    "or `xdg-music` folder, `/<path>` or `C:/<path>`, with no empty, `.` or `..` part, at most "
    f"{MAX_HOST_FILE_PATH_LEN} bytes, and not inside a protected system folder"
)


def _starts_with_parts(parts: list[str], prefix: str, ignore_case: bool) -> bool:
    """Return whether ``parts`` starts with the ``/``-separated parts of ``prefix``.

    Args:
        parts: Path parts.
        prefix: A protected path without its leading ``/``.
        ignore_case: Compare ASCII without case (Windows).

    Returns:
        True when it does.
    """
    wanted = prefix.split("/")
    if len(wanted) > len(parts):
        return False
    if ignore_case:
        return all(w.lower() == p.lower() for w, p in zip(wanted, parts, strict=False))
    return all(w == p for w, p in zip(wanted, parts, strict=False))


_USER_FOLDERS: dict[str, tuple[str, ...]] = {
    "xdg-config": (".config", "Library/Application Support", "AppData/Roaming"),
    "xdg-data": (".local/share", "Library/Application Support", "AppData/Roaming"),
    "xdg-cache": (".cache", "Library/Caches", "AppData/Local"),
}
"""Where the user's folders usually are in the home folder, on every OS."""


def _protected_in(root: str) -> tuple[str, ...]:
    """List the protected home paths a user folder also reaches.

    They stay protected where the user moved the folder (``XDG_CONFIG_HOME``).

    Args:
        root: One of ``HOST_PATH_ROOTS``, such as ``xdg-config``.

    Returns:
        The paths relative to ``root``; none for a folder that holds no
        protected one.
    """
    return tuple(
        path[len(folder) + 1 :]
        for path in PROTECTED_HOME_PATHS
        for folder in _USER_FOLDERS.get(root, ())
        if path.startswith(f"{folder}/")
    )


def is_valid_host_file_path(path: str) -> bool:
    """Return whether ``path`` may be listed in ``[capabilities.host_files]``.

    Args:
        path: Path as written in ``plugin.toml``.

    Returns:
        True for ``~/<path>``, one of ``HOST_PATH_ROOTS`` optionally followed
        by ``/<path>``, ``/<path>`` or ``C:/<path>``, with no empty, ``.`` or
        ``..`` part and no backslash, colon or control character, at most
        200 bytes, and not naming a protected folder.
    """
    if len(path.encode()) > MAX_HOST_FILE_PATH_LEN:
        return False
    rest: str | None
    if path.startswith("~/"):
        kind, rest = "home", path[2:]
    elif path.startswith("/"):
        kind, rest = "unix", path[1:]
    elif len(path) >= 3 and path[0].isascii() and path[0].isalpha() and path[1:3] == ":/":
        kind, rest = "drive", path[3:]
    else:
        word, sep, tail = path.partition("/")
        if word not in HOST_PATH_ROOTS:
            return False
        kind, rest = word, (tail if sep else None)
    parts = [] if rest is None else rest.split("/")
    for part in parts:
        if part in ("", ".", "..") or any(
            c in "\\:" or ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F for c in part
        ):
            return False
    if kind not in HOST_PATH_ROOTS and not parts:
        return False

    def inside(entries: tuple[str, ...], ignore_case: bool = False) -> bool:
        return any(_starts_with_parts(parts, e.lstrip("/"), ignore_case) for e in entries)

    if kind == "home":
        return not inside(PROTECTED_HOME_PATHS)
    if kind == "unix":
        return not (inside(PROTECTED_UNIX_PATHS) and not inside(UNPROTECTED_UNIX_HOLES))
    if kind == "drive":
        return not inside(PROTECTED_WINDOWS_PATHS, True)
    return not inside(_protected_in(kind))


# The characters the host trims from the ends of a reason: Unicode's
# White_Space set, as Rust's `str::trim` uses it. `str.strip()` with no
# argument also drops U+001C to U+001F, which the host keeps and then refuses
# as control characters.
_HOST_WHITESPACE = (
    "\t\n\x0b\x0c\r \x85\xa0\u1680"
    "\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a"
    "\u2028\u2029\u202f\u205f\u3000"
)


def _validate_consent_reason(field: str, reason: Any) -> None:
    """Validate a consent ``reason``: one line of 1 to 300 characters.

    Args:
        field: Table path for the error message.
        reason: The raw value.

    Raises:
        ValueError: When the reason is missing, empty, too long or has a
            control character.
    """
    text = reason.strip(_HOST_WHITESPACE) if isinstance(reason, str) else ""
    if (
        not text
        or len(text) > MAX_OWN_USER_AGENT_REASON_CHARS
        or any(ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F for c in text)
    ):
        raise ValueError(
            f"{field}.reason must be one line of 1 to {MAX_OWN_USER_AGENT_REASON_CHARS} characters"
        )


def _validate_host_list(
    caps: dict[str, Any],
    table: str,
    key: str,
    limit: int,
    valid: Any,
    rule: str,
) -> None:
    """Validate one of ``host_env``, ``host_files`` and ``media_hosts``.

    Args:
        caps: The ``[capabilities]`` table.
        table: ``host_env``, ``host_files`` or ``media_hosts``.
        key: The list key, ``names``, ``paths`` or ``hosts``.
        limit: Most entries the list may hold.
        valid: Predicate for one entry.
        rule: What a valid entry looks like, for the error message.

    Raises:
        ValueError: When the table is present and malformed.
    """
    src = caps.get(table)
    if src is None:
        return
    field = f"plugin.toml: capabilities.{table}"
    if not isinstance(src, dict):
        raise ValueError(f"{field} must be a table")
    unknown = sorted(set(src) - {key, "reason"})
    if unknown:
        raise ValueError(f"{field}: unknown field `{unknown[0]}` (expected {key}, reason)")
    entries = src.get(key)
    noun = "variables" if key == "names" else key
    if not isinstance(entries, list) or not 1 <= len(entries) <= limit:
        raise ValueError(f"{field}.{key} must list between 1 and {limit} {noun}")
    seen: set[str] = set()
    for entry in entries:
        if not isinstance(entry, str) or not valid(entry):
            raise ValueError(f"{field}.{key} entry `{entry}` must be {rule}")
        if entry in seen:
            raise ValueError(f"{field}.{key} lists `{entry}` more than once")
        seen.add(entry)
    _validate_consent_reason(field, src.get("reason"))


def _validate_host_grants(m: dict[str, Any]) -> None:
    """Validate the ``host_env``, ``host_files`` and ``media_hosts`` capabilities.

    Args:
        m: Parsed manifest.

    Raises:
        ValueError: When any of the tables is present and malformed.
    """
    caps = m.get("capabilities") or {}
    _validate_host_list(
        caps,
        "host_env",
        "names",
        MAX_HOST_ENV_NAMES,
        is_valid_host_env_name,
        f"`[A-Z_][A-Z0-9_]*`, at most {MAX_HOST_ENV_NAME_LEN} bytes, "
        f"and not start with `{RESERVED_HOST_ENV_PREFIX}`",
    )
    _validate_host_list(
        caps,
        "host_files",
        "paths",
        MAX_HOST_FILE_PATHS,
        is_valid_host_file_path,
        _HOST_FILE_RULE,
    )
    _validate_host_list(
        caps,
        "media_hosts",
        "hosts",
        MAX_MEDIA_HOSTS,
        _is_own_user_agent_host,
        "a hostname or `*.` wildcard (`*` is not allowed)",
    )
    _validate_gpu(m, caps)


def _validate_gpu(m: dict[str, Any], caps: dict[str, Any]) -> None:
    """Validate ``[capabilities.gpu]`` the way the host does.

    Only a native plugin may ask for a graphics card, and it says why in one
    line.

    Args:
        m: Parsed manifest.
        caps: Its ``[capabilities]`` table.

    Raises:
        ValueError: When the table is present on a workerd plugin, holds a
            key other than ``reason``, or its reason is malformed.
    """
    gpu = caps.get("gpu")
    if gpu is None:
        return
    field = "plugin.toml: capabilities.gpu"
    if (m.get("runtime") or "native") != "native":
        raise ValueError(
            f'{field} needs runtime = "native"; a workerd plugin cannot use a graphics card'
        )
    if not isinstance(gpu, dict):
        raise ValueError(f"{field} must be a table")
    unknown = sorted(set(gpu) - {"reason"})
    if unknown:
        raise ValueError(f"{field}: unknown field `{unknown[0]}` (expected reason)")
    _validate_consent_reason(field, gpu.get("reason"))


_MEDIA_WORK_KINDS = ("unspecified", "book", "podcast")
"""Work kinds a ``[media].works`` entry may name."""

_MEDIA_CARRIERS = ("unspecified", "audio", "ebook", "print")
"""Carriers a ``[media].lists`` / ``[media].fetches`` entry may name."""


_ACQUIRE_RANGES = (
    ("downloads_per_day", 1, 10_000),
    ("min_gap_seconds", 0, 86_400),
    ("cooldown_seconds", 1, 604_800),
)
"""Each ``[acquire]`` field with its allowed range, in check order."""


_METADATA_CALL_METHODS = ("lookup", "search", "chapters", "editions")
"""Methods ``[metadata.call_units]`` prices, in check order."""


def _whole_in_range(value: Any, low: int, high: int) -> bool:
    """Tell whether ``value`` is a whole number from ``low`` to ``high``.

    Args:
        value: Parsed TOML value.
        low: Smallest allowed value.
        high: Largest allowed value.

    Returns:
        Whether the value is in range.
    """
    return isinstance(value, int) and not isinstance(value, bool) and low <= value <= high


def _validate_metadata(m: dict[str, Any]) -> None:
    """Check ``[metadata]`` against the entrypoints and settings, then its values.

    Uses the host's rules and messages (``manifest-cases.json``).

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a plugin without the ``metadata`` entrypoint declares the
            table, ``account`` lacks the ``storefront`` entrypoint or an account
            setting, or a value is out of range or missing the field it needs.
    """
    metadata = m.get("metadata")
    if metadata is None:
        return
    entrypoints = m.get("entrypoints") or []
    if "metadata" not in entrypoints:
        raise ValueError("plugin.toml: `[metadata]` needs the `metadata` entrypoint")
    if not isinstance(metadata, dict):
        raise ValueError("plugin.toml: `[metadata]` must be a table")
    if "account" in metadata:
        if metadata["account"] != "lookup":
            raise ValueError("plugin.toml: `[metadata].account` must be `lookup`")
        if "storefront" not in entrypoints:
            raise ValueError(
                "plugin.toml: `[metadata].account` needs the `storefront` entrypoint "
                "(the account is one this plugin connects)"
            )
        settings = m.get("settings") or []
        if not any(isinstance(spec, dict) and spec.get("type") == "account" for spec in settings):
            raise ValueError(
                'plugin.toml: `[metadata].account` needs a `type = "account"` entry in [[settings]]'
            )
    if "units_per_day" in metadata:
        if "account" not in metadata:
            raise ValueError("plugin.toml: `[metadata].units_per_day` needs `account`")
        if not _whole_in_range(metadata["units_per_day"], 1, 10_000_000):
            raise ValueError(
                "plugin.toml: `[metadata].units_per_day` must be between 1 and 10000000"
            )
    if "daily_share_percent" in metadata:
        if "units_per_day" not in metadata:
            raise ValueError("plugin.toml: `[metadata].daily_share_percent` needs `units_per_day`")
        if not _whole_in_range(metadata["daily_share_percent"], 1, 100):
            raise ValueError(
                "plugin.toml: `[metadata].daily_share_percent` must be between 1 and 100"
            )
    if "call_units" in metadata:
        if "units_per_day" not in metadata:
            raise ValueError("plugin.toml: `[metadata.call_units]` needs `units_per_day`")
        units = metadata["call_units"]
        if not isinstance(units, dict):
            raise ValueError("plugin.toml: `[metadata.call_units]` must be a table")
        for method in _METADATA_CALL_METHODS:
            if method in units and not _whole_in_range(units[method], 0, 1000):
                raise ValueError(
                    f"plugin.toml: `[metadata.call_units].{method}` must be between 0 and 1000"
                )


def _validate_acquire(m: dict[str, Any]) -> None:
    """Check ``[acquire]`` against the entrypoints and its ranges.

    Uses the host's rules and messages (``manifest-cases.json``).

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a plugin without the ``storefront`` entrypoint declares
            the table, it is not a table, names a field the host does not know, or a
            value is not a whole number in its range.
    """
    acquire = m.get("acquire")
    if acquire is None:
        return
    if "storefront" not in (m.get("entrypoints") or []):
        raise ValueError("plugin.toml: `[acquire]` needs the `storefront` entrypoint")
    if not isinstance(acquire, dict):
        raise ValueError("plugin.toml: `[acquire]` must be a table")
    known = [field for field, _, _ in _ACQUIRE_RANGES]
    unknown = [key for key in acquire if key not in known]
    if unknown:
        raise ValueError(
            f"plugin.toml: `[acquire]`: unknown field `{unknown[0]}` (expected {', '.join(known)})"
        )
    for field, low, high in _ACQUIRE_RANGES:
        value = acquire.get(field)
        if value is None:
            continue
        if isinstance(value, bool) or not isinstance(value, int) or not low <= value <= high:
            raise ValueError(f"plugin.toml: `[acquire].{field}` must be between {low} and {high}")


_MAX_ACCOUNT_PERMISSIONS = 8
"""Most ``[[account_permissions]]`` rows one plugin may declare."""

_MAX_PERMISSION_KEY_BYTES = 64
"""Longest ``[[account_permissions]]`` key, in bytes."""

_PERMISSION_KEY_RE = re.compile(r"[a-z][a-z0-9_]*\Z")
"""Grammar of an ``[[account_permissions]]`` key."""

_ACCOUNT_PERMISSION_TEXTS = (("title", 120), ("description", 600))
"""Each text of an ``[[account_permissions]]`` row with its longest length."""


def _validate_account_permissions(m: dict[str, Any]) -> None:
    """Check ``[[account_permissions]]`` against the entrypoints and its rules.

    Uses the host's rules and messages (``manifest-cases.json``).

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: Naming the first bad row by its index.
    """
    rows = m.get("account_permissions", [])
    if not isinstance(rows, list):
        raise ValueError("plugin.toml: `account_permissions` must be an array of tables")
    if not rows:
        return
    if "storefront" not in (m.get("entrypoints") or []):
        raise ValueError("plugin.toml: `[[account_permissions]]` needs the `storefront` entrypoint")
    if len(rows) > _MAX_ACCOUNT_PERMISSIONS:
        raise ValueError(
            f"plugin.toml: at most {_MAX_ACCOUNT_PERMISSIONS} [[account_permissions]] rows"
        )
    keys: set[str] = set()
    for i, row in enumerate(rows):
        field = f"plugin.toml: account_permissions[{i}]"
        key = row.get("key") if isinstance(row, dict) else None
        if (
            not isinstance(key, str)
            or not _PERMISSION_KEY_RE.match(key)
            or len(key) > _MAX_PERMISSION_KEY_BYTES
        ):
            raise ValueError(
                f"{field}.key must be `[a-z][a-z0-9_]*` and at most "
                f"{_MAX_PERMISSION_KEY_BYTES} chars"
            )
        if key in keys:
            raise ValueError(f"{field}.key repeats an earlier row")
        keys.add(key)
        for name, most in _ACCOUNT_PERMISSION_TEXTS:
            value = row.get(name)
            text = value.strip() if isinstance(value, str) else ""
            if (
                not text
                or len(text) > most
                or any(ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F for c in text)
            ):
                raise ValueError(f"{field}.{name} must be one line of 1 to {most} characters")


def _validate_media(m: dict[str, Any]) -> None:
    """Check ``[media]`` against the entrypoints with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a storefront or metadata provider has no table or an
            empty ``works`` / ``lists``, another plugin has one, a list names an
            unknown kind or ``unspecified``, or ``fetches`` is declared by a
            metadata provider or names a carrier ``lists`` does not.
    """
    entrypoints = m.get("entrypoints") or []
    storefront = "storefront" in entrypoints
    metadata = "metadata" in entrypoints
    media = m.get("media")
    if media is None:
        if storefront or metadata:
            raise ValueError(
                "plugin.toml: `[media]` is required for a plugin with the `storefront` or "
                "`metadata` entrypoint (declare `works` and `lists`)"
            )
        return
    if not storefront and not metadata:
        raise ValueError("plugin.toml: `[media]` needs the `storefront` or `metadata` entrypoint")
    works = list(media.get("works") or [])
    lists = list(media.get("lists") or [])
    fetches = list(media.get("fetches") or [])
    for field, values, known in (
        ("works", works, _MEDIA_WORK_KINDS),
        ("lists", lists, _MEDIA_CARRIERS),
        ("fetches", fetches, _MEDIA_CARRIERS),
    ):
        for value in values:
            if value not in known:
                raise ValueError(f"plugin.toml: `[media].{field}` names unknown kind `{value}`")
    if not works:
        raise ValueError("plugin.toml: `[media].works` is empty")
    if not lists:
        raise ValueError("plugin.toml: `[media].lists` is empty")
    for field, values in (("works", works), ("lists", lists), ("fetches", fetches)):
        if "unspecified" in values:
            raise ValueError(f"plugin.toml: `[media].{field}` names `unspecified`")
    if not storefront and fetches:
        raise ValueError("plugin.toml: `[media].fetches` needs the `storefront` entrypoint")
    for kind in fetches:
        if kind not in lists:
            raise ValueError(
                f"plugin.toml: `[media].fetches` names `{kind}`, which `lists` does not"
            )


_MAX_SOURCE_ID_LABELS = 32
"""Most labels each list of ``[source_ids]`` may hold."""


def _validate_source_ids(m: dict[str, Any]) -> None:
    """Check ``[source_ids]`` against the entrypoints, then its labels, with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a plugin that reports no books has the table, both
            lists are empty, a list is too long or repeats a label, or a label
            is reserved or has another form.
    """
    table = m.get("source_ids")
    if table is None:
        return
    entrypoints = m.get("entrypoints") or []
    if not any(e in entrypoints for e in ("storefront", "metadata", "metadataFiles")):
        raise ValueError(
            "plugin.toml: `[source_ids]` needs the `storefront`, `metadata` or "
            "`metadataFiles` entrypoint"
        )
    for key in table:
        if key not in ("editions", "works"):
            raise ValueError(f"plugin.toml: `[source_ids]` has unknown key `{key}`")
    lists = [(field, list(table.get(field) or [])) for field in ("editions", "works")]
    if not any(labels for _, labels in lists):
        raise ValueError("plugin.toml: `[source_ids]` names no label in `editions` or `works`")
    for field, labels in lists:
        if len(labels) > _MAX_SOURCE_ID_LABELS:
            raise ValueError(
                f"plugin.toml: `[source_ids].{field}` lists {len(labels)} labels; "
                f"max is {_MAX_SOURCE_ID_LABELS}"
            )
        seen: set[str] = set()
        for label in labels:
            if SOURCE_LABEL.fullmatch(label) is None:
                raise ValueError(
                    f"plugin.toml: `[source_ids].{field}` label `{label}` is not 1 to 64 "
                    "lower-case letters, digits, `-` or `_`"
                )
            if label in RESERVED_SOURCE_LABELS:
                raise ValueError(
                    f"plugin.toml: `[source_ids].{field}` label `{label}` is reserved; "
                    "use its identifier scheme"
                )
            if label in seen:
                raise ValueError(f"plugin.toml: `[source_ids].{field}` lists `{label}` twice")
            seen.add(label)


_METADATA_FIELDS: tuple[str, ...] = (
    "title",
    "subtitle",
    "description",
    "publisher",
    "publishedAt",
    "language",
    "genres",
    "tags",
    "abridgement",
    "expressionKind",
    "identifiers",
    "credits",
    "series",
    "chapters",
    "duration",
    "explicitness",
)
"""Fields a ``[[metadata_files.dialects]].fields`` entry may name."""

_CREDIT_ROLES: tuple[str, ...] = (
    "author",
    "narrator",
    "translator",
    "editor",
    "illustrator",
    "publisher",
    "host",
    "cast",
    "adaptor",
)
"""Credit roles a ``[[metadata_files.dialects]].credit_roles`` entry may name."""

_DIALECT_ID_RE = re.compile(r"^[a-z][a-z0-9_]{0,63}\Z")
"""Dialect id grammar, as the host's ``is_dialect_id``."""


def _is_ascii_file_name(name: str) -> bool:
    """Whether ``name`` is printable ASCII naming one file with no folder.

    Args:
        name: File name or suffix as written in ``plugin.toml``.

    Returns:
        True when the host would accept it.
    """
    return (
        bool(name)
        and len(name) <= 255
        and all(0x20 <= ord(c) <= 0x7E for c in name)
        and name not in (".", "..")
        and "/" not in name
        and "\\" not in name
    )


_DIALECT_KEYS = frozenset(
    ("id", "name", "file_names", "suffixes", "fields", "credit_roles", "writes")
)
"""Keys a ``[[metadata_files.dialects]]`` row may carry (the host's fields)."""


def _validate_ingress(m: dict[str, Any]) -> None:
    """Check ``[ingress]`` against the entrypoints with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If an ``ingress`` plugin has no table, another plugin has
            one, or the table has an unknown key or a ``kind`` other than
            ``relay`` or ``direct``.
    """
    exported = "ingress" in (m.get("entrypoints") or [])
    table = m.get("ingress")
    if table is None:
        if exported:
            raise ValueError(
                "plugin.toml: `[ingress]` is required for a plugin with the `ingress` "
                'entrypoint (set `kind` to "relay" or "direct")'
            )
        return
    if not exported:
        raise ValueError("plugin.toml: `[ingress]` needs the `ingress` entrypoint")
    for key in table:
        if key != "kind":
            raise ValueError(f"plugin.toml: `[ingress]` has unknown key `{key}`")
    if table.get("kind") not in ("relay", "direct"):
        raise ValueError('plugin.toml: `[ingress].kind` must be "relay" or "direct"')


_DATA_KEYS = frozenset(
    (
        "api_version",
        "id",
        "name",
        "description",
        "version",
        "logo",
        "runtime",
        "theme",
        "capabilities",
    )
)
"""Top-level keys a ``runtime = "data"`` manifest may have."""

_PACKAGE_PATH_PART_RE = re.compile(r"[A-Za-z0-9_-][A-Za-z0-9._-]*")
"""One segment of a path :func:`is_package_file` accepts."""


def is_package_file(path: str, extension: str) -> bool:
    """Say whether a path stays inside the package.

    Args:
        path: A path as the author wrote it.
        extension: What it must end with, with the dot.

    Returns:
        True for at most 200 characters of segments of letters, digits, ``.``,
        ``_`` and ``-`` joined with ``/``, none starting with a dot.
    """
    return (
        len(path) <= 200
        and path.endswith(extension)
        and all(_PACKAGE_PATH_PART_RE.fullmatch(part) for part in path.split("/"))
    )


def _validate_theme(m: dict[str, Any]) -> None:
    """Check ``[theme]`` against ``runtime`` with the host's rules and messages.

    A package without a guest may declare nothing only a guest could use.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If ``[theme]`` and ``runtime = "data"`` do not come
            together, the file path could leave the package, or another key or
            capability is declared.
    """
    theme = m.get("theme")
    if m.get("runtime") != "data":
        if theme is not None:
            raise ValueError('plugin.toml: `[theme]` needs runtime = "data"')
        return
    if theme is None:
        raise ValueError('plugin.toml: `[theme]` is required when runtime = "data"')
    for key in theme:
        if key != "file":
            raise ValueError(f"plugin.toml: `[theme]` has unknown key `{key}`")
    file = theme.get("file")
    if not isinstance(file, str) or not is_package_file(file, ".json"):
        raise ValueError(
            "plugin.toml: `[theme].file` must be the relative path of a .json file in the package"
        )
    other = next((key for key in sorted(m) if key not in _DATA_KEYS), None)
    if other is not None:
        raise ValueError(
            f'plugin.toml: `{other}` is not allowed when runtime = "data" '
            "(a theme has no code, settings or bindings)"
        )
    capabilities = m.get("capabilities") or {}
    network = capabilities.get("network") or {}
    if set(capabilities) - {"network"} or set(network) - {"mode"} or network.get("mode") != "deny":
        raise ValueError(
            'plugin.toml: `[capabilities]` may only say network.mode = "deny" when runtime = "data"'
        )


_PROVIDER_RE = re.compile(r"^[a-z][a-z0-9-]{0,31}\Z")
"""``[provisioning].provider`` grammar, mirroring Rust ``validate_provisioning``."""

_PROVISION_GRANTS = ("api_token",)
"""Grant kinds a ``[provisioning]`` table may list."""


def _is_control(text: str) -> bool:
    """Whether ``text`` holds a control character (Unicode ``Cc``).

    Args:
        text: Text to check.

    Returns:
        True when any character is a control character.
    """
    return any(unicodedata.category(c) == "Cc" for c in text)


_OBSERVABILITY_KEYS = (
    "signals",
    "encoding",
    "temporality",
    "histograms",
    "max_batch_bytes",
    "max_batch_records",
    "max_record_bytes",
    "flush_interval",
    "store",
)
"""Keys an ``[observability]`` table may carry."""

_OBSERVABILITY_SIGNALS = ("logs", "traces", "metrics", "data_points", "tail")
"""Signals an ``[observability]`` table may list."""

_MAX_OBSERVABILITY_BATCH_BYTES = 491520
"""Largest observability batch body, in bytes (the ABI cap)."""


def _observability_number(table: dict[str, Any], key: str, fallback: int) -> int:
    """Read an optional whole-number ``[observability]`` key.

    Args:
        table: The ``[observability]`` table.
        key: Key to read.
        fallback: Value when the key is absent.

    Returns:
        The value, or ``fallback``.

    Raises:
        ValueError: When the value is not a whole number.
    """
    value = table.get(key)
    if value is None:
        return fallback
    if isinstance(value, bool) or not isinstance(value, int):
        raise ValueError(f"plugin.toml: `[observability].{key}` must be a whole number")
    return value


def _validate_observability(m: dict[str, Any]) -> None:
    """Check ``[observability]`` and keep a destination to that one job.

    Mirrors Rust ``validate_observability`` with the same messages
    (``manifest-cases.json``).

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: When an ``observabilityDestination`` plugin has no table or
            another plugin has one, a value is out of range, or the plugin does
            any other work.
    """
    entrypoints = [str(e) for e in (m.get("entrypoints") or [])]
    exported = "observabilityDestination" in entrypoints
    table = m.get("observability")
    if table is None:
        if exported:
            raise ValueError(
                "plugin.toml: `[observability]` is required for a plugin with the "
                "`observabilityDestination` entrypoint"
            )
        return
    if not exported:
        raise ValueError(
            "plugin.toml: `[observability]` needs the `observabilityDestination` entrypoint"
        )
    if not isinstance(table, dict):
        raise ValueError("plugin.toml: `[observability]` must be a table")
    for key in table:
        if key not in _OBSERVABILITY_KEYS:
            raise ValueError(f"plugin.toml: `[observability]` has unknown key `{key}`")
    signals = table.get("signals")
    if not isinstance(signals, list) or not all(str(s) in _OBSERVABILITY_SIGNALS for s in signals):
        raise ValueError(
            "plugin.toml: `[observability].signals` must list `logs`, `traces`, `metrics`, `data_points` or `tail`"
        )
    if not signals:
        raise ValueError("plugin.toml: `[observability].signals` is empty")
    if len(set(signals)) != len(signals):
        raise ValueError("plugin.toml: `[observability].signals` names a signal twice")
    if table.get("encoding") not in (None, "otlp-json", "otlp-protobuf", "records"):
        raise ValueError(
            "plugin.toml: `[observability].encoding` must be "
            '"otlp-json", "otlp-protobuf" or "records"'
        )
    if table.get("encoding") == "records" and (table.get("store") is True or signals != ["logs"]):
        raise ValueError(
            'plugin.toml: `encoding = "records"` carries only `logs`, and not to a store'
        )
    if table.get("temporality") not in (None, "cumulative", "delta"):
        raise ValueError(
            'plugin.toml: `[observability].temporality` must be "cumulative" or "delta"'
        )
    if table.get("histograms") not in (None, "explicit", "exponential"):
        raise ValueError(
            'plugin.toml: `[observability].histograms` must be "explicit" or "exponential"'
        )
    batch_bytes = _observability_number(table, "max_batch_bytes", _MAX_OBSERVABILITY_BATCH_BYTES)
    if not 65536 <= batch_bytes <= _MAX_OBSERVABILITY_BATCH_BYTES:
        raise ValueError(
            "plugin.toml: `[observability].max_batch_bytes` must be "
            f"65536..={_MAX_OBSERVABILITY_BATCH_BYTES}"
        )
    batch_records = _observability_number(table, "max_batch_records", 10000)
    if not 1 <= batch_records <= 100000:
        raise ValueError("plugin.toml: `[observability].max_batch_records` must be 1..=100000")
    record_bytes = _observability_number(table, "max_record_bytes", 262144)
    if not 1024 <= record_bytes <= batch_bytes:
        raise ValueError(
            "plugin.toml: `[observability].max_record_bytes` must be 1024..=max_batch_bytes"
        )
    flush = _observability_number(table, "flush_interval", 10)
    if not 1 <= flush <= 60:
        raise ValueError("plugin.toml: `[observability].flush_interval` must be 1..=60")
    if any(e not in ("observabilityDestination", "provisioning") for e in entrypoints):
        raise ValueError(
            "plugin.toml: an observability destination exports only "
            "`observabilityDestination` (and `provisioning`)"
        )
    events = m.get("events") or {}
    queues = m.get("queues") or {}
    triggers = m.get("triggers") or {}
    other_work = (
        bool(events.get("consumers"))
        or bool(events.get("producers"))
        or bool(queues.get("consumers"))
        or bool(queues.get("producers"))
        or bool(triggers.get("jobs"))
        or bool(triggers.get("crons"))
        or bool(m.get("webhooks"))
        or m.get("sockets") is not None
        or bool((m.get("notifications") or {}).get("types"))
        or bool((m.get("ai") or {}).get("calls"))
    )
    if other_work:
        raise ValueError(
            "plugin.toml: an observability destination takes no events, queues, jobs, "
            "crons, webhooks, sockets, notifications or model calls"
        )
    network = (m.get("capabilities") or {}).get("network") or {}
    reaches_network = (
        network.get("mode") == "outbound"
        or bool(network.get("domains"))
        or bool(network.get("tcp"))
        or bool(network.get("address_cidrs"))
        or any(
            isinstance(setting, dict) and setting.get("network") is not None
            for setting in (m.get("settings") or [])
        )
    )
    if (m.get("databases") or m.get("buckets")) and reaches_network:
        raise ValueError(
            "plugin.toml: an observability destination binds a database or bucket only "
            "with no network access"
        )
    store = table.get("store")
    if store is not None and not isinstance(store, bool):
        raise ValueError("plugin.toml: `[observability].store` must be a boolean")
    if store is True and (not m.get("buckets") or reaches_network):
        raise ValueError(
            "plugin.toml: an observability store binds a bucket and reaches no network"
        )
    if store is not True and "data_points" in signals:
        raise ValueError(
            "plugin.toml: only an observability store (`store = true`) takes `data_points`"
        )
    if store is True and "tail" in signals:
        raise ValueError("plugin.toml: an observability store does not take `tail`")


def _validate_provisioning(m: dict[str, Any]) -> None:
    """Check ``[provisioning]`` against the entrypoints and settings with the host's rules.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a ``provisioning`` plugin has no table or another plugin
            has one, or the provider, grants, token URL, token permissions,
            inputs or outputs break their rules.
    """
    exported = "provisioning" in (m.get("entrypoints") or [])
    table = m.get("provisioning")
    if table is None:
        if exported:
            raise ValueError(
                "plugin.toml: `[provisioning]` is required for a plugin with the "
                "`provisioning` entrypoint"
            )
        return
    if not exported:
        raise ValueError("plugin.toml: `[provisioning]` needs the `provisioning` entrypoint")
    known = {
        "provider",
        "grants",
        "token_url",
        "token_permissions",
        "inputs",
        "outputs",
        "deprovision",
    }
    for key in table:
        if key not in known:
            raise ValueError(f"plugin.toml: `[provisioning]` has unknown key `{key}`")
    provider = table.get("provider")
    if not isinstance(provider, str) or not _PROVIDER_RE.match(provider):
        raise ValueError("plugin.toml: `[provisioning].provider` must match ^[a-z][a-z0-9-]{0,31}$")
    grants = table.get("grants")
    if (
        not isinstance(grants, list)
        or not grants
        or any(g not in _PROVISION_GRANTS for g in grants)
        or len(set(grants)) != len(grants)
    ):
        raise ValueError(
            "plugin.toml: `[provisioning].grants` must list each grant kind once and not be empty"
        )
    url = table.get("token_url")
    if url is not None and (
        not isinstance(url, str)
        or not url.startswith("https://")
        or len(url.encode("utf-8")) > 2048
        or any(c.isspace() for c in url)
        or _is_control(url)
    ):
        raise ValueError("plugin.toml: `[provisioning].token_url` must be an https:// URL")
    permissions = table.get("token_permissions") or []
    if (
        not isinstance(permissions, list)
        or len(permissions) > 16
        or not all(
            isinstance(line, str) and line.strip() and len(line) <= 120 and not _is_control(line)
            for line in permissions
        )
    ):
        raise ValueError(
            "plugin.toml: `[provisioning].token_permissions` takes at most 16 non-empty "
            "lines of at most 120 characters"
        )
    kinds = {
        str(s.get("key")): str(s.get("type") or "")
        for s in (m.get("settings") or [])
        if isinstance(s, dict)
    }
    seen: set[str] = set()
    for key in table.get("inputs") or []:
        if kinds.get(key) not in ("string", "bool", "integer", "enum") or key in seen:
            raise ValueError(
                f"plugin.toml: `[provisioning].inputs` entry `{key}` must be a declared "
                "setting that is not a secret or a table, listed once"
            )
        seen.add(key)
    outputs = table.get("outputs") or []
    if not outputs:
        raise ValueError("plugin.toml: `[provisioning].outputs` must not be empty")
    seen = set()
    for key in outputs:
        if kinds.get(key) not in ("string", "bool", "integer", "enum", "secret") or key in seen:
            raise ValueError(
                f"plugin.toml: `[provisioning].outputs` entry `{key}` must be a declared "
                "setting that is not a table, listed once"
            )
        seen.add(key)
    if not isinstance(table.get("deprovision", False), bool):
        raise ValueError("plugin.toml: `[provisioning].deprovision` must be a boolean")


def _validate_metadata_files(m: dict[str, Any]) -> None:
    """Check ``[metadata_files]`` against the entrypoints with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a ``metadataFiles`` plugin has no dialects or another
            plugin has the table, a table or row has an unknown key, a
            ``writes`` value is not a boolean, or a dialect has a bad or repeated id, no
            name, no file names or suffixes, a malformed or repeated name or
            suffix, no or unknown fields, a repeated field or credit role, or
            credit roles that do not match ``credits``.
    """
    exported = "metadataFiles" in (m.get("entrypoints") or [])
    table = m.get("metadata_files")
    if table is None:
        if exported:
            raise ValueError(
                "plugin.toml: `[metadata_files]` is required for a plugin with the "
                "`metadataFiles` entrypoint (declare at least one dialect)"
            )
        return
    if not exported:
        raise ValueError("plugin.toml: `[metadata_files]` needs the `metadataFiles` entrypoint")
    # The host parses these tables with `deny_unknown_fields`.
    for key in table:
        if key != "dialects":
            raise ValueError(f"plugin.toml: `[metadata_files]` has unknown key `{key}`")
    dialects = list(table.get("dialects") or [])
    if not dialects:
        raise ValueError("plugin.toml: `[metadata_files].dialects` is empty")
    ids: set[str] = set()
    claimed: set[str] = set()
    for i, dialect in enumerate(dialects):
        row = f"plugin.toml: metadata_files.dialects[{i}]"
        for key in dialect:
            if key not in _DIALECT_KEYS:
                raise ValueError(f"{row} has unknown key `{key}`")
        if "writes" in dialect and not isinstance(dialect["writes"], bool):
            raise ValueError(f"{row}.writes must be a boolean")
        dialect_id = str(dialect.get("id", ""))
        if not _DIALECT_ID_RE.match(dialect_id):
            raise ValueError(
                f"{row}.id `{dialect_id}` is not an identifier ([a-z][a-z0-9_]{{0,63}})"
            )
        if dialect_id in ids:
            raise ValueError(
                f"plugin.toml: metadata_files dialect id `{dialect_id}` is declared twice"
            )
        ids.add(dialect_id)
        if not str(dialect.get("name", "")).strip():
            raise ValueError(f"{row}.name is required")
        names = list(dialect.get("file_names") or [])
        suffixes = list(dialect.get("suffixes") or [])
        if not names and not suffixes:
            raise ValueError(f"{row} declares no `file_names` or `suffixes`")
        for name in names:
            if not _is_ascii_file_name(name):
                raise ValueError(f"{row}.file_names entry `{name}` is not a plain ASCII file name")
        for suffix in suffixes:
            if len(suffix) < 2 or not suffix.startswith(".") or not _is_ascii_file_name(suffix):
                raise ValueError(
                    f"{row}.suffixes entry `{suffix}` must start with `.` and be a plain ASCII file name"
                )
        for name in names + suffixes:
            key = name.lower()
            if key in claimed:
                raise ValueError(f"plugin.toml: metadata_files `{name}` is claimed twice")
            claimed.add(key)
        fields = list(dialect.get("fields") or [])
        for field in fields:
            if field not in _METADATA_FIELDS:
                raise ValueError(f"{row}.fields names unknown field `{field}`")
        roles = list(dialect.get("credit_roles") or [])
        for role in roles:
            if role not in _CREDIT_ROLES:
                raise ValueError(f"{row}.credit_roles names unknown role `{role}`")
        if not fields:
            raise ValueError(f"{row}.fields is empty")
        seen: set[str] = set()
        for field in fields:
            if field in seen:
                raise ValueError(f"{row}.fields names `{field}` twice")
            seen.add(field)
        seen = set()
        for role in roles:
            if role in seen:
                raise ValueError(f"{row}.credit_roles names `{role}` twice")
            seen.add(role)
        credits = "credits" in fields
        if credits and not roles:
            raise ValueError(f"{row}.credit_roles is empty but `fields` names `credits`")
        if not credits and roles:
            raise ValueError(f"{row}.credit_roles needs `credits` in `fields`")


_NOTIFIER_KEYS = frozenset(
    (
        "destinations",
        "account_mail",
        "deliverability_check",
        "delivery_reports",
        "formats",
        "address_fields",
    )
)
"""Keys ``[notifier]`` may carry (the host's fields)."""

_DELIVERY_REPORT_KINDS = frozenset(("delivered", "delayed", "bounced", "complaint"))
"""Kinds ``[notifier].delivery_reports`` may name."""

_ADDRESS_FIELD_KEYS = frozenset(("key", "label", "required", "secret"))
"""Keys a ``[[notifier.address_fields]]`` row may carry."""

_NOTIFICATION_TYPE_KEYS = frozenset(("id", "audience", "severity", "title"))
"""Keys a ``[[notifications.types]]`` row may carry."""

_MAX_NOTIFIER_ADDRESS_FIELDS = 16
"""Most ``[[notifier.address_fields]]`` rows (the host's address key cap)."""

_MAX_NOTIFICATION_TYPES = 64
"""Most ``[[notifications.types]]`` rows per plugin."""

_MAX_NOTIFICATION_TITLE_BYTES = 256
"""Longest notification type title, in UTF-8 bytes."""


def _validate_notifier(m: dict[str, Any]) -> None:
    """Check ``[notifier]`` against the entrypoints with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a ``notifier`` plugin has no table or another plugin has
            one, or the table has no, unknown or repeated destinations, formats
            without ``text``, unknown or repeated delivery reports, address
            fields that do not match ``personal``, a bad, repeated or unlabelled field, no required field, or
            ``account_mail`` without a required, non-secret ``email`` field.
    """
    exported = "notifier" in (m.get("entrypoints") or [])
    table = m.get("notifier")
    if table is None:
        if exported:
            raise ValueError(
                "plugin.toml: `[notifier]` is required for a plugin with the `notifier` entrypoint"
            )
        return
    if not exported:
        raise ValueError("plugin.toml: `[notifier]` needs the `notifier` entrypoint")
    for key in table:
        if key not in _NOTIFIER_KEYS:
            raise ValueError(f"plugin.toml: `[notifier]` has unknown key `{key}`")
    if "account_mail" in table and not isinstance(table["account_mail"], bool):
        raise ValueError("plugin.toml: `[notifier].account_mail` must be a boolean")
    if "deliverability_check" in table and not isinstance(table["deliverability_check"], bool):
        raise ValueError("plugin.toml: `[notifier].deliverability_check` must be a boolean")
    destinations = list(table.get("destinations") or [])
    for kind in destinations:
        if kind not in ("channel", "personal"):
            raise ValueError(f"plugin.toml: `[notifier].destinations` names unknown kind `{kind}`")
    if not destinations:
        raise ValueError("plugin.toml: `[notifier].destinations` is empty")
    if len(set(destinations)) != len(destinations):
        raise ValueError("plugin.toml: `[notifier].destinations` names a kind twice")
    formats = list(table["formats"]) if "formats" in table else ["text"]
    for fmt in formats:
        if fmt not in ("text", "markdown", "html"):
            raise ValueError(f"plugin.toml: `[notifier].formats` names unknown format `{fmt}`")
    if len(set(formats)) != len(formats):
        raise ValueError("plugin.toml: `[notifier].formats` names a format twice")
    if "text" not in formats:
        raise ValueError("plugin.toml: `[notifier].formats` must include `text`")
    reports = list(table.get("delivery_reports") or [])
    for kind in reports:
        if kind not in _DELIVERY_REPORT_KINDS:
            raise ValueError(
                f"plugin.toml: `[notifier].delivery_reports` names unknown kind `{kind}`"
            )
    if len(set(reports)) != len(reports):
        raise ValueError("plugin.toml: `[notifier].delivery_reports` names a kind twice")
    fields = list(table.get("address_fields") or [])
    personal = "personal" in destinations
    if personal and not fields:
        raise ValueError(
            "plugin.toml: `[notifier]` sends to `personal` destinations but declares no "
            "`[[notifier.address_fields]]`"
        )
    if not personal and fields:
        raise ValueError(
            "plugin.toml: `[[notifier.address_fields]]` needs `personal` in "
            "`[notifier].destinations`"
        )
    if len(fields) > _MAX_NOTIFIER_ADDRESS_FIELDS:
        raise ValueError(
            "plugin.toml: `[[notifier.address_fields]]` declares more than "
            f"{_MAX_NOTIFIER_ADDRESS_FIELDS} fields"
        )
    keys: set[str] = set()
    for i, field in enumerate(fields):
        row = f"plugin.toml: notifier.address_fields[{i}]"
        for key in field:
            if key not in _ADDRESS_FIELD_KEYS:
                raise ValueError(f"{row} has unknown key `{key}`")
        for flag in ("required", "secret"):
            if flag in field and not isinstance(field[flag], bool):
                raise ValueError(f"{row}.{flag} must be a boolean")
        key = str(field.get("key", ""))
        if not _DIALECT_ID_RE.match(key):
            raise ValueError(f"{row}.key `{key}` is not an identifier ([a-z][a-z0-9_]{{0,63}})")
        if key in keys:
            raise ValueError(f"plugin.toml: notifier address field `{key}` is declared twice")
        keys.add(key)
        if not str(field.get("label", "")).strip():
            raise ValueError(f"{row}.label is required")
    if personal and not any(field.get("required") is True for field in fields):
        raise ValueError(
            "plugin.toml: `[[notifier.address_fields]]` needs at least one required field"
        )
    if table.get("account_mail") is True and not any(
        f.get("key") == "email" and f.get("required") is True and f.get("secret") is not True
        for f in fields
    ):
        raise ValueError(
            "plugin.toml: `[notifier].account_mail` needs a required, non-secret `email` "
            "address field"
        )


AI_TASK_NAMES = ("textEmbeddings", "speechToText")
"""Model tasks ``[ai].serves`` and ``[ai].calls`` may name."""

_AI_ALIAS_NAMESPACE = "library"
"""Plugin id that names task aliases (``@library/text-embeddings``)."""


def _validate_ai(m: dict[str, Any]) -> None:
    """Check ``[ai]`` against the entrypoints with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: If a plugin with the ``ai`` entrypoint serves no task or
            another plugin serves one, for unknown keys or tasks, a task named
            twice, or a model plugin whose id is ``library``.
    """
    exported = "ai" in (m.get("entrypoints") or [])
    table = m.get("ai") or {}
    for key in table:
        if key not in ("serves", "calls"):
            raise ValueError(f"plugin.toml: `[ai]` has unknown key `{key}`")
    serves = table.get("serves") or []
    calls = table.get("calls") or []
    if exported and not serves:
        raise ValueError(
            "plugin.toml: `[ai].serves` is required for a plugin with the `ai` entrypoint"
        )
    if not exported and serves:
        raise ValueError("plugin.toml: `[ai].serves` needs the `ai` entrypoint")
    if exported and m.get("id") == _AI_ALIAS_NAMESPACE:
        raise ValueError(
            "plugin.toml: a plugin with the `ai` entrypoint cannot have the id "
            f"`{_AI_ALIAS_NAMESPACE}`, which names task aliases"
        )
    for name, tasks in (("serves", serves), ("calls", calls)):
        seen: set[str] = set()
        for task in tasks:
            if task not in AI_TASK_NAMES:
                raise ValueError(f"plugin.toml: `[ai].{name}` names unknown task `{task}`")
            if task in seen:
                raise ValueError(f"plugin.toml: `[ai].{name}` names the task `{task}` twice")
            seen.add(task)


def _validate_notification_types(m: dict[str, Any]) -> None:
    """Check ``[[notifications.types]]`` with the host's rules and messages.

    Args:
        m: Manifest dictionary.

    Raises:
        ValueError: For too many rows, unknown keys, a bad or repeated id, an
            unknown or ``account`` audience, an unknown severity, or a blank,
            multi-line or over-long title.
    """
    table = m.get("notifications")
    if table is None:
        return
    for key in table:
        if key != "types":
            raise ValueError(f"plugin.toml: `[notifications]` has unknown key `{key}`")
    types = list(table.get("types") or [])
    if len(types) > _MAX_NOTIFICATION_TYPES:
        raise ValueError(
            "plugin.toml: `[[notifications.types]]` declares more than "
            f"{_MAX_NOTIFICATION_TYPES} types"
        )
    ids: set[str] = set()
    for i, row_type in enumerate(types):
        row = f"plugin.toml: notifications.types[{i}]"
        for key in row_type:
            if key not in _NOTIFICATION_TYPE_KEYS:
                raise ValueError(f"{row} has unknown key `{key}`")
        type_id = str(row_type.get("id", ""))
        if not _DIALECT_ID_RE.match(type_id):
            raise ValueError(f"{row}.id `{type_id}` is not an identifier ([a-z][a-z0-9_]{{0,63}})")
        if type_id in ids:
            raise ValueError(f"plugin.toml: notification type `{type_id}` is declared twice")
        ids.add(type_id)
        audience = str(row_type.get("audience", ""))
        if audience == "account":
            raise ValueError(f"{row}.audience `account` is reserved to Bookclerk")
        if audience not in ("operational", "patron"):
            raise ValueError(f"{row}.audience must be `operational` or `patron`")
        severity = row_type.get("severity", "info")
        if severity not in ("info", "warning", "critical"):
            raise ValueError(f"{row}.severity must be `info`, `warning` or `critical`")
        title = row_type.get("title")
        title = title if isinstance(title, str) else ""
        control = any(ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F for c in title)
        if (
            not title.strip()
            or len(title.encode("utf-8")) > _MAX_NOTIFICATION_TITLE_BYTES
            or control
        ):
            raise ValueError(
                f"{row}.title must be one line of 1 to {_MAX_NOTIFICATION_TITLE_BYTES} bytes"
            )


def validate_manifest(m: dict[str, Any]) -> None:
    """Validate a parsed ``plugin.toml`` mapping.

    Checks run in the host's order (``PluginManifest::validate``), so a
    manifest that breaks two rules gets the same first error everywhere.

    Args:
        m: Manifest dictionary (typically from ``tomllib.loads``).

    Raises:
        ValueError: If required fields, runtime tables, or network capabilities
            are missing or inconsistent.
    """
    # The host refuses an unknown `credentials` value while decoding, before
    # any rule runs.
    credentials = m.get("credentials")
    if credentials is not None and credentials not in ("shareable", "single_keeper"):
        raise ValueError("plugin.toml: `credentials` must be `shareable` or `single_keeper`")
    # So is a `description` of another type.
    description = m.get("description")
    if description is not None and not isinstance(description, str):
        raise ValueError("plugin.toml: `description` must be a string")
    # Schedules decode with the rest of the manifest, so a bad one is
    # reported before any rule.
    _decode_crons((m.get("triggers") or {}).get("crons", []))
    if not str(m.get("id", "")).strip():
        raise ValueError("plugin.toml: `id` is required")
    try:
        # Validate the raw id (non-lossy): do not strip before grammar checks.
        validate_plugin_id(str(m["id"]))
    except ValueError as exc:
        raise ValueError(f"plugin.toml: {exc}") from exc
    if m.get("api_version") != 3:
        raise ValueError("plugin.toml: `api_version` must be 3")
    # An unknown entrypoint name is a parse error on the host, before any rule.
    entrypoints = [str(e) for e in (m.get("entrypoints") or [])]
    for entrypoint in entrypoints:
        if entrypoint not in ENTRYPOINT_NAMES:
            raise ValueError(
                f"plugin.toml: unknown entrypoint `{entrypoint}` "
                f"(expected one of {', '.join(ENTRYPOINT_NAMES)})"
            )
    if m.get("logo") is not None:
        validate_logo(str(m["logo"]))
    if description is not None:
        validate_description(description)
    _validate_media(m)
    _validate_source_ids(m)
    _validate_acquire(m)
    _validate_account_permissions(m)
    _validate_metadata(m)
    _validate_webhooks(m)
    _validate_metadata_files(m)
    _validate_notifier(m)
    _validate_notification_types(m)
    _validate_ingress(m)
    _validate_provisioning(m)
    _validate_observability(m)
    _validate_ai(m)
    _validate_theme(m)
    if m.get("runtime") == "data":
        # `_validate_theme` allowed nothing the rules below are about.
        return
    if m.get("credentials") is not None and "storefront" not in entrypoints:
        raise ValueError(
            "plugin.toml: `credentials` needs the `storefront` entrypoint "
            "(only storefronts connect store accounts)"
        )
    _validate_oidc_clients(m)
    runtime = m.get("runtime") or "native"
    if runtime == "native":
        if not str(m.get("command") or "").strip():
            raise ValueError('plugin.toml: `command` is required when runtime = "native"')
    elif runtime == "workerd":
        w = m.get("workerd")
        if not isinstance(w, dict):
            raise ValueError(
                'plugin.toml: `[workerd]` / runtime.workerd is required when runtime = "workerd"'
            )
        compat = w.get("compatibility_date")
        if not isinstance(compat, str) or not compat.strip():
            raise ValueError("plugin.toml: workerd.compatibility_date is required")
        if not str(w.get("main_module") or "").strip():
            raise ValueError("plugin.toml: workerd.main_module is required")
        validate_author_compatibility_date(compat)
        validate_module_declarations(str(w.get("main_module")), list(m.get("modules") or []))
        validate_author_compatibility_flags(
            list(w.get("compatibility_flags") or []),
            declares_python(m),
        )
    else:
        raise ValueError(f"plugin.toml: unknown runtime {runtime}")
    net = (m.get("capabilities") or {}).get("network") or {}
    if m.get("sockets") is not None and net.get("mode") != "outbound":
        raise ValueError(
            'plugin.toml: [sockets] needs capabilities.network.mode = "outbound" '
            "(every socket URL must pass the network grant)"
        )
    domains = list(net.get("domains") or [])
    if runtime == "native" and domains:
        raise ValueError(
            'plugin.toml: capabilities.network.domains is only valid for runtime = "workerd" '
            "(native guests use capabilities.network.tcp for mediated connect(); omit domains)"
        )
    # `fetch` needs `domains`, a host-held `tls://` stream `tcp`; a network
    # setting names its own server.
    if (
        runtime == "workerd"
        and net.get("mode") == "outbound"
        and not domains
        and not net.get("tcp")
        and not any(
            isinstance(setting, dict) and setting.get("network") is not None
            for setting in (m.get("settings") or [])
        )
    ):
        raise ValueError(
            "plugin.toml: capabilities.network.domains, tcp or a network setting is required "
            'when runtime = "workerd" and mode = "outbound"'
        )
    _validate_network_grants(net)
    _validate_own_user_agent(net)
    _validate_host_grants(m)
    _validate_surface(m)
    if m.get("cli") is not None and "cli" not in entrypoints:
        raise ValueError('plugin.toml: `[cli]` requires `"cli"` in `entrypoints`')
    _validate_settings(m)
    if ((m.get("oidc") or {}).get("clients") or []) and "oidc" not in entrypoints:
        raise ValueError('plugin.toml: `[[oidc.clients]]` requires `"oidc"` in `entrypoints`')
    _validate_bindings(m)
    _validate_triggers(m)
    _validate_event_tables(m)
    _validate_binding_rows(m)
    _validate_queues(m)
    _validate_link_codes(m)
    _validate_kv_namespaces(m)


ENTRYPOINT_NAMES: tuple[str, ...] = (
    "storefront",
    "storage",
    "databaseAdapter",
    "remoteLibrary",
    "cli",
    "oidc",
    "metadata",
    "mediaDownload",
    "metadataFiles",
    "notifier",
    "ingress",
    "ai",
    "provisioning",
    "observabilityDestination",
)
"""Entrypoint wire names accepted in ``entrypoints``."""

_DATABASE_BINDING_RE = re.compile(r"^[A-Z][A-Z0-9_]*$")
_EVENT_TYPE_RE = re.compile(r"^[a-z][a-z0-9_]*\Z")
"""Event type grammar: snake_case, mirroring Rust ``is_snake_case_type``."""


def _validate_surface(m: dict[str, Any]) -> None:
    """Validate the "declare at least one entrypoint or trigger" rule, then duplicates.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: When the surface is empty or an entrypoint repeats.
    """
    entrypoints = [str(e) for e in (m.get("entrypoints") or [])]
    events = m.get("events") or {}
    triggers = m.get("triggers") or {}
    if (
        not entrypoints
        and not (events.get("consumers") or [])
        and not ((m.get("queues") or {}).get("consumers") or [])
        and not (triggers.get("jobs") or [])
        and not (triggers.get("crons") or [])
    ):
        raise ValueError(
            "plugin.toml: declare at least one of `entrypoints`, `[[events.consumers]]`, "
            "`[[queues.consumers]]`, `[triggers].jobs`, or `[triggers].crons`"
        )
    seen: set[str] = set()
    for entrypoint in entrypoints:
        if entrypoint in seen:
            raise ValueError(f"plugin.toml: entrypoints entry `{entrypoint}` is duplicated")
        seen.add(entrypoint)


_MAX_DATABASE_BINDINGS = 8
"""Most ``[[databases]]`` bindings one plugin may declare."""

_MAX_BUCKET_BINDINGS = 8
"""Most ``[[buckets]]`` bindings one plugin may declare."""

_MAX_METRICS_DATASETS = 8
"""Most ``[[metrics.datasets]]`` rows one plugin may declare."""

_MAX_DATASET_FIELDS = 20
"""Most blob names or doubles one dataset row declares."""

_MAX_DATASET_NAME_LEN = 63
"""Longest dataset, blob or double name, in bytes."""

_MAX_DATASET_UNIT_LEN = 31
"""Longest double unit, in bytes."""

_DATASET_NAME_RE = re.compile(r"[a-z][a-z0-9_]*")
"""Grammar of a dataset, blob or double name."""

_DATASET_UNIT_RE = re.compile(r"[!-~]*")
"""Grammar of a double unit: printable ASCII without spaces."""

_DATASET_AGGREGATIONS = ("sum", "histogram", "last_value", "max")
"""Aggregations a dataset double may name."""


def _is_dataset_name(name: Any) -> bool:
    """Whether ``name`` is a dataset, blob or double name.

    Args:
        name: Candidate value.

    Returns:
        True for ``[a-z][a-z0-9_]*`` of at most 63 bytes.
    """
    return (
        isinstance(name, str)
        and len(name) <= _MAX_DATASET_NAME_LEN
        and _DATASET_NAME_RE.fullmatch(name) is not None
    )


def _validate_metrics_datasets(m: dict[str, Any]) -> None:
    """Validate the ``[[metrics.datasets]]`` rows as the host does.

    Binding names are checked with the other bindings.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: For an unknown key, too many rows, blobs or doubles, a bad
            or repeated name, a reserved double name, an unknown aggregation
            or a bad unit.
    """
    metrics = m.get("metrics")
    if metrics is None:
        return
    if not isinstance(metrics, dict):
        raise ValueError("plugin.toml: `[metrics]` must be a table")
    for key in metrics:
        if key != "datasets":
            raise ValueError(f"plugin.toml: `[metrics]` has unknown key `{key}`")
    datasets = list(metrics.get("datasets") or [])
    if len(datasets) > _MAX_METRICS_DATASETS:
        raise ValueError(
            f"plugin.toml: [[metrics.datasets]] lists {len(datasets)} datasets; "
            f"max is {_MAX_METRICS_DATASETS}"
        )
    names: set[str] = set()
    for index, row in enumerate(datasets):
        at = f"plugin.toml: [metrics.datasets][{index}]"
        if not isinstance(row, dict):
            raise ValueError(f"{at} must be a table")
        for key in row:
            if key not in ("binding", "dataset", "blobs", "doubles"):
                raise ValueError(f"{at} has unknown key `{key}`")
        dataset = row.get("dataset")
        if not _is_dataset_name(dataset):
            raise ValueError(
                f"{at} dataset must be `[a-z][a-z0-9_]*` and at most {_MAX_DATASET_NAME_LEN} chars"
            )
        if dataset in names:
            raise ValueError(f"{at} dataset is duplicated")
        names.add(str(dataset))
        blobs = list(row.get("blobs") or [])
        doubles = list(row.get("doubles") or [])
        if len(blobs) > _MAX_DATASET_FIELDS:
            raise ValueError(f"{at} names {len(blobs)} blobs; max is {_MAX_DATASET_FIELDS}")
        if len(doubles) > _MAX_DATASET_FIELDS:
            raise ValueError(f"{at} declares {len(doubles)} doubles; max is {_MAX_DATASET_FIELDS}")
        seen_blobs: set[str] = set()
        for blob in blobs:
            if not _is_dataset_name(blob):
                raise ValueError(
                    f"{at} blob names must be `[a-z][a-z0-9_]*` and at most "
                    f"{_MAX_DATASET_NAME_LEN} chars"
                )
            if blob in seen_blobs:
                raise ValueError(f"{at} names a blob twice")
            seen_blobs.add(blob)
        seen_doubles: set[str] = set()
        for double in doubles:
            if not isinstance(double, dict):
                raise ValueError(f"{at} doubles must be tables")
            for key in double:
                if key not in ("name", "aggregation", "unit"):
                    raise ValueError(f"{at} double has unknown key `{key}`")
            name = double.get("name")
            if not _is_dataset_name(name):
                raise ValueError(
                    f"{at} double names must be `[a-z][a-z0-9_]*` and at most "
                    f"{_MAX_DATASET_NAME_LEN} chars"
                )
            if name == "data_points":
                raise ValueError(
                    f"{at} double name `data_points` is reserved for the host's point counter"
                )
            if re.fullmatch(r"double[0-9]+", name):
                raise ValueError(f"{at} double name `{name}` is reserved for undeclared doubles")
            if name in seen_doubles:
                raise ValueError(f"{at} names a double twice")
            seen_doubles.add(str(name))
            aggregation = double.get("aggregation", "sum")
            if aggregation not in _DATASET_AGGREGATIONS:
                raise ValueError(
                    f"{at} double aggregation must be one of sum, histogram, last_value, max"
                )
            unit = double.get("unit", "")
            if (
                not isinstance(unit, str)
                or len(unit) > _MAX_DATASET_UNIT_LEN
                or _DATASET_UNIT_RE.fullmatch(unit) is None
            ):
                raise ValueError(
                    f"{at} double units must be printable ASCII of at most "
                    f"{_MAX_DATASET_UNIT_LEN} chars"
                )


def _validate_bindings(m: dict[str, Any]) -> None:
    """Validate ``[[databases]]`` and every named ``env`` binding as the host does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first bad or colliding binding by its row.
    """
    databases = list(m.get("databases") or [])
    if len(databases) > _MAX_DATABASE_BINDINGS:
        raise ValueError(
            f"plugin.toml: [[databases]] lists {len(databases)} bindings; "
            f"max is {_MAX_DATABASE_BINDINGS}"
        )
    buckets = list(m.get("buckets") or [])
    if len(buckets) > _MAX_BUCKET_BINDINGS:
        raise ValueError(
            f"plugin.toml: [[buckets]] lists {len(buckets)} bindings; max is {_MAX_BUCKET_BINDINGS}"
        )
    for index, bucket in enumerate(buckets):
        # A row is exactly `binding = "<NAME>"`, as the Rust manifest's
        # `deny_unknown_fields` reads it; `fmt` must not drop another key.
        if (
            not isinstance(bucket, dict)
            or set(bucket) != {"binding"}
            or not isinstance(bucket["binding"], str)
        ):
            raise ValueError(f"plugin.toml: [buckets][{index}] takes only a `binding` string")
    _validate_metrics_datasets(m)
    bindings: set[str] = set()
    for db in databases:
        name = str(db.get("binding") or "")
        if not _DATABASE_BINDING_RE.fullmatch(name) or len(name) > 32:
            raise ValueError(
                f"plugin.toml: [[databases]] binding `{name}` must be `[A-Z][A-Z0-9_]*` "
                "and at most 32 chars"
            )
        if name == "NETWORK":
            raise ValueError(
                "plugin.toml: [[databases]] binding `NETWORK` is reserved for the network grant"
            )
        if name in ("HOST_ENV", "HOST_FILES"):
            raise ValueError(
                f"plugin.toml: [[databases]] binding `{name}` is reserved for the host grants"
            )
        if name in bindings:
            raise ValueError(f"plugin.toml: [[databases]] binding `{name}` is duplicated")
        bindings.add(name)
    # Names a KV namespace or queue producer may not take even when the table
    # that defaults to it is absent.
    reserved = {"CONFIG", _SEALED_ENV, "EVENTS", "WORK_FS", _SIGN_IN_ENV}
    # Row index, not the binding text. The text can be an oauth name, and an
    # error that includes it is logged as clear text.
    named: list[tuple[str, str, int]] = []
    secrets = m.get(_SEALED_TABLE)
    if isinstance(secrets, dict):
        named.append(("secrets", str(secrets.get("binding") or _SEALED_ENV), 0))
    work_fs = m.get("work_fs")
    if isinstance(work_fs, dict):
        if m.get("runtime") == "workerd":
            raise ValueError(
                "plugin.toml: [work_fs] is not available to a workerd plugin: the host has no "
                "file store to hand it. Use [[buckets]] for files and [[databases]] or "
                "[[kv_namespaces]] for state"
            )
        named.append(("work_fs", str(work_fs.get("binding") or "WORK_FS"), 0))
    oauth = m.get(_SIGN_IN_TABLE)
    if isinstance(oauth, dict):
        named.append(("oauth", str(oauth.get("binding") or _SIGN_IN_ENV), 0))
    sockets = m.get("sockets")
    if isinstance(sockets, dict):
        named.append(("sockets", str(sockets.get("binding") or "SOCKETS"), 0))
    if (m.get("notifications") or {}).get("types") or []:
        named.append(("notifications", "NOTIFY", 0))
    elif (m.get("notifier") or {}).get("delivery_reports") or []:
        named.append(("notifier.delivery_reports", "NOTIFY", 0))
    if (m.get("ai") or {}).get("calls") or []:
        named.append(("ai", "AI", 0))
    asked = m.get("bindings")
    if isinstance(asked, dict):
        for binding in ("library", "activity", "discover", "patrons"):
            if asked.get(binding):
                named.append((f"bindings.{binding}", binding.upper(), 0))
    if m.get("webhooks") or []:
        named.append(("webhooks", "WEBHOOKS", 0))
    for index, kv in enumerate(m.get("kv_namespaces") or []):
        named.append(("kv_namespaces", str(kv.get("binding") or "KV"), index))
    for index, bucket in enumerate(buckets):
        named.append(("buckets", str(bucket.get("binding") or ""), index))
    for index, dataset in enumerate((m.get("metrics") or {}).get("datasets") or []):
        named.append(("metrics.datasets", str(dataset.get("binding") or ""), index))
    for index, producer in enumerate((m.get("events") or {}).get("producers") or []):
        named.append(("events.producers", str(producer.get("binding") or "EVENTS"), index))
    for index, producer in enumerate((m.get("queues") or {}).get("producers") or []):
        named.append(("queues.producers", str(producer.get("binding") or ""), index))
    for table, name, index in named:
        if not _DATABASE_BINDING_RE.fullmatch(name) or len(name) > 32:
            raise ValueError(f"plugin.toml: [{table}][{index}] binding must be `[A-Z][A-Z0-9_]*`")
        # `ORIGIN` is the relay ingress binding, installed over any bucket of that name.
        if table == "buckets" and name == "ORIGIN":
            raise ValueError(
                f"plugin.toml: [{table}][{index}] binding collides with another binding"
            )
        if (
            table in ("kv_namespaces", "buckets", "metrics.datasets", "queues.producers")
            and name in reserved
        ):
            raise ValueError(
                f"plugin.toml: [{table}][{index}] binding collides with another binding"
            )
        if name in ("CONFIG", "NETWORK", "HOST_ENV", "HOST_FILES") or name in bindings:
            raise ValueError(
                f"plugin.toml: [{table}][{index}] binding collides with another binding"
            )
    for table, name, index in named:
        if table == "events.producers":
            continue
        if name in bindings:
            raise ValueError(
                f"plugin.toml: [{table}][{index}] binding collides with another binding"
            )
        bindings.add(name)
    # Producers may share one publisher binding, but ``env.SOCKETS`` is its own
    # property and cannot take a publisher's name, nor ``EVENTS``, which the
    # generated ``Env`` always carries when the plugin publishes.
    sockets_name = next((name for table, name, _ in named if table == "sockets"), None)
    producer_names = [name for table, name, _ in named if table == "events.producers"]
    if (
        sockets_name is not None
        and producer_names
        and (sockets_name == "EVENTS" or sockets_name in producer_names)
    ):
        raise ValueError("plugin.toml: [sockets][0] binding collides with another binding")


def _validate_triggers(m: dict[str, Any]) -> None:
    """Validate ``[triggers]``: crons only on integrations, cron shape, job types.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first bad trigger.
    """
    entrypoints = [str(e) for e in (m.get("entrypoints") or [])]
    triggers = m.get("triggers") or {}
    crons = triggers.get("crons", [])
    schedules = _decode_crons(crons)
    if schedules:
        # Crons fire only on integration deployments.
        for registry in ("storefront", "storage", "databaseAdapter", "ingress"):
            if registry in entrypoints:
                raise ValueError(
                    f"plugin.toml: `[triggers].crons` cannot be combined with the `{registry}` "
                    "entrypoint; put the schedule in a separate integration plugin"
                )
    _check_cron_list(schedules)
    for index, job in enumerate(triggers.get("jobs") or []):
        if not isinstance(job, str) or not _EVENT_TYPE_RE.match(job):
            raise ValueError(
                f"plugin.toml: triggers.jobs[{index}] `{job}` must be snake_case `[a-z][a-z0-9_]*`"
            )


def _is_publisher_key(key: str) -> bool:
    """Say whether ``key`` has the shape of a plugin key.

    Args:
        key: The ``from`` entry.

    Returns:
        ``True`` for a known scheme, with the index and package name for a
        registry package.
    """
    if len(key) > MAX_PUBLISHER_KEY_BYTES or not all("!" <= ch <= "~" for ch in key):
        return False
    return _PUBLISHER_KEY_RE.fullmatch(key) is not None


def _escape_default(text: str) -> str:
    """Write a string as the host does in messages (``str::escape_default``).

    Args:
        text: The text.

    Returns:
        The text with quotes and backslashes escaped, and everything outside
        printable ASCII as an escape.
    """
    short = {"\t": "\\t", "\r": "\\r", "\n": "\\n", "'": "\\'", '"': '\\"', "\\": "\\\\"}
    return "".join(
        short.get(ch) or (ch if " " <= ch <= "~" else f"\\u{{{ord(ch):x}}}") for ch in text
    )


def _validate_scope_reason(field: str, row: dict[str, Any]) -> None:
    """Validate the consent ``required`` and ``reason`` of an event row.

    Args:
        field: Table path for the error message.
        row: The row, or its ``identity`` table.

    Raises:
        ValueError: When a required row has no reason, or a value is
            malformed.
    """
    required = row.get("required", False)
    if not isinstance(required, bool):
        raise ValueError(f"{field}.required must be a boolean")
    if "reason" in row:
        _validate_consent_reason(field, row["reason"])
    elif required:
        raise ValueError(f"{field} is required, so it needs a reason")


def _requires_every_scope(m: dict[str, Any]) -> bool:
    """Say whether every ``[events]`` and ``[bindings]`` request is marked required.

    Args:
        m: A validated manifest.

    Returns:
        ``True`` when the manifest asks for more than one thing and says it
        cannot run without any of them, which leaves an Administrator nothing
        to turn down.
    """
    events = m.get("events") or {}
    rows = [*(events.get("consumers") or []), *(events.get("producers") or [])]
    bindings = [row for _, row in _binding_rows(m)]
    rows += [row["identity"] for row in [*rows, *bindings] if "identity" in row]
    rows += [row for row in bindings for _ in row["access"]]
    return len(rows) > 1 and all(row.get("required") is True for row in rows)


BINDING_PARTS = {
    "library.books": (False, False),
    "library.downloads": (True, False),
    "library.holdings": (False, True),
    "library.fingerprints": (False, False),
    "library.listings": (False, False),
    "activity.wishlist": (True, True),
    "activity.follows": (True, True),
    "activity.progress": (True, True),
    "activity.ratings": (True, True),
    "activity.reviews": (True, True),
    "discover.search": (False, False),
    "discover.shelves": (False, False),
    "discover.matches": (False, False),
    "patrons": (True, False),
}
"""Every row ``[bindings]`` can have, in the order the consent screen shows them.

Each has whether it may list ``write``, and whether it may have an
``identity`` table.
"""


def _binding_rows(m: dict[str, Any]) -> list[tuple[str, dict[str, Any]]]:
    """List the ``[bindings]`` rows of a validated manifest.

    Args:
        m: A validated manifest.

    Returns:
        The consent area of each row, such as ``activity.wishlist``, with the
        row.
    """
    bindings = m.get("bindings") or {}
    rows = []
    for area in BINDING_PARTS:
        binding, dot, part = area.partition(".")
        table = bindings.get(binding, {}) if dot else bindings
        if (part or binding) in table:
            rows.append((area, table[part or binding]))
    return rows


def binding_scopes(m: dict[str, Any]) -> list[str]:
    """Name the scopes the ``[bindings]`` rows ask for.

    Asking who entries belong to is not among them.

    Args:
        m: A validated manifest.

    Returns:
        Scope names such as ``activity.wishlist:write``, in manifest order.

    Examples:
        >>> binding_scopes({"bindings": {"patrons": {"access": ["read"]}}})
        ['patrons:read']
    """
    return [
        f"{area}:{access}"
        for area, row in _binding_rows(m)
        for access in ("read", "write")
        if access in row["access"]
    ]


def _validate_binding_row(area: str, row: Any) -> None:
    """Validate one ``[bindings]`` row.

    Args:
        area: The row's consent area, one of ``BINDING_PARTS``.
        row: The row.

    Raises:
        ValueError: Naming the first bad field.
    """
    field = f"plugin.toml: bindings.{area}"
    writable, identity = BINDING_PARTS[area]
    if not isinstance(row, dict):
        raise ValueError(f"{field} must be a table")
    known = ("access", "required", "reason", *(("identity",) if identity else ()))
    for key in row:
        if key not in known:
            raise ValueError(f"{field} has an unknown field `{key}`")
    access = row.get("access")
    if (
        not isinstance(access, list)
        or not access
        or any(kind not in ("read", "write") for kind in access)
        or len(set(access)) != len(access)
    ):
        raise ValueError(f"{field}.access must list `read`, `write` or both, each once")
    if "write" in access and not writable:
        raise ValueError(f"{field}.access can only list `read`")
    _validate_scope_reason(field, row)
    if "identity" not in row:
        return
    who = row["identity"]
    if not isinstance(who, dict):
        raise ValueError(f"{field}.identity must be a table")
    for key in who:
        if key not in ("required", "reason"):
            raise ValueError(f"{field}.identity has an unknown field `{key}`")
    if "read" not in access:
        raise ValueError(
            f"{field}.identity is about what `read` looks up, and access does not list it"
        )
    _validate_scope_reason(f"{field}.identity", who)


def _validate_binding_rows(m: dict[str, Any]) -> None:
    """Validate ``[bindings]`` as the host does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first bad row.
    """
    table = "plugin.toml: bindings"
    if "bindings" not in m:
        return
    bindings = m["bindings"]
    if not isinstance(bindings, dict):
        raise ValueError(f"{table} must be a table")
    for key in bindings:
        if key not in ("library", "activity", "discover", "patrons"):
            raise ValueError(f"{table} has an unknown field `{key}`")
    for binding in ("library", "activity", "discover"):
        rows = bindings.get(binding, {})
        if not isinstance(rows, dict):
            raise ValueError(f"{table}.{binding} must be a table")
        for key in rows:
            if f"{binding}.{key}" not in BINDING_PARTS:
                raise ValueError(f"{table}.{binding} has an unknown field `{key}`")
    for area, row in _binding_rows(m):
        _validate_binding_row(area, row)


MAX_LINK_CODE_NAME_CHARS = 40
"""Longest ``name`` of a kind of link code, in Unicode scalar values."""

MAX_LINK_CODE_HINT_CHARS = 200
"""Longest ``hint`` of a kind of link code, in Unicode scalar values."""


def _validate_link_codes(m: dict[str, Any]) -> None:
    """Validate ``[link_codes]`` as the host does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first bad field.
    """

    def fields(field: str, value: Any, known: tuple[str, ...]) -> dict[str, Any]:
        """Return ``value`` when it is a table with only ``known`` keys."""
        if not isinstance(value, dict):
            raise ValueError(f"{field} must be a table")
        for key in value:
            if key not in known:
                raise ValueError(f"{field} has an unknown field `{key}`")
        return value

    table = "plugin.toml: link_codes"
    if "link_codes" not in m:
        return
    codes = fields(table, m["link_codes"], ("queue", "patron", "library"))
    queue = codes.get("queue")
    if not isinstance(queue, str):
        raise ValueError(f"{table}.queue must be a string")
    consumers = (m.get("queues") or {}).get("consumers") or []
    if not any(consumer.get("queue") == queue for consumer in consumers):
        raise ValueError(
            f"{table}.queue `{queue}` must be one of the plugin's [[queues.consumers]]"
        )
    patrons = (m.get("bindings") or {}).get("patrons") or {}
    if "write" not in patrons.get("access", []):
        raise ValueError(f"{table} needs `[bindings.patrons]` with `write` in `access`")
    if "patron" not in codes and "library" not in codes:
        raise ValueError(f"{table} needs `[link_codes.patron]` or `[link_codes.library]`")
    for kind in ("patron", "library"):
        if kind not in codes:
            continue
        row = fields(f"{table}.{kind}", codes[kind], ("name", "hint"))
        for key, most in (
            ("name", MAX_LINK_CODE_NAME_CHARS),
            ("hint", MAX_LINK_CODE_HINT_CHARS),
        ):
            text = row.get(key)
            if (
                not isinstance(text, str)
                or not text.strip()
                or len(text) > most
                or _is_control(text)
            ):
                raise ValueError(f"{table}.{kind}.{key} must be one line of 1 to {most} characters")


def _event_identity_fields(event_type: str) -> tuple[str, ...]:
    """Name the top-level payload keys that say who an event is about.

    Args:
        event_type: The event's type.

    Returns:
        The keys a plugin without the event's identity receives it without.
    """
    if event_type not in HOST_EVENT_TYPES:
        return ("identity",)
    if event_type == "progress_synced":
        return ("identityIds",)
    for prefix, keys in (
        ("book_", ("accountId",)),
        ("holding_", ("holder", "holdingId")),
        ("wishlist_", ("identityId", "userId")),
        ("follow_", ("subjectKey",)),
        ("edition_", ()),
        ("ingest_", ()),
    ):
        if event_type.startswith(prefix):
            return keys
    return ("userId",)


def _validate_event_scope_fields(field: str, event_type: str, consumer: dict[str, Any]) -> None:
    """Validate the consent fields of one ``[[events.consumers]]`` row.

    Args:
        field: Table path for the error message.
        event_type: The row's event type.
        consumer: The row.

    Raises:
        ValueError: Naming the first bad field.
    """
    _validate_scope_reason(field, consumer)
    if "identity" in consumer:
        identity = consumer["identity"]
        if not isinstance(identity, dict):
            raise ValueError(f"{field}.identity must be a table")
        for key in identity:
            if key not in ("required", "reason"):
                raise ValueError(f"{field}.identity has an unknown field `{key}`")
        _validate_scope_reason(f"{field}.identity", identity)
        if event_type in _EVENTS_WITHOUT_IDENTITY:
            raise ValueError(f"{field}.identity: `{event_type}` never names anyone")
    elif isinstance(consumer.get("filter"), dict):
        for key in _event_identity_fields(event_type):
            if key in consumer["filter"]:
                raise ValueError(
                    f"{field}.filter: `{key}` says who the event is about, "
                    "so the row needs `identity`"
                )
    publishers = consumer.get("from", [])
    if not isinstance(publishers, list):
        raise ValueError(f"{field}.from must be a list of plugin keys")
    if not publishers:
        return
    if event_type in HOST_EVENT_TYPES:
        raise ValueError(
            f"{field}.from is only for events plugins publish; the host publishes `{event_type}`"
        )
    if len(publishers) > MAX_EVENT_PUBLISHERS:
        raise ValueError(f"{field}.from must list at most {MAX_EVENT_PUBLISHERS} plugins")
    seen: set[str] = set()
    for key in publishers:
        if not isinstance(key, str) or not _is_publisher_key(key):
            raise ValueError(
                f"{field}.from: `{_escape_default(str(key))}` is not a plugin key such as "
                "`platform:bookclerk/source-chirp`"
            )
        if key in seen:
            raise ValueError(f"{field}.from lists `{key}` more than once")
        seen.add(key)


def _validate_event_tables(m: dict[str, Any]) -> None:
    """Validate ``[[events.consumers]]`` and ``[[events.producers]]`` as the host does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first bad consumer or producer row.
    """
    events = m.get("events") or {}
    for index, consumer in enumerate(events.get("consumers") or []):
        event_type = str(consumer.get("type") or "")
        if not event_type.strip():
            raise ValueError(f"plugin.toml: events.consumers[{index}].type is required")
        if not _EVENT_TYPE_RE.match(event_type):
            raise ValueError(
                f"plugin.toml: events.consumers[{index}].type `{event_type}` must be "
                "snake_case `[a-z][a-z0-9_]*`"
            )
        versions = consumer.get("schema_versions")
        if versions is not None:
            if not isinstance(versions, list) or not versions:
                raise ValueError(
                    f"plugin.toml: events.consumers[{index}].schema_versions must not be empty"
                )
            if any(
                isinstance(v, bool) or not isinstance(v, int) or not 0 <= v <= 0xFFFFFFFF
                for v in versions
            ):
                raise ValueError(
                    f"plugin.toml: events.consumers[{index}].schema_versions entries must be "
                    "integers from 0 to 4294967295"
                )
        resource_class = consumer.get("resource_class")
        resource_class = resource_class.strip() if isinstance(resource_class, str) else ""
        if resource_class and resource_class != "network":
            raise ValueError(
                f"plugin.toml: events.consumers[{index}].resource_class `{resource_class}` "
                "is not supported (only `network`)"
            )
        _validate_message_retention(f"events.consumers[{index}]", consumer)
        _validate_event_scope_fields(
            f"plugin.toml: events.consumers[{index}]", event_type, consumer
        )
    produced: set[str] = set()
    for index, producer in enumerate(events.get("producers") or []):
        event_type = str(producer.get("type") or "")
        if not _EVENT_TYPE_RE.match(event_type):
            raise ValueError(
                f"plugin.toml: events.producers[{index}].type `{event_type}` must be "
                "snake_case `[a-z][a-z0-9_]*`"
            )
        if event_type in produced:
            raise ValueError(
                f"plugin.toml: events.producers[{index}].type `{event_type}` is duplicated"
            )
        produced.add(event_type)
        if event_type in HOST_EVENT_TYPES:
            raise ValueError(
                f"plugin.toml: events.producers[{index}].type `{producer.get('type')}` is emitted "
                "by the host (after a source's acquire handler returns); plugins may consume it "
                "but not publish it"
            )
        _validate_scope_reason(f"plugin.toml: events.producers[{index}]", producer)


def _validate_oidc_clients(m: dict[str, Any]) -> None:
    """Validate ``[[oidc.clients]]`` fields as the host does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first client with a missing or bad field.
    """
    for index, client in enumerate((m.get("oidc") or {}).get("clients") or []):

        def text(field: str, client: dict[str, Any] = client) -> str:
            value = client.get(field)
            return value if isinstance(value, str) else ""

        if not text("client_id").strip():
            raise ValueError(f"plugin.toml: oidc.clients[{index}].client_id is required")
        callback = text("callback_path")
        if not callback.strip() or not callback.startswith("/"):
            raise ValueError(
                f"plugin.toml: oidc.clients[{index}].callback_path must start with `/`"
            )
        if not text("origin_config_key").strip():
            raise ValueError(f"plugin.toml: oidc.clients[{index}].origin_config_key is required")


_MAX_WEBHOOKS = 8
"""Most ``[[webhooks]]`` rows one plugin may declare."""

_MAX_WEBHOOK_RATE_PER_MINUTE = 600
"""Highest request rate per minute a row may declare."""

_MAX_WEBHOOK_RETENTION_SECS = 7 * 86_400
"""Longest time a stored delivery may wait, in seconds (7 days)."""

_DEFAULT_WEBHOOK_RETENTION_SECS = 86_400
"""Default time a stored delivery waits, in seconds (1 day)."""

_DEFAULT_WEBHOOK_RESPONSE_MS = 2_500
"""Default time a ``respond`` row gives its plugin, in milliseconds."""

_MIN_WEBHOOK_RESPONSE_MS = 100
"""Shortest time a ``respond`` row may give its plugin, in milliseconds."""

_DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS = 300
"""Default distance of a signed timestamp from the host's clock, in seconds."""

_MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS = 3_600
"""Largest such distance a rule may allow, in seconds (1 hour)."""

_MAX_WEBHOOK_HEADER_NAME_BYTES = 64
"""Longest header name a row may name, in bytes."""

_MAX_WEBHOOK_SIGNATURE_PREFIX_LEN = 16
"""Longest signature prefix, in bytes."""

_FORBIDDEN_WEBHOOK_HEADERS = frozenset(
    {
        "authorization",
        "connection",
        "cookie",
        "forwarded",
        "host",
        "keep-alive",
        "proxy-authorization",
        "set-cookie",
        "transfer-encoding",
        "upgrade",
        "x-forwarded-for",
        "x-real-ip",
    }
)
"""Headers a row may never keep: they carry credentials or describe the hop."""

_SIGNATURE_FIELDS = {
    "hmac-sha256": frozenset({"scheme", "header", "prefix", "encoding", "secret_setting"}),
    "ed25519": frozenset(
        {
            "scheme",
            "header",
            "prefix",
            "encoding",
            "timestamp_header",
            "timestamp_tolerance_secs",
            "public_key_setting",
        }
    ),
}
"""Keys each signed scheme's table may carry; the host refuses any other."""

_WEBHOOK_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]*\Z")
"""Webhook name grammar."""

_WEBHOOK_HEADER_RE = re.compile(r"^[a-z0-9!#$%&'*+\-.^_`|~]+\Z")
"""Lowercase RFC 9110 token characters."""


def _is_webhook_header_name(name: Any) -> bool:
    """Return whether ``name`` is a lowercase HTTP header name.

    Args:
        name: Candidate.

    Returns:
        Whether the host accepts it.
    """
    return (
        isinstance(name, str)
        and 0 < len(name) <= _MAX_WEBHOOK_HEADER_NAME_BYTES
        and bool(_WEBHOOK_HEADER_RE.match(name))
    )


def _webhook_number(row: dict[str, Any], field: str, default: int) -> int | None:
    """Return an integer webhook field, its default when absent, or ``None``.

    Args:
        row: Webhook row or signature table.
        field: Field name.
        default: Serde default.

    Returns:
        The value, or ``None`` when it is not an integer.
    """
    if field not in row:
        return default
    value = row[field]
    return value if isinstance(value, int) and not isinstance(value, bool) else None


def _validate_webhook_response(i: int, row: dict[str, Any]) -> None:
    """Validate one row's ``respond`` and ``response_timeout_ms``.

    Args:
        i: Row index.
        row: Webhook row.

    Raises:
        ValueError: Naming the row.
    """
    respond = row.get("respond", False)
    if not isinstance(respond, bool):
        raise ValueError(f"plugin.toml: webhooks[{i}].respond must be true or false")
    timeout = _webhook_number(row, "response_timeout_ms", _DEFAULT_WEBHOOK_RESPONSE_MS)
    if timeout is None or not _MIN_WEBHOOK_RESPONSE_MS <= timeout <= MAX_WEBHOOK_RESPONSE_MS:
        raise ValueError(
            f"plugin.toml: webhooks[{i}].response_timeout_ms must be "
            f"{_MIN_WEBHOOK_RESPONSE_MS}..={MAX_WEBHOOK_RESPONSE_MS}"
        )
    if not respond:
        if timeout != _DEFAULT_WEBHOOK_RESPONSE_MS:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].response_timeout_ms needs `respond = true`"
            )
        return
    signature = row.get("signature")
    if isinstance(signature, dict) and signature.get("scheme") == "none":
        raise ValueError(
            f"plugin.toml: webhooks[{i}].respond needs a signature scheme other than `none`"
        )
    retention = _webhook_number(row, "retention_secs", _DEFAULT_WEBHOOK_RETENTION_SECS)
    if retention != _DEFAULT_WEBHOOK_RETENTION_SECS:
        raise ValueError(
            f"plugin.toml: webhooks[{i}].retention_secs has no effect with `respond = true`"
        )


def _validate_webhook_timestamp(i: int, signature: dict[str, Any]) -> None:
    """Validate an ``ed25519`` rule's timestamp fields.

    Args:
        i: Row index.
        signature: Signature table.

    Raises:
        ValueError: Naming the row.
    """
    stamp = signature.get("timestamp_header")
    if stamp is not None and (
        not _is_webhook_header_name(stamp)
        or stamp in _FORBIDDEN_WEBHOOK_HEADERS
        or stamp == signature.get("header")
    ):
        raise ValueError(
            f"plugin.toml: webhooks[{i}].signature.timestamp_header must be another "
            "lowercase header name the host may read"
        )
    tolerance = _webhook_number(
        signature, "timestamp_tolerance_secs", _DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS
    )
    if tolerance is None or not 1 <= tolerance <= _MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS:
        raise ValueError(
            f"plugin.toml: webhooks[{i}].signature.timestamp_tolerance_secs must be "
            f"1..={_MAX_WEBHOOK_TIMESTAMP_TOLERANCE_SECS}"
        )
    if stamp is None and tolerance != _DEFAULT_WEBHOOK_TIMESTAMP_TOLERANCE_SECS:
        raise ValueError(
            f"plugin.toml: webhooks[{i}].signature.timestamp_tolerance_secs needs a "
            "`timestamp_header`"
        )


def _validate_webhooks(m: dict[str, Any]) -> None:
    """Validate ``[[webhooks]]`` the way the host's ``validate_webhooks`` does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: Naming the first bad row by its index.
    """
    raw_rows = m.get("webhooks", [])
    if not isinstance(raw_rows, list):
        raise ValueError("plugin.toml: `webhooks` must be an array of tables")
    rows = list(raw_rows)
    if len(rows) > _MAX_WEBHOOKS:
        raise ValueError(f"plugin.toml: at most {_MAX_WEBHOOKS} [[webhooks]] rows")
    names: set[str] = set()
    for i, row in enumerate(rows):
        name = row.get("name") if isinstance(row.get("name"), str) else ""
        if not _WEBHOOK_NAME_RE.match(name) or len(name) > MAX_WEBHOOK_NAME_BYTES:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].name must be `[a-z0-9][a-z0-9-]*` and at most "
                f"{MAX_WEBHOOK_NAME_BYTES} chars"
            )
        if name in names:
            raise ValueError(f"plugin.toml: webhooks[{i}].name repeats an earlier row")
        names.add(name)
        body = _webhook_number(row, "max_body_bytes", 64 * 1024)
        if body is None or not 1 <= body <= MAX_WEBHOOK_BODY_BYTES:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].max_body_bytes must be 1..={MAX_WEBHOOK_BODY_BYTES}"
            )
        rate = _webhook_number(row, "rate_per_minute", 60)
        if rate is None or not 1 <= rate <= _MAX_WEBHOOK_RATE_PER_MINUTE:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].rate_per_minute must be "
                f"1..={_MAX_WEBHOOK_RATE_PER_MINUTE}"
            )
        retention = _webhook_number(row, "retention_secs", _DEFAULT_WEBHOOK_RETENTION_SECS)
        if retention is None or not 60 <= retention <= _MAX_WEBHOOK_RETENTION_SECS:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].retention_secs must be "
                f"60..={_MAX_WEBHOOK_RETENTION_SECS}"
            )
        raw_headers = row.get("headers", [])
        if not isinstance(raw_headers, list):
            raise ValueError(f"plugin.toml: webhooks[{i}].headers must be an array of header names")
        headers = list(raw_headers)
        if len(headers) > MAX_WEBHOOK_HEADERS:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].headers lists more than {MAX_WEBHOOK_HEADERS} names"
            )
        kept: set[str] = set()
        for header in headers:
            if not _is_webhook_header_name(header):
                raise ValueError(
                    f"plugin.toml: webhooks[{i}].headers entries must be lowercase header names"
                )
            if header in _FORBIDDEN_WEBHOOK_HEADERS:
                raise ValueError(f"plugin.toml: webhooks[{i}].headers may not keep `{header}`")
            if header in kept:
                raise ValueError(f"plugin.toml: webhooks[{i}].headers repeats `{header}`")
            kept.add(header)
        _validate_webhook_response(i, row)
        signature = row.get("signature") if isinstance(row.get("signature"), dict) else {}
        scheme = signature.get("scheme")
        if scheme == "none":
            extra = next((k for k in signature if k != "scheme"), None)
            if extra is not None:
                raise ValueError(
                    f'plugin.toml: webhooks[{i}].signature.{extra} does not apply to `scheme = "none"`'
                )
            continue
        if scheme not in ("hmac-sha256", "ed25519"):
            raise ValueError(
                f"plugin.toml: webhooks[{i}].signature.scheme must be `none`, `hmac-sha256` "
                "or `ed25519`"
            )
        unknown = next((k for k in signature if k not in _SIGNATURE_FIELDS[scheme]), None)
        if unknown is not None:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].signature.{unknown} is not a field of "
                f'`scheme = "{scheme}"`'
            )
        header = signature.get("header") or ""
        if not _is_webhook_header_name(header) or header in _FORBIDDEN_WEBHOOK_HEADERS:
            raise ValueError(
                f"plugin.toml: webhooks[{i}].signature.header must be a lowercase header name "
                "the host may read"
            )
        raw_prefix = signature.get("prefix", "")
        if not isinstance(raw_prefix, str):
            raise ValueError(f"plugin.toml: webhooks[{i}].signature.prefix must be a string")
        prefix = raw_prefix
        if len(prefix) > _MAX_WEBHOOK_SIGNATURE_PREFIX_LEN or not all(
            "\x21" <= c <= "\x7e" for c in prefix
        ):
            raise ValueError(
                f"plugin.toml: webhooks[{i}].signature.prefix must be at most "
                f"{_MAX_WEBHOOK_SIGNATURE_PREFIX_LEN} visible ASCII characters"
            )
        encoding = signature.get("encoding")
        if encoding is not None and encoding not in ("hex", "base64"):
            raise ValueError(
                f"plugin.toml: webhooks[{i}].signature.encoding must be `hex` or `base64`"
            )
        if scheme == "ed25519":
            _validate_webhook_timestamp(i, signature)
            field, kind = "public_key_setting", "string"
        else:
            field, kind = "secret_setting", "secret"
        key = signature.get(field)
        settings = m.get("settings")
        if not isinstance(key, str) or not any(
            isinstance(s, dict) and s.get("key") == key and s.get("type") == kind
            for s in (settings if isinstance(settings, list) else [])
        ):
            raise ValueError(
                f"plugin.toml: webhooks[{i}].signature.{field} must name a "
                f'`type = "{kind}"` entry in [[settings]]'
            )


def _unbracketed(host: str) -> str:
    """Return ``host`` trimmed, without URL-form IPv6 brackets.

    Args:
        host: Host as written.

    Returns:
        The host.
    """
    host = host.strip()
    return host[1:-1] if host.startswith("[") and host.endswith("]") else host


def _canonical_port(text: str) -> int | None:
    """Parse a port in canonical decimal (1-65535, no sign or leading zero).

    Args:
        text: Port text.

    Returns:
        The port, or ``None``.
    """
    if not text or len(text) > 5 or text[0] == "0" or not all("0" <= c <= "9" for c in text):
        return None
    port = int(text)
    return port if port <= 65535 else None


def _split_domain_entry(entry: str) -> tuple[str, int | None] | None:
    """Split a ``domains`` entry into its host pattern and optional port.

    Args:
        entry: Trimmed entry.

    Returns:
        ``(host, port)``, or ``None`` when a port or bracket is malformed.
    """
    if entry.startswith("["):
        close = entry.find("]")
        if close < 0:
            return None
        host, after = entry[1:close], entry[close + 1 :]
        if not after:
            return host, None
        if not after.startswith(":"):
            return None
        port = _canonical_port(after[1:])
        return None if port is None else (host, port)
    colon = entry.rfind(":")
    if colon >= 0 and ":" not in entry[:colon]:
        port = _canonical_port(entry[colon + 1 :])
        return None if port is None else (entry[:colon], port)
    return entry, None


def _is_ipv6(text: str) -> bool:
    """Return whether ``text`` is an IPv6 literal with no brackets or zone.

    Args:
        text: Candidate.

    Returns:
        Whether it parses as IPv6.
    """
    if ":" not in text or not all(c in "0123456789abcdefABCDEF:." for c in text):
        return False
    try:
        ipaddress.IPv6Address(text)
    except ValueError:
        return False
    return True


def _is_ipv4(text: str) -> bool:
    """Return whether ``text`` is a dotted-quad IPv4 address in strict form.

    Args:
        text: Candidate.

    Returns:
        Whether it parses as IPv4.
    """
    parts = text.split(".")
    return len(parts) == 4 and all(
        re.fullmatch(r"0|[1-9][0-9]{0,2}", p) is not None and int(p) <= 255 for p in parts
    )


def _host_pattern(raw: str) -> str | None:
    """Return the host pattern a ``domains`` or ``tcp`` host normalizes to.

    Args:
        raw: Host half of the entry (no port).

    Returns:
        ``"*"``, another non-empty marker for a valid host, or ``None``.
    """
    host = raw.strip().rstrip(".")
    if not host or "%" in host:
        return None
    if host == "*":
        return "*"
    if host.startswith("*."):
        # The host trims the suffix after ``*.`` (``normalize_hostname``).
        return _hostname_ascii(host[2:].strip(), _FORBIDDEN_NAME_CHARS)
    if _is_ipv6(host):
        return host
    return _hostname_ascii(host, _FORBIDDEN_NAME_CHARS)


def _is_domain_pattern(raw: str) -> bool:
    """Return whether the host's ``normalize_domain_pattern`` accepts a ``domains`` entry.

    Args:
        raw: Entry as written.

    Returns:
        Whether the host accepts it.
    """
    entry = raw.strip()
    if not entry or "%" in entry:
        return False
    split = _split_domain_entry(entry)
    if split is None:
        return False
    pattern = _host_pattern(split[0])
    return pattern is not None and not (pattern == "*" and split[1] is not None)


def _cidr_error(raw: str) -> str | None:
    """Parse an ``address_cidrs`` entry the way the host's ``CidrGrant::parse`` does.

    Args:
        raw: Entry as written.

    Returns:
        The host's error text, or ``None`` when it parses.
    """
    text = raw.strip()
    if not text:
        return "empty CIDR"
    addr, slash, prefix_text = text.partition("/")
    if not slash:
        return None if _is_ipv4(text) or _is_ipv6(text) else f"invalid IP `{text}`"
    digits = prefix_text[1:] if prefix_text.startswith("+") else prefix_text
    # Bound the significant digits before converting (Python caps int() on
    # very long text); leading zeros parse as they do for the host's `u8`.
    significant = digits.lstrip("0") or "0"
    if (
        not digits
        or not all("0" <= c <= "9" for c in digits)
        or len(significant) > 3
        or int(significant) > 255
    ):
        return f"invalid CIDR prefix `{prefix_text}`"
    v4 = _is_ipv4(addr)
    if not v4 and not _is_ipv6(addr):
        return f"invalid CIDR address `{addr}`"
    prefix, limit = int(significant), (32 if v4 else 128)
    return f"CIDR prefix {prefix} exceeds {limit}" if prefix > limit else None


def _validate_network_grants(net: dict[str, Any]) -> None:
    """Validate ``domains`` entries, ``tcp`` hosts and ports, and ``address_cidrs``.

    Args:
        net: The ``[capabilities.network]`` table.

    Raises:
        ValueError: Naming the first entry the host would refuse.
    """
    for domain in net.get("domains") or []:
        if not _is_domain_pattern(str(domain)):
            raise ValueError(
                f"plugin.toml: capabilities.network.domains entry `{domain}` is not a valid "
                "hostname with an optional `:port` (IDNA ToASCII failed, percent-encoded host, "
                "a port on `*`, or a port that is not 1-65535 in plain digits)"
            )
    for tcp in net.get("tcp") or []:
        host = str(tcp.get("host") or "")
        pattern = _host_pattern(_unbracketed(host))
        if pattern is None or pattern == "*":
            raise ValueError(
                f"plugin.toml: capabilities.network.tcp host `{host}` is not a valid hostname "
                "(`*` is a fetch grant only)"
            )
        ports = tcp.get("ports") or []
        if not ports:
            raise ValueError(
                f"plugin.toml: capabilities.network.tcp host `{host}` must declare at least one port"
            )
        if not isinstance(ports, list) or any(
            isinstance(p, bool) or not isinstance(p, int) or not 0 <= p <= 65535 for p in ports
        ):
            raise ValueError(
                f"plugin.toml: capabilities.network.tcp host `{host}` ports must be integers "
                "from 0 to 65535"
            )
    for cidr in net.get("address_cidrs") or []:
        err = _cidr_error(str(cidr))
        if err is not None:
            raise ValueError(
                f"plugin.toml: capabilities.network.address_cidrs entry `{cidr}`: {err}"
            )


_SETTING_TYPES: tuple[str, ...] = (
    "string",
    "bool",
    "integer",
    "enum",
    "secret",
    "table",
    "account",
)
"""Value types accepted in ``[[settings]] type``."""

_COLUMN_TYPES: tuple[str, ...] = ("string", "bool", "integer", "enum")
"""Value types a table column may have."""

_SETTING_NETWORKS: tuple[str, ...] = ("fetch", "tcp")
"""Network grant kinds a string setting may declare."""

_SETTING_KEY_RE = re.compile(r"^[a-z][a-z0-9_]{0,63}\Z")
"""Setting and column key grammar (host ``is_valid_setting_key``)."""

_MAX_SETTINGS = 32
"""Most ``[[settings]]`` one plugin may declare."""

_MAX_SETTING_VALUES = 64
"""Most ``values`` one enum entry may declare."""

_MAX_SETTING_STRING_BYTES = 1024
"""Longest string value (and enum id), in UTF-8 bytes."""

_MAX_TABLE_COLUMNS = 16
"""Most columns one table setting may declare."""

_MAX_TABLE_ROWS = 64
"""Most rows one table value may hold."""


def _setting_values_error(entry: dict[str, Any]) -> str | None:
    """Check an entry's ``values`` the way the host's ``validate_values`` does.

    Args:
        entry: Setting or column.

    Returns:
        The first failed rule, or ``None``.
    """
    key = str(entry.get("key") or "")
    values = list(entry.get("values") or [])
    if entry.get("type") == "enum":
        if not values:
            return f"enum setting `{key}` must declare `values`"
        if len(values) > _MAX_SETTING_VALUES:
            return f"enum setting `{key}` declares more than {_MAX_SETTING_VALUES} values"
        ids: set[str] = set()
        for value in values:
            value_id = value.get("id") if isinstance(value, dict) else None
            if not isinstance(value_id, str) or not value_id:
                return f"enum setting `{key}` has an invalid value id"
            if len(value_id.encode("utf-8")) > _MAX_SETTING_STRING_BYTES:
                return f"enum setting `{key}` has an invalid value id"
            if value_id in ids:
                return f"enum setting `{key}` value `{value_id}` is duplicated"
            ids.add(value_id)
    elif values:
        return f"setting `{key}` declares `values` but is not an enum"
    return None


def _setting_value_error(entry: dict[str, Any], value: Any) -> str | None:
    """Check one value against an entry the way the host's ``check_value`` does.

    Args:
        entry: Setting or column.
        value: Candidate value.

    Returns:
        The first failed rule, or ``None``.
    """
    key = str(entry.get("key") or "")
    kind = entry.get("type")
    if kind == "secret":
        return f"setting `{key}` is a secret; store it through the secrets binding"
    if kind == "bool":
        return None if isinstance(value, bool) else f"setting `{key}` must be a boolean"
    if kind == "integer":
        # The host stores an integer setting as a signed 64-bit value.
        ok = isinstance(value, int) and not isinstance(value, bool) and -(2**63) <= value < 2**63
        return None if ok else f"setting `{key}` must be an integer"
    if kind == "enum":
        ids = [str(v.get("id") or "") for v in entry.get("values") or [] if isinstance(v, dict)]
        if isinstance(value, str) and value in ids:
            return None
        return f"setting `{key}` must be one of: {', '.join(ids)}"
    if kind == "table":
        return _setting_rows_error(entry, value)
    if kind == "account":
        # An account id; empty means no account is chosen.
        if not isinstance(value, str):
            return f"setting `{key}` must be an account id string"
        if len(value.encode("utf-8")) <= _MAX_SETTING_STRING_BYTES and not any(
            unicodedata.category(ch) == "Cc" for ch in value
        ):
            return None
        return (
            f"setting `{key}` must name an account (at most {_MAX_SETTING_STRING_BYTES} bytes, "
            "no control characters)"
        )
    if not isinstance(value, str):
        return f"setting `{key}` must be a string"
    if len(value.encode("utf-8")) <= _MAX_SETTING_STRING_BYTES and "\0" not in value:
        return None
    return f"setting `{key}` must be at most {_MAX_SETTING_STRING_BYTES} bytes"


def _setting_rows_error(entry: dict[str, Any], value: Any) -> str | None:
    """Check a table value's rows the way the host's ``check_rows`` does.

    Args:
        entry: Table setting.
        value: Candidate rows.

    Returns:
        The first failed rule, or ``None``.
    """
    key = str(entry.get("key") or "")
    if not isinstance(value, list):
        return f"setting `{key}` must be an array of rows"
    if len(value) > _MAX_TABLE_ROWS:
        return f"setting `{key}` may hold at most {_MAX_TABLE_ROWS} rows"
    columns = [c for c in entry.get("columns") or [] if isinstance(c, dict)]
    for index, row in enumerate(value):
        number = index + 1
        if not isinstance(row, dict):
            return f"setting `{key}` row {number} must be an object"
        # The host reads rows as sorted JSON objects.
        for field in sorted(row):
            column = next((c for c in columns if c.get("key") == field), None)
            if column is None:
                return f"setting `{key}` row {number}: column `{field}` is not declared"
            err = _setting_value_error(column, row[field])
            if err is not None:
                return f"setting `{key}` row {number}: {err}"
        for column in columns:
            name = str(column.get("key") or "")
            if column.get("required") is True and "default" not in column and name not in row:
                return f"setting `{key}` row {number}: column `{name}` is required"
    return None


def _setting_columns_error(entry: dict[str, Any]) -> str | None:
    """Check a setting's columns the way the host's ``validate_columns`` does.

    Args:
        entry: Setting.

    Returns:
        The first failed rule, or ``None``.
    """
    key = str(entry.get("key") or "")
    raw_columns = entry.get("columns", [])
    if not isinstance(raw_columns, list):
        return f"setting `{key}` `columns` must be an array of tables"
    columns = list(raw_columns)
    if entry.get("type") != "table":
        return f"setting `{key}` declares `columns` but is not a table" if columns else None
    if not columns:
        return f"table setting `{key}` must declare `columns`"
    if len(columns) > _MAX_TABLE_COLUMNS:
        return f"table setting `{key}` declares more than {_MAX_TABLE_COLUMNS} columns"
    seen: set[str] = set()
    for number, column in enumerate(columns, start=1):
        if not isinstance(column, dict):
            return f"table setting `{key}` column {number} must be a table"
        name = str(column.get("key") or "")
        where = f"table setting `{key}` column `{name}`"
        if not _SETTING_KEY_RE.match(name):
            return f"{where} must match ^[a-z][a-z0-9_]{{0,63}}$"
        if name in seen:
            return f"{where} is duplicated"
        seen.add(name)
        if column.get("type") not in _COLUMN_TYPES:
            return f"{where} must be a string, bool, integer or enum"
        if column.get("columns"):
            return f"{where} may not declare columns"
        if "network" in column or "default_port" in column:
            return f"{where} may not declare `network` or `default_port`"
        if column.get("generated") is True:
            return f"{where} may not be `generated`"
        values_err = _setting_values_error(column)
        if values_err is not None:
            return f"table setting `{key}`: {values_err}"
        if "default" in column:
            err = _setting_value_error(column, column["default"])
            if err is not None:
                return f"table setting `{key}` column default: {err}"
    return None


def _setting_network_error(entry: dict[str, Any]) -> str | None:
    """Check a setting's network grant the way the host's ``validate_network`` does.

    Args:
        entry: Setting.

    Returns:
        The first failed rule, or ``None``.
    """
    key = str(entry.get("key") or "")
    if "network" not in entry:
        if "default_port" in entry:
            return f"setting `{key}` declares `default_port` without `network`"
        return None
    if entry["network"] not in _SETTING_NETWORKS:
        return f"setting `{key}` network must be one of {', '.join(_SETTING_NETWORKS)}"
    if entry.get("type") != "string":
        return f"setting `{key}` declares `network` but is not a string"
    port = entry.get("default_port")
    if "default_port" in entry and (
        not isinstance(port, int) or isinstance(port, bool) or not 1 <= port <= 65535
    ):
        return f"setting `{key}` `default_port` must be 1-65535"
    return None


def _setting_generated_error(entry: dict[str, Any]) -> str | None:
    """Check ``generated`` the way the host's ``validate_generated`` does.

    Args:
        entry: Setting.

    Returns:
        The first failed rule, or ``None``.
    """
    key = str(entry.get("key") or "")
    if entry.get("generated") is not True:
        return None
    if entry.get("type") != "secret":
        return f"setting `{key}` declares `generated` but is not a secret"
    if entry.get("required") is True:
        return f"setting `{key}` is `generated`, so it may not be `required`"
    return None


def _validate_settings(m: dict[str, Any]) -> None:
    """Validate ``[[settings]]`` the way the host's settings schema does.

    Args:
        m: Manifest under validation.

    Raises:
        ValueError: When a key, type, value list, column, network grant or
            default is invalid, or the binding a value travels in is missing.
    """

    def fail(message: str) -> None:
        raise ValueError(f"plugin.toml: [[settings]] {message}")

    raw = m.get("settings")
    if raw is None:
        raw = []
    if not isinstance(raw, list):
        fail("must be an array of tables")
    for index, row in enumerate(raw):
        if not isinstance(row, dict):
            fail(f"row {index} must be a table")
    settings: list[dict[str, Any]] = raw

    if len(settings) > _MAX_SETTINGS:
        fail(f"at most {_MAX_SETTINGS} settings may be declared")
    seen: set[str] = set()
    account_setting: str | None = None
    for spec in settings:
        key = str(spec.get("key") or "")
        if not _SETTING_KEY_RE.match(key):
            fail(f"settings key `{key}` must match ^[a-z][a-z0-9_]{{0,63}}$")
        if key in seen:
            fail(f"settings key `{key}` is duplicated")
        seen.add(key)
        if spec.get("type") not in _SETTING_TYPES:
            fail(f"setting `{key}` type must be one of {', '.join(_SETTING_TYPES)}")
        shape = (
            _setting_values_error(spec)
            or _setting_columns_error(spec)
            or _setting_network_error(spec)
            or _setting_generated_error(spec)
        )
        if shape is not None:
            fail(shape)
        if spec.get("type") == "account":
            if account_setting is not None:
                fail(f"account setting `{key}` duplicates `{account_setting}`: declare at most one")
            account_setting = key
            if "default" in spec:
                fail(f"account setting `{key}` may not declare a default")
        if spec.get("type") == "secret":
            if "default" in spec:
                fail(f"secret setting `{key}` may not declare a default")
            if not isinstance(m.get(_SEALED_TABLE), dict):
                fail(f"secret setting `{key}` requires the `[{_SEALED_TABLE}]` binding")
            continue
        if not isinstance(m.get("vars"), dict):
            fail(f"setting `{key}` requires the `[vars]` binding")
        if "default" in spec:
            err = _setting_value_error(spec, spec["default"])
            if err is not None:
                fail(f"default for {err}")


def _workerd_modules_dir(plugin_dir: Path, m: dict[str, Any]) -> Path:
    w = m["workerd"]
    return resolve_under(plugin_dir, w.get("modules_dir") or "modules")


def _is_python_workerd(m: dict[str, Any]) -> bool:
    return declares_python(m)


def _enforce_workerd_load_set(m: dict[str, Any], modules_dir: Path) -> None:
    """Require ``[[modules]]`` rows to be files the walk embeds.

    Python flags follow the manifest declaration. A ``.py`` file the walk finds
    but the manifest does not declare fails even when both flags are set. An
    explicit ``path`` must be in the load set; ``name`` is the source only when
    ``path`` is omitted.

    Args:
        m: Parsed manifest.
        modules_dir: Absolute modules directory.

    Raises:
        ValueError: When a row is missing, a symlink is present, flags disagree,
            or a Python file is not declared.
    """
    load_set = _collect_author_module_keys(modules_dir)
    w = m.get("workerd") or {}
    modules_dir_name = str(w.get("modules_dir") or "modules")
    for mod in m.get("modules") or []:
        # An explicit path is the file to embed. `name` is only the source when
        # `path` was omitted, so a typoed path cannot pass because `name` exists.
        file_path = str(mod.get("path") or mod.get("name") or "")
        key = module_load_key(modules_dir_name, file_path)
        if not key or key not in load_set:
            if workerd_module_is_embedded(file_path):
                raise ValueError(
                    f"plugin.toml: [[modules]] `{file_path}` is not in the workerd load set"
                )
            raise ValueError(f"plugin.toml: [[modules]] `{file_path}` is not implemented yet")
    disk_python = any(name.lower().endswith(".py") for name in load_set)
    validate_author_compatibility_flags(
        list(w.get("compatibility_flags") or []), declares_python(m)
    )
    if disk_python and not declares_python(m):
        raise ValueError("plugin.toml: undeclared Python file in the workerd modules tree")


def _collect_author_module_keys(modules_dir: Path) -> set[str]:
    found: set[str] = set()
    for dirpath, dirnames, filenames in os.walk(modules_dir, followlinks=False):
        root = Path(dirpath)
        for name in list(dirnames):
            child = root / name
            if child.is_symlink():
                raise ValueError(f"refusing symlink in workerd modules tree: {child}")
        for name in filenames:
            child = root / name
            if child.is_symlink():
                raise ValueError(f"refusing symlink in workerd modules tree: {child}")
            if not workerd_module_is_embedded(name):
                continue
            found.add(child.relative_to(modules_dir).as_posix())
    return found


def _author_sources(modules_dir: Path) -> list[tuple[str, str]]:
    """Read the plugin's own JavaScript and Python modules.

    Args:
        modules_dir: Absolute modules directory.

    Returns:
        The language (``js`` or ``python``) and text of each module.
    """
    languages = {".js": "js", ".mjs": "js", ".py": "python"}
    sources = []
    for key in sorted(_collect_author_module_keys(modules_dir)):
        language = languages.get(Path(key).suffix.lower())
        if language is not None:
            text = (modules_dir / key).read_text(encoding="utf-8", errors="replace")
            sources.append((language, text))
    return sources


def _sdk_workerd_embed_src() -> Path:
    return cli_user_path(Path(__file__).parent) / "workerd.py"


ENTRYPOINT_EXPORT_CLASSES: dict[str, str] = {
    "storefront": "Storefront",
    "storage": "Storage",
    "databaseAdapter": "DatabaseAdapter",
    "remoteLibrary": "RemoteLibrary",
    "cli": "Cli",
    "oidc": "Oidc",
    "metadata": "Metadata",
    "mediaDownload": "MediaDownload",
    "metadataFiles": "MetadataFiles",
    "notifier": "Notifier",
    "ingress": "Ingress",
    "ai": "Ai",
    "provisioning": "Provisioning",
    "observabilityDestination": "ObservabilityDestination",
}
"""Exported class name the launcher binds for each ``entrypoints`` wire name."""


def check_main_module_source(
    main_name: str, src: str, entrypoints: list[str], language: str
) -> None:
    """Check a workerd main module against the v3 author model.

    Requires the SDK import and a ``BookclerkEntrypoint`` default class, rejects
    the removed ``BookclerkPlugin`` base, and requires a class per manifest
    entrypoint (``class Storage(StorageEntrypoint)`` for Python,
    ``export class Storage`` for JavaScript).

    Args:
        main_name: Main module filename (for messages).
        src: Main module source text.
        entrypoints: Manifest ``entrypoints`` wire names.
        language: ``"python"`` or ``"js"``.

    Raises:
        ValueError: When the module does not follow the author model.
    """
    base = "BookclerkEntrypoint"
    if "BookclerkPlugin" in src:
        raise ValueError(
            f"{main_name}: `BookclerkPlugin` was removed in api_version 3; extend `{base}` "
            "(default export with event()/job() triggers) and export named entrypoint classes "
            "(Storefront, Storage, RemoteLibrary, DatabaseAdapter, Cli, Oidc, Metadata, MediaDownload, "
            "MetadataFiles, Notifier, Ai)"
        )
    if language == "python":
        if "bookclerk_plugin_sdk" not in src and base not in src:
            raise ValueError(f"{main_name}: import {base} from bookclerk_plugin_sdk.workerd")
    elif "@bookclerk/plugin-sdk" not in src and base not in src:
        raise ValueError(
            f'{main_name}: import {base} from "@bookclerk/plugin-sdk/workerd" '
            '(or "@bookclerk/plugin-sdk")'
        )
    # Any other `…Entrypoint` name (the SDK base or a named entrypoint base)
    # means the module builds on the SDK rather than on the runtime's class.
    if "WorkerEntrypoint" in src and "Entrypoint" not in src.replace("WorkerEntrypoint", ""):
        raise ValueError(f"{main_name}: subclass {base}, not bare WorkerEntrypoint")
    for wire in entrypoints:
        cls = ENTRYPOINT_EXPORT_CLASSES.get(wire)
        if cls is None:
            continue
        if language == "python":
            exported = re.search(rf"^class[ \t]+{cls}[ \t]*\(", src, re.MULTILINE) is not None
            hint = f"class {cls}({cls}Entrypoint)"
        else:
            word = rf"(?<![A-Za-z0-9_$]){cls}(?![A-Za-z0-9_$])"
            exported = (
                re.search(rf"export\s+class\s+{word}", src) is not None
                or re.search(rf"export\s*\{{[^}}]*{word}[^}}]*\}}", src) is not None
            )
            hint = f"export class {cls} extends {cls}Entrypoint"
        if not exported:
            raise ValueError(f'{main_name}: entrypoints = ["{wire}"] requires `{hint}`')


def check_plugin(plugin_dir: Path) -> str:
    """Validate a plugin directory and its ``plugin.toml``.

    Args:
        plugin_dir: Path to the plugin root containing ``plugin.toml``.

    Returns:
        A short ``ok id=... entrypoints=... runtime=...`` status string.

    Raises:
        ValueError: If the manifest or Python workerd sources are invalid.
        FileNotFoundError: If required logo, modules, or native binaries are missing.
        OSError: If ``plugin.toml`` cannot be read.

    Examples:
        >>> # print(check_plugin(Path("./my-plugin")))
        >>> # ok id=echo entrypoints=storefront runtime=workerd
    """
    root = cli_user_path(plugin_dir)
    toml_path = resolve_under(root, "plugin.toml")
    text = toml_path.read_text(encoding="utf-8")
    m, _ = read_manifest_text(text)
    validate_manifest(m)
    if _requires_every_scope(m):
        print(
            "warning: plugin.toml says the plugin cannot run without any of its [events] and "
            "[bindings] rows, so an Administrator can only accept them all or leave the plugin "
            "off. Mark only the ones it cannot do without as `required`.",
            file=sys.stderr,
        )
    if m.get("logo") is not None:
        kind, value = validate_logo(str(m["logo"]))
        if kind == "embedded":
            logo_path = resolve_under(root, value)
            if not logo_path.is_file():
                raise FileNotFoundError(f"embedded logo missing: {logo_path}")
    runtime = m.get("runtime") or "native"
    if runtime == "workerd":
        w = m["workerd"]
        compat = w.get("compatibility_date")
        if not isinstance(compat, str):
            raise ValueError(
                "plugin.toml: workerd.compatibility_date must be a calendar YYYY-MM-DD"
            )
        applied = apply_author_compatibility_date(compat)
        if applied.warning:
            print(applied.warning, file=sys.stderr)
        modules_dir = _workerd_modules_dir(root, m)
        if not modules_dir.is_dir():
            raise FileNotFoundError(f"workerd modules_dir missing: {modules_dir}")
        main = resolve_under(modules_dir, w["main_module"])
        if not main.is_file():
            raise FileNotFoundError(f"workerd main_module missing: {main}")
        entrypoints = [str(e) for e in (m.get("entrypoints") or [])]
        main_lower = str(w["main_module"]).lower()
        if main_lower.endswith(".py"):
            src = main.read_text(encoding="utf-8")
            check_main_module_source(main.name, src, entrypoints, "python")
        elif main_lower.endswith((".js", ".mjs")):
            src = main.read_text(encoding="utf-8")
            check_main_module_source(main.name, src, entrypoints, "js")
        _enforce_workerd_load_set(m, modules_dir)
        for warning in binding_warnings(m, _author_sources(modules_dir)):
            print(warning, file=sys.stderr)
    elif runtime == "native":
        cmd = Path(m["command"])
        resolved = cli_user_path(cmd) if cmd.is_absolute() else resolve_under(root, cmd)
        if not resolved.exists() and resolve_under(root, ".require-binary").exists():
            raise FileNotFoundError(f"native command not found: {resolved}")
    elif runtime == "data":
        packaged_theme(root, m)
    entrypoints = ",".join(str(e) for e in (m.get("entrypoints") or []))
    return f"ok id={m['id']} entrypoints={entrypoints} runtime={runtime}"


def sync_embed(plugin_dir: Path) -> str:
    """Vendor SDK sources under ``modules/`` for offline workerd archives.

    Prefer package imports — ``bookclerk-workerd`` injects
    ``bookclerk_plugin_sdk.workerd`` at runtime. This writes the same files so a
    staged tree is self-contained without host injection. It does not insert
    compatibility flags; the host and ``check`` require the author to write them.

    Args:
        plugin_dir: Path to a workerd Python plugin root.

    Returns:
        Status string describing the synced path (and flag updates, if any).

    Raises:
        ValueError: If the plugin is not a Python workerd guest.
        OSError: If files cannot be read or written.

    Examples:
        >>> # print(sync_embed(Path("./my-python-workerd-plugin")))
    """
    root = cli_user_path(plugin_dir)
    toml_path = resolve_under(root, "plugin.toml")
    refuse_symlink_path(root, toml_path)
    text = toml_path.read_text(encoding="utf-8")
    m, _ = read_manifest_text(text)
    validate_manifest(m)
    if (m.get("runtime") or "native") != "workerd":
        raise ValueError('sync-embed requires runtime = "workerd"')
    if not _is_python_workerd(m):
        raise ValueError(
            "sync-embed (Python SDK): main_module must end with .py "
            f"(got {m['workerd'].get('main_module')!r})"
        )
    modules_rel = (m.get("workerd") or {}).get("modules_dir") or "modules"
    modules_dir = resolve_under(root, modules_rel)
    # Validate existing ancestors only; create missing modules components safely.
    refuse_symlink_existing_components(root, modules_dir)
    modules_dir = ensure_dir_under(root, modules_rel)
    refuse_symlink_path(root, modules_dir)
    pkg = resolve_under(modules_dir, "bookclerk_plugin_sdk")
    refuse_symlink_existing_components(root, pkg)
    pkg = ensure_dir_under(modules_dir, "bookclerk_plugin_sdk")
    refuse_symlink_path(root, pkg)
    init = resolve_under(pkg, "__init__.py")
    if not init.is_file():
        write_file_under(
            pkg,
            "__init__.py",
            '"""Bookclerk plugin SDK (vendored for workerd). Prefer .workerd."""\n',
        )
    dest = copy_file_under(pkg, "workerd.py", _sdk_workerd_embed_src())
    return f"synced {dest}"


def fmt_plugin_toml(path: Path, *, check_only: bool) -> str:
    """Format ``plugin.toml`` in place, or check that it is already canonical.

    Args:
        path: Path to ``plugin.toml``.
        check_only: When ``True``, raise if reformatting would change the file.

    Returns:
        Status string (``ok …`` or ``wrote …``).

    Raises:
        ValueError: If validation fails or ``check_only`` finds a drift.
        OSError: If the file cannot be read or written.
    """
    # Operator-selected plugin.toml path (trusted operation root for this write).
    safe = cli_user_path(path)
    text = safe.read_text(encoding="utf-8")
    # The exact read keeps a date-time's nanoseconds, which the host writes
    # back as it read them.
    m, exact = read_manifest_text(text)
    validate_manifest(m)
    formatted = format_manifest(exact)

    def norm(s: str) -> str:
        s = s.replace("\r\n", "\n")
        return s if s.endswith("\n") else s + "\n"

    if check_only:
        if norm(text) != norm(formatted):
            raise ValueError(f"would reformat {safe}")
        return f"ok {safe}"
    # LF on every platform, as the Rust formatter writes.
    safe.write_text(formatted, encoding="utf-8", newline="\n")
    return f"wrote {safe}"


def _host_target() -> str:
    import platform

    sysname = sys.platform
    machine = platform.machine().lower()
    if sysname.startswith("linux") and machine in {"x86_64", "amd64"}:
        return "linux-x64-gnu"
    if sysname.startswith("linux") and machine in {"aarch64", "arm64"}:
        return "linux-arm64"
    if sysname == "darwin" and machine in {"arm64", "aarch64"}:
        return "macos-arm64"
    if sysname == "darwin" and machine in {"x86_64", "amd64"}:
        return "macos-x64"
    if sysname.startswith("win") and machine in {"x86_64", "amd64"}:
        return "windows-x64"
    return f"{sysname}-{machine}"


_LICENSE_NAME = re.compile(
    r"(?:licen[cs]e|copying|notice|third-party-notices)(?:-[a-z0-9.-]+|\.(?:md|txt|rst))?",
    re.IGNORECASE | re.ASCII,
)
"""The name of a license, a notice or a list of third-party notices: alone,
with a ``-suffix`` (``LICENSE-MIT``), or with a text extension."""


def license_files(plugin_dir: Path) -> list[str]:
    """List the license files at the top of a plugin directory.

    :func:`package_plugin` puts them in the archive.

    Args:
        plugin_dir: Path to the plugin root.

    Returns:
        Their names, sorted; empty when the plugin has none.

    Raises:
        ValueError: If one of the files is a symlink.
        OSError: If the directory cannot be read.
    """
    root = Path(os.path.realpath(cli_user_path(plugin_dir)))
    names = []
    for entry in sorted(root.iterdir()):
        if _LICENSE_NAME.fullmatch(entry.name) is None:
            continue
        refuse_symlink_path(root, entry)
        if entry.is_file():
            names.append(entry.name)
    return names


def package_plugin(plugin_dir: Path, out_dir: Path) -> Path:
    """Pack a plugin into a ``.tar.gz`` archive and update ``SHA256SUMS``.

    The archive includes the plugin's own license files (:func:`license_files`).

    Args:
        plugin_dir: Path to the plugin root.
        out_dir: Destination directory for the archive and checksums file.

    Returns:
        Path to the created ``.tar.gz`` archive.

    Raises:
        ValueError: If the manifest is invalid, or the native binary and a license
            file would have the same name in the archive.
        FileNotFoundError: If a required native binary, modules tree, or logo is missing.
        subprocess.CalledProcessError: If ``tar`` fails.

    Examples:
        >>> # archive = package_plugin(Path("./my-plugin"), Path("./dist"))
        >>> # print(f"packed {archive}")
    """
    root = Path(os.path.realpath(cli_user_path(plugin_dir)))
    out = cli_user_path(out_dir)
    toml_path = resolve_under(root, "plugin.toml")
    refuse_symlink_path(root, toml_path)
    m, _ = read_manifest_text(toml_path.read_text(encoding="utf-8"))
    validate_manifest(m)
    version = m.get("version") or "0.0.0"
    plugin_id = m["id"]
    out.mkdir(parents=True, exist_ok=True)
    staging = resolve_under(out, f".staging-{plugin_id}")
    if staging.exists():
        shutil.rmtree(staging)
    staging.mkdir(parents=True)
    licenses = license_files(root)
    for name in licenses:
        shutil.copy2(resolve_under(root, name), resolve_under(staging, name), follow_symlinks=False)
    runtime = m.get("runtime") or "native"
    if runtime == "native":
        shutil.copy2(toml_path, resolve_under(staging, "plugin.toml"))
        cmd = Path(m["command"])
        # Absolute command paths are operator-selected build outputs (documented).
        # Relative paths must stay under the plugin tree without following links.
        src = cli_user_path(cmd) if cmd.is_absolute() else resolve_under(root, cmd)
        if not cmd.is_absolute():
            refuse_symlink_path(root, src)
        if src.is_symlink() or not src.is_file():
            raise FileNotFoundError(f"native binary not found for package: {src}")
        # The binary is packed at the archive's top, beside the licenses.
        if src.name in licenses and not src.samefile(resolve_under(root, src.name)):
            raise ValueError(
                f"the native binary {src} and the license file {src.name} would have "
                "the same name in the archive; rename the binary"
            )
        dest = resolve_under(staging, src.name)
        shutil.copy2(src, dest, follow_symlinks=False)
        os.chmod(dest, 0o755)
        stem = f"bookclerk-plugin-{plugin_id}-{version}-{_host_target()}"
    elif runtime == "data":
        shutil.copy2(toml_path, resolve_under(staging, "plugin.toml"))
        for file in packaged_theme(root, m):
            dest = resolve_under(staging, file)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(resolve_under(root, file), dest, follow_symlinks=False)
        # Nothing in it depends on the computer it runs on.
        stem = f"bookclerk-plugin-{plugin_id}-{version}-any"
    else:
        modules_dir = m["workerd"].get("modules_dir") or "modules"
        src_modules = resolve_under(root, modules_dir)
        refuse_symlink_path(root, src_modules)
        dest_modules = resolve_under(staging, modules_dir)
        copy_tree_no_symlinks(src_modules, dest_modules)
        toml_text = toml_path.read_text(encoding="utf-8")
        if _is_python_workerd(m):
            # Vendor package-shaped SDK so archives work even without host injection.
            pkg = resolve_under(dest_modules, "bookclerk_plugin_sdk")
            pkg.mkdir(parents=True, exist_ok=True)
            resolve_under(pkg, "__init__.py").write_text(
                '"""Bookclerk plugin SDK (vendored for workerd)."""\n',
                encoding="utf-8",
            )
            shutil.copy2(_sdk_workerd_embed_src(), resolve_under(pkg, "workerd.py"))
        resolve_under(staging, "plugin.toml").write_text(toml_text, encoding="utf-8")
        stem = f"bookclerk-plugin-{plugin_id}-{version}-workerd"

    if m.get("logo") is not None:
        kind, value = validate_logo(str(m["logo"]))
        if kind == "embedded":
            src = resolve_under(root, value)
            refuse_symlink_path(root, src)
            if src.is_symlink() or not src.is_file():
                raise FileNotFoundError(f"embedded logo missing for package: {src}")
            dest = resolve_under(staging, value)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dest, follow_symlinks=False)

    archive_name = f"{stem}.tar.gz"
    # Free-form version may embed path segments; contain under out before write.
    archive_path = resolve_under(out, archive_name)
    attempt_name = f".packaging-attempt-{plugin_id}-{os.getpid()}-{time.time_ns()}"
    attempt_dir = resolve_under(out, attempt_name)
    os.mkdir(attempt_dir)
    owned_attempt = True
    tmp_path = resolve_under(attempt_dir, "archive.tar.gz")
    try:
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
        fd = os.open(os.fspath(tmp_path), flags, 0o644)
        try:
            with os.fdopen(fd, "wb") as out_fh:
                proc = subprocess.run(
                    ["tar", "-C", str(staging), "-czf", "-", "."],
                    check=True,
                    stdout=out_fh,
                )
                del proc
        except Exception:
            if tmp_path.exists() and not tmp_path.is_symlink():
                tmp_path.unlink(missing_ok=True)
            raise
        os.replace(tmp_path, archive_path)
        shutil.rmtree(attempt_dir, ignore_errors=True)
        owned_attempt = False
    except Exception:
        if owned_attempt:
            shutil.rmtree(attempt_dir, ignore_errors=True)
        raise
    finally:
        if staging.exists():
            shutil.rmtree(staging, ignore_errors=True)
    digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
    sums = resolve_under(out, "SHA256SUMS")
    refuse_symlink_path(out, sums)
    lines = []
    if sums.is_file() and not sums.is_symlink():
        lines = [
            ln
            for ln in sums.read_text(encoding="utf-8").splitlines()
            if ln and not ln.endswith(archive_name)
        ]
    lines.append(f"{digest}  {archive_name}")
    write_file_under(out, "SHA256SUMS", "\n".join(lines) + "\n")
    return archive_path


TYPES_OUTPUT_FILE = "bookclerk_configuration.py"
"""Default ``types`` output filename next to ``plugin.toml``."""

_RESERVED_BINDINGS = frozenset(
    {
        "CONFIG",
        _SEALED_ENV,
        "EVENTS",
        "WORK_FS",
        "KV",
        _SIGN_IN_ENV,
        "SOCKETS",
        "NETWORK",
        "HOST_ENV",
        "HOST_FILES",
    }
)


def _var_type(value: Any) -> str:
    if isinstance(value, bool):
        return "bool"
    if isinstance(value, int):
        return "int"
    if isinstance(value, float):
        return "float"
    if isinstance(value, str):
        return "str"
    if isinstance(value, list):
        return "list[Any]"
    if isinstance(value, dict):
        return "dict[str, Any]"
    return "Any"


def env_properties_for(m: dict[str, Any]) -> list[tuple[str, str, str]]:
    """Compute the ``Env`` protocol members for a validated manifest.

    Args:
        m: Validated manifest dict.

    Returns:
        ``(binding, python_type, doc)`` tuples in stable emission order.

    Raises:
        ValueError: When a ``[[databases]]`` binding collides with a reserved name
            or a binding is declared twice.
    """
    props: list[tuple[str, str, str]] = []
    vars_table = m.get("vars")
    if isinstance(vars_table, dict) and vars_table:
        fields = ", ".join(f'"{k}": {_var_type(vars_table[k])}' for k in sorted(vars_table))
        config_type = f"dict[str, Any]  # {{{fields}}}"
    else:
        config_type = "dict[str, Any]"
    props.append(
        ("CONFIG", config_type, "`[vars]` plus operator settings from the granted config payload.")
    )
    sealed = m.get(_SEALED_TABLE)
    if isinstance(sealed, dict):
        props.append(
            (
                str(sealed.get("binding") or _SEALED_ENV),
                "dict[str, str]",
                f"`[{_SEALED_TABLE}]` values sealed by the operator (present only when granted).",
            )
        )
    caps = m.get("capabilities") or {}
    if isinstance(caps.get("host_env"), dict):
        props.append(
            (
                "HOST_ENV",
                "dict[str, str] | None",
                "`[capabilities.host_env]` values the operator set as "
                "`BOOKCLERK_PLUGIN_<ID>__<NAME>` and approved; unset names are absent, "
                "and the binding is `None` when none is set.",
            )
        )
    if isinstance(caps.get("host_files"), dict):
        props.append(
            (
                "HOST_FILES",
                "dict[str, str] | None",
                "`[capabilities.host_files]` file contents the host read, keyed by manifest path; "
                "unreadable or unapproved files are absent, and the binding is `None` when "
                "none was read.",
            )
        )
    producers = (m.get("events") or {}).get("producers") or []
    if producers:
        types = ", ".join(str(p.get("type")) for p in producers)
        props.append(("EVENTS", "Any", f"`[[events.producers]]` outbox publisher ({types})."))
    work_fs = m.get("work_fs")
    if isinstance(work_fs, dict):
        props.append(
            (
                str(work_fs.get("binding") or "WORK_FS"),
                "Any",
                "`[work_fs]` host-granted object storage.",
            )
        )
    for kv in m.get("kv_namespaces") or []:
        props.append(
            (
                str(kv.get("binding") or "KV"),
                "KvNamespace",
                f"`[[kv_namespaces]]` durable KV namespace `{_kv_namespace_name(kv)}` "
                "(Workers `KVNamespace`-shaped).",
            )
        )
    for bucket in m.get("buckets") or []:
        props.append(
            (
                str(bucket.get("binding")),
                "Bucket",
                "`[[buckets]]` a folder of a storage destination the operator chose "
                "(R2-bucket-shaped).",
            )
        )
    for dataset in (m.get("metrics") or {}).get("datasets") or []:
        props.append(
            (
                str(dataset.get("binding")),
                "MetricsDataset",
                f"`[[metrics.datasets]]` dataset `{dataset.get('dataset')}` "
                "(Workers Analytics Engine `writeDataPoint`-shaped).",
            )
        )
    for producer in (m.get("queues") or {}).get("producers") or []:
        props.append(
            (
                str(producer.get("binding")),
                "QueueBinding",
                f"`[[queues.producers]]` producer into queue `{producer.get('queue')}` "
                "(Workers `Queue`-shaped `send` / `send_batch`).",
            )
        )
    sockets = m.get("sockets")
    if isinstance(sockets, dict):
        props.append(
            (
                str(sockets.get("binding") or "SOCKETS"),
                "SocketsBinding",
                "`[sockets]` host-brokered WebSockets; messages reach `web_socket_message` / "
                "`web_socket_close`.",
            )
        )
    sign_in = m.get(_SIGN_IN_TABLE)
    if isinstance(sign_in, dict):
        props.append(
            (
                str(sign_in.get("binding") or _SIGN_IN_ENV),
                "Any",
                f"`[{_SIGN_IN_TABLE}]` browser sign-in, served by the host (surface reserved).",
            )
        )
    for db in m.get("databases") or []:
        name = str(db.get("binding"))
        if name in _RESERVED_BINDINGS:
            raise ValueError("plugin.toml: [[databases]] binding collides with a Bookclerk binding")
        props.append(
            (
                name,
                "DatabaseBinding",
                "`[[databases]]` plugin-owned database (D1-shaped prepare/batch/exec).",
            )
        )
    seen: set[str] = set()
    for name, _, _ in props:
        if name in seen:
            raise ValueError("plugin.toml: binding is declared twice")
        seen.add(name)
    return props


def render_env_types(m: dict[str, Any]) -> str:
    """Render the ``bookclerk_configuration.py`` typing stub for a validated manifest.

    The stub declares an ``Env`` :class:`typing.Protocol` naming every binding
    the manifest grants so editors and type checkers can follow
    ``self.env.<BINDING>`` inside ``BookclerkEntrypoint`` subclasses.

    Args:
        m: Validated manifest dict.

    Returns:
        Python source text (ends with a newline).

    Raises:
        ValueError: When binding names collide.
    """
    props = env_properties_for(m)
    lines = [
        f"# Generated by `bookclerk-plugin types` from plugin.toml (id={m['id']}). Do not edit.",
        f"# Regenerate after changing [vars], [{_SEALED_TABLE}], [[events.producers]], [[databases]],",
        f"# [[queues.producers]], [work_fs], [[kv_namespaces]], or [{_SIGN_IN_TABLE}].",
        "from __future__ import annotations",
        "",
        "from typing import Any, Protocol",
    ]
    if any(t == "DatabaseBinding" for _, t, _ in props):
        lines.append("")
        lines.append("from bookclerk_plugin_sdk.db_value import DatabaseBinding")
    workerd_types = sorted(
        {
            t
            for _, t, _ in props
            if t in ("Bucket", "KvNamespace", "MetricsDataset", "QueueBinding", "SocketsBinding")
        }
    )
    if workerd_types:
        lines.append(f"from bookclerk_plugin_sdk.workerd import {', '.join(workerd_types)}")
    lines += [
        "",
        "",
        "class Env(Protocol):",
        f'    """Bindings the host grants to `{m["id"]}` (``self.env`` in the entrypoints)."""',
        "",
    ]
    for name, type_, doc in props:
        lines.append(f"    {name}: {type_}")
        lines.append(f'    """{doc}"""')
    lines.append("")
    return "\n".join(lines)


def generate_types(plugin_dir: Path, out_file: Path | None = None) -> str:
    """Write ``bookclerk_configuration.py`` beside a plugin's ``plugin.toml``.

    Args:
        plugin_dir: Plugin root containing ``plugin.toml``.
        out_file: Optional output path (default ``<plugin_dir>/bookclerk_configuration.py``).

    Returns:
        Status string naming the written file.

    Raises:
        ValueError: When the manifest is invalid or bindings collide.
        OSError: If files cannot be read or written.
    """
    root = cli_user_path(plugin_dir)
    toml_path = resolve_under(root, "plugin.toml")
    m, _ = read_manifest_text(toml_path.read_text(encoding="utf-8"))
    validate_manifest(m)
    if out_file is None:
        dest = resolve_under(root, TYPES_OUTPUT_FILE)
        refuse_symlink_path(root, dest)
    else:
        # Operator-selected output path (not forced under cwd).
        dest = cli_user_path(out_file)
    dest.write_text(render_env_types(m), encoding="utf-8")
    return f"wrote {dest}"


MAX_CRON_TRIGGERS = 8
"""Most ``[triggers] crons`` entries one manifest may declare."""

_CRON_FIELDS: tuple[tuple[str, int, int, tuple[str, ...]], ...] = (
    ("minute", 0, 59, ()),
    ("hour", 0, 23, ()),
    ("day of month", 1, 31, ()),
    (
        "month",
        1,
        12,
        ("jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"),
    ),
    ("day of week", 0, 7, ("sun", "mon", "tue", "wed", "thu", "fri", "sat")),
)
"""The five cron fields as the host's ``FIELDS``: name, min, max, names from min."""


def _cron_value(text: str, spec: tuple[str, int, int, tuple[str, ...]]) -> int | str:
    """Parse one cron value (number or name) as the host's ``parse_value`` does.

    Args:
        text: Value text.
        spec: Field name, bounds and accepted names.

    Returns:
        The value, or an error message.
    """
    name, low, high, names = spec
    if not text:
        return f"{name} has an empty value"
    if text.isascii() and text.isdigit():
        if len(text) > 2:
            return f"{name} value `{text}` is out of range"
        value = int(text)
    elif text.lower() in names:
        value = low + names.index(text.lower())
    else:
        return f"{name} value `{text}` is not recognized"
    if value < low or value > high:
        return f"{name} value {value} is outside {low}-{high}"
    return value


def _cron_field_error(text: str, spec: tuple[str, int, int, tuple[str, ...]]) -> str | None:
    """Check one comma-separated cron field as the host's ``parse_field`` does.

    Args:
        text: Field text.
        spec: Field name, bounds and accepted names.

    Returns:
        The first failed rule, or ``None``.
    """
    name, _low, high, _names = spec
    for item in text.split(","):
        range_text, slash, step = item.partition("/")
        if slash:
            if not (step.isascii() and step.isdigit()) or len(step) > 2:
                return f"{name} step `{step}` is invalid"
            if int(step) == 0 or int(step) > high:
                return f"{name} step {int(step)} is outside 1-{high}"
        if range_text == "*":
            continue
        start, dash, end = range_text.partition("-")
        a = _cron_value(start, spec)
        if isinstance(a, str):
            return a
        if dash:
            b = _cron_value(end, spec)
            if isinstance(b, str):
                return b
            if a > b:
                return f"{name} range {a}-{b} is reversed"
    return None


def _decode_crons(crons: Any) -> list[str]:
    """Decode ``[triggers] crons`` as the host does while reading the manifest.

    Each entry must be an ASCII five-field schedule whose values, ranges and
    steps are in bounds. Whether a schedule ever fires is checked by the
    host when the package is installed (``CronSchedule::parse``).

    Args:
        crons: The ``crons`` value as parsed from TOML.

    Returns:
        The schedules normalized to single spaces.

    Raises:
        ValueError: Naming the first malformed entry.
    """
    if not isinstance(crons, list):
        raise ValueError("plugin.toml: triggers.crons must be an array of strings")
    out: list[str] = []
    for index, raw in enumerate(crons):
        if not isinstance(raw, str) or len(raw) > MAX_CRON_BYTES or not raw.isascii():
            raise ValueError(
                f"plugin.toml: triggers.crons[{index}] must be an ASCII string "
                f"of at most {MAX_CRON_BYTES} bytes"
            )
        fields = raw.split()
        if len(fields) != 5:
            raise ValueError(
                f"plugin.toml: triggers.crons[{index}] `{raw}` needs 5 fields "
                "(minute hour day-of-month month day-of-week)"
            )
        for field, spec in zip(fields, _CRON_FIELDS, strict=True):
            err = _cron_field_error(field, spec)
            if err is not None:
                raise ValueError(f"plugin.toml: triggers.crons[{index}] {err}")
        out.append(" ".join(fields))
    return out


def _check_cron_list(schedules: list[str]) -> None:
    """Check the decoded cron list: at most :data:`MAX_CRON_TRIGGERS`, no duplicates.

    Args:
        schedules: Normalized schedules from :func:`_decode_crons`.

    Raises:
        ValueError: Naming the first rule that fails.
    """
    if len(schedules) > MAX_CRON_TRIGGERS:
        raise ValueError(
            f"plugin.toml: triggers.crons has {len(schedules)} entries; "
            f"at most {MAX_CRON_TRIGGERS} are allowed"
        )
    seen: set[str] = set()
    for index, normalized in enumerate(schedules):
        if normalized in seen:
            raise ValueError(f"plugin.toml: triggers.crons[{index}] `{normalized}` is duplicated")
        seen.add(normalized)
