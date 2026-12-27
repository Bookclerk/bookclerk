"""Checks a client constant read from an APK before it is written into code.

The probe jobs run downloaded tools over a third-party APK, and the job that
opens the fix pull request takes their report as data
(docs/contributing/automation.md#where-the-app-key-may-be-used). A value that
passes here can only ever be the inside of the string literal it replaces, or
of the backticks around it in a doc comment, and never moves the client to
another site.
"""

from __future__ import annotations

import re
import urllib.parse

#: Longest constant accepted, characters (paths, versions and user agents are
#: far shorter).
MAX_CONSTANT_CHARS = 256

#: Every character a path, URL, version or user agent here needs. No quotes,
#: backslash, backtick, line break or ``*``, so a value can end neither a
#: string literal nor a comment.
SAFE_CONSTANT = re.compile(rf"[A-Za-z0-9 ._~:/?@&+,;=()%{{}}-]{{1,{MAX_CONSTANT_CHARS}}}", re.ASCII)

#: A lowercase hostname of at least two labels.
HOSTNAME = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}", re.ASCII)


class UnsafeConstant(ValueError):
    """A suggested value that must not be written; a person has to look."""


def _https_host(value: str) -> str:
    """The host of an ``https`` URL with no credentials or port.

    Raises:
        UnsafeConstant: For anything else.
    """
    host, _, _ = value.removeprefix("https://").partition("/")
    if not value.startswith("https://") or not HOSTNAME.fullmatch(host):
        raise UnsafeConstant("not an https URL with a plain host")
    try:
        parsed = urllib.parse.urlsplit(value).netloc
    except ValueError as err:
        raise UnsafeConstant("not a URL") from err
    if parsed != host:
        raise UnsafeConstant("not an https URL with a plain host")
    return host


def check_constant(old: str, new: object) -> str:
    """Checks that ``new`` may replace the constant ``old``.

    Args:
        old: The value in the client today.
        new: The value the report suggests.

    Returns:
        ``new``.

    Raises:
        UnsafeConstant: When ``new`` is not a string of ``SAFE_CONSTANT``
            characters; when ``old`` is a URL and ``new`` is not an
            ``https`` URL on the same site (the last two labels of the
            host); when ``old`` is a path and ``new`` is not one; or when
            ``old`` is neither and ``new`` is one of them.
    """
    if not isinstance(new, str) or not SAFE_CONSTANT.fullmatch(new):
        raise UnsafeConstant("holds a character no constant needs, or is empty or too long")
    if old.startswith("https://"):
        if _https_host(old).split(".")[-2:] != _https_host(new).split(".")[-2:]:
            raise UnsafeConstant("moves to another site")
    elif old.startswith("/"):
        # `//host` after a base URL's origin would name another host.
        if not new.startswith("/") or new.startswith("//"):
            raise UnsafeConstant("not an absolute path")
    elif "://" in new or new.startswith("/"):
        raise UnsafeConstant("not the kind of value it replaces")
    return new
