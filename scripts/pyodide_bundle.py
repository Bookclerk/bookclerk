#!/usr/bin/env python3
"""Finds the Pyodide bundle a workerd release loads for Python isolates.

workerd names its Pyodide runtime bundles
``pyodide_<version>_<date>_<backport>.capnp.bin``. Which backport a release
wants is compiled into it, and its source tree lists the bundles with their
digests in ``build/python_metadata.bzl``. ``bump-workerd-pin.py`` reads that
file at the release's tag, so the bundle pin moves together with the workerd
pin instead of leaving Python plugins unable to start.

The file comes from another repository, so it is read here, sans-IO, as
untrusted input: it is parsed as a syntax tree, never run, and only a plain
file name and a sha256 come out of it.
"""

from __future__ import annotations

import ast
import base64
import binascii
import re
import warnings

#: Path of the bundle list inside the workerd source tree.
METADATA_PATH = "build/python_metadata.bzl"

#: Largest bundle list read, in bytes; the real one is about 10 KiB.
MAX_METADATA_BYTES = 256 * 1024

#: A bundle file name: the Pyodide version, the bundle date and the backport.
BUNDLE_FILE = re.compile(
    r"pyodide_([0-9][0-9A-Za-z.]{0,31})_([0-9]{4}-[0-9]{2}-[0-9]{2})_([0-9]{1,6})\.capnp\.bin",
    re.ASCII,
)

#: A backport number as the bundle list writes it.
BACKPORT = re.compile(r"[0-9]{1,6}", re.ASCII)


class PyodideBundleError(ValueError):
    """The bundle list does not name one usable bundle."""


def _entries(raw: bytes) -> list[dict[str, str]]:
    """Returns the string fields of every dictionary written in ``raw``.

    # Arguments
    * ``raw``: the bundle list, as bytes.

    # Returns
    One mapping for each dictionary, holding only the entries whose key and
    value are both plain strings.

    # Errors
    ``PyodideBundleError`` when ``raw`` is too long, is not UTF-8, cannot be
    parsed, or repeats a key inside one dictionary.
    """
    if len(raw) > MAX_METADATA_BYTES:
        raise PyodideBundleError("bundle list too long")
    try:
        with warnings.catch_warnings():
            # An odd escape in the list is not worth a line in the bump's log.
            warnings.simplefilter("ignore")
            tree = ast.parse(raw.decode("utf-8"))
        nodes = [node for node in ast.walk(tree) if isinstance(node, ast.Dict)]
    except (SyntaxError, ValueError, RecursionError, MemoryError) as err:
        raise PyodideBundleError("bundle list cannot be parsed") from err
    entries = []
    for node in nodes:
        fields: dict[str, str] = {}
        seen: set[str] = set()
        for key, value in zip(node.keys, node.values):
            if not isinstance(key, ast.Constant) or not isinstance(key.value, str):
                continue
            if key.value in seen:
                raise PyodideBundleError("bundle list repeats a key")
            seen.add(key.value)
            if isinstance(value, ast.Constant) and isinstance(value.value, str):
                fields[key.value] = value.value
        entries.append(fields)
    return entries


def _sha256_hex(integrity: str) -> str:
    """Returns the hex digest of a ``sha256-<base64>`` integrity value.

    # Arguments
    * ``integrity``: the value from the bundle list.

    # Returns
    64 lowercase hex digits.

    # Errors
    ``PyodideBundleError`` when the value is anything else.
    """
    algorithm, dash, encoded = integrity.partition("-")
    try:
        digest = base64.b64decode(encoded, validate=True)
    except (binascii.Error, ValueError) as err:
        raise PyodideBundleError("bundle integrity is not base64") from err
    if algorithm != "sha256" or not dash or len(digest) != 32:
        raise PyodideBundleError("bundle integrity is not a sha256")
    if base64.b64encode(digest).decode("ascii") != encoded:
        raise PyodideBundleError("bundle integrity is not canonical base64")
    return digest.hex()


def pyodide_bundle(raw: bytes, current_file: str) -> dict[str, str]:
    """Returns the pin of the bundle that replaces ``current_file``.

    Plugins stay on the Pyodide version and date they have; only the backport
    and its digest move with the workerd release.

    # Arguments
    * ``raw``: ``build/python_metadata.bzl`` at the new release's tag.
    * ``current_file``: the bundle file pinned now.

    # Returns
    The ``pyodide_bundle`` object of ``workerd-pin.json``: ``file`` and
    ``sha256_hex``.

    # Errors
    ``PyodideBundleError`` when ``current_file`` is not a bundle name, or
    ``raw`` cannot be read or does not list exactly one bundle with the same
    Pyodide version and date, a numeric backport and a sha256.
    """
    current = BUNDLE_FILE.fullmatch(current_file)
    if current is None:
        raise PyodideBundleError("the pinned bundle has an unknown file name")
    version, date, _ = current.groups()
    matches = [
        entry
        for entry in _entries(raw)
        if entry.get("pyodide_version") == version and entry.get("pyodide_date") == date
    ]
    if len(matches) != 1:
        raise PyodideBundleError(
            f"expected one Pyodide {version} ({date}) bundle, found {len(matches)}"
        )
    backport = matches[0].get("backport", "")
    if BACKPORT.fullmatch(backport) is None:
        raise PyodideBundleError("bundle backport is not a number")
    return {
        "file": f"pyodide_{version}_{date}_{backport}.capnp.bin",
        "sha256_hex": _sha256_hex(matches[0].get("integrity", "")),
    }
