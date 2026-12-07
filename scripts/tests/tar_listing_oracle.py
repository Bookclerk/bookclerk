#!/usr/bin/env python3
"""Oracle for the diagnostics Worker's tar reader (``tar-reader.ts``).

``tools/diagnostics-collector/tar-reader.fuzz.test.ts`` lists every seed
archive and every mutation of one with the TypeScript reader and with
Python's ``tarfile``, and requires the same members whenever the TypeScript
reader accepts an archive. Each line of stdin is the standard base64 of one
tar archive; each line of stdout is its answer:

- ``{"members": [{"name", "type", "size", "linkname", "offset"}, ...]}``
  from ``tarfile.open(mode="r:")``, with ``type`` the type flag as one
  character and ``offset`` the member's ``offset_data``;
- ``{"error": "<exception class>"}`` when ``tarfile`` refuses the archive.
"""

from __future__ import annotations

import base64
import io
import json
import sys
import tarfile


def _list(data: bytes) -> dict[str, object]:
    """Lists one archive the way the TypeScript reader reports it."""
    try:
        with tarfile.open(
            fileobj=io.BytesIO(data),
            mode="r:",
            encoding="utf-8",
            errors="surrogateescape",
        ) as archive:
            members = archive.getmembers()
    except Exception as error:  # noqa: BLE001 - every refusal is an answer
        return {"error": type(error).__name__}
    return {
        "members": [
            {
                "name": m.name,
                "type": m.type.decode("latin-1"),
                "size": m.size,
                "linkname": m.linkname,
                "offset": m.offset_data,
            }
            for m in members
        ]
    }


def main() -> None:
    """Answers one line per input line."""
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        answer = _list(base64.b64decode(line))
        sys.stdout.write(json.dumps(answer) + "\n")


if __name__ == "__main__":
    main()
