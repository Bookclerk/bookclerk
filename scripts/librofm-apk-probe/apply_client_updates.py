#!/usr/bin/env python3
"""Apply APK-probe suggested constants onto crates/bookclerk-plugins/optional/source-libro/src/client.ts.

Reads artifacts/librofm-apk-probe/report.json (or --report) and rewrites the
tracked `export const NAME = "...";` lines in the guest's TypeScript client and
in the module it compiles to (`modules/client.js`, which CI checks against the
source). Does not touch CLIENT_ID.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from constants import UnsafeConstant, check_constant  # noqa: E402

CONST_LINE_RE = re.compile(
    r'^(export\s+const\s+(?P<name>DEFAULT_BASE_URL|OAUTH_TOKEN_PATH|LIBRARY_PATH|'
    r'DOWNLOAD_MANIFEST_PATH|PACKAGED_M4B_PATH|APP_VER|USER_AGENT_VALUE)\s*=\s*)'
    r'"(?P<value>[^"]*)"(\s*;)',
    re.MULTILINE,
)


def suggested_from_report(report: dict) -> dict[str, str]:
    apk = report["apk"]
    tracked = apk.get("absolute_tracked_paths") or {}
    out: dict[str, str] = {}
    if apk.get("base_url"):
        out["DEFAULT_BASE_URL"] = apk["base_url"]
    if apk.get("oauth_token_path"):
        out["OAUTH_TOKEN_PATH"] = apk["oauth_token_path"]
    if tracked.get("library"):
        out["LIBRARY_PATH"] = tracked["library"]
    if tracked.get("download-manifest"):
        out["DOWNLOAD_MANIFEST_PATH"] = tracked["download-manifest"]
    if tracked.get("audiobooks/{isbn}/packaged_m4b"):
        out["PACKAGED_M4B_PATH"] = tracked["audiobooks/{isbn}/packaged_m4b"]
    if apk.get("version_name"):
        out["APP_VER"] = apk["version_name"]
    if apk.get("okhttp_user_agent"):
        out["USER_AGENT_VALUE"] = apk["okhttp_user_agent"]
    return out


def rewrite(client_file: Path, updates: dict[str, str]) -> tuple[str, list[str]]:
    """The file's text with the tracked constants rewritten, and what changed.

    Raises:
        UnsafeConstant: When a new value may not be written (``constants.py``).
    """
    text = client_file.read_text(encoding="utf-8")
    changed: list[str] = []

    def repl(match: re.Match[str]) -> str:
        name = match.group("name")
        old = match.group("value")
        if name not in updates or updates[name] == old:
            return match.group(0)
        try:
            check_constant(old, updates[name])
        except UnsafeConstant as err:
            raise UnsafeConstant(f"{name}: {err}: {updates[name]!r}") from err
        changed.append(f"{name}: {old!r} -> {updates[name]!r}")
        # group(1) is the `export const NAME = ` prefix (includes named name group).
        return f'{match.group(1)}"{updates[name]}";'

    new_text, n = CONST_LINE_RE.subn(repl, text)
    if n == 0:
        raise RuntimeError(f"no tracked const lines matched in {client_file}")
    return new_text, changed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parents[2],
    )
    parser.add_argument("--report", type=Path, default=None)
    args = parser.parse_args(argv)

    report_path = args.report or (
        args.repo_root / "artifacts/librofm-apk-probe/report.json"
    )
    guest = args.repo_root / "crates/bookclerk-plugins/optional/source-libro"
    client_ts = guest / "src/client.ts"
    module_js = guest / "modules/client.js"
    if not report_path.exists():
        print(f"error: missing report {report_path}", file=sys.stderr)
        return 2
    for path in (client_ts, module_js):
        if not path.exists():
            print(f"error: missing {path}", file=sys.stderr)
            return 2

    report = json.loads(report_path.read_text(encoding="utf-8"))
    updates = suggested_from_report(report)
    suggested_path = report_path.parent / "suggested_constants.json"
    suggested_path.write_text(json.dumps(updates, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"suggested": updates}, indent=2))

    # Both files change together or not at all: a module that drifted from
    # its source is refused before anything is written.
    try:
        client_text, changed = rewrite(client_ts, updates)
        module_text, module_changed = rewrite(module_js, updates)
    except UnsafeConstant as err:
        print(f"error: refusing to write {err}", file=sys.stderr)
        return 2
    if module_changed != changed:
        print(f"error: {module_js} differs from {client_ts}; rebuild the guest", file=sys.stderr)
        return 2
    if not changed:
        print("No client.ts changes needed.")
        return 0
    client_ts.write_text(client_text, encoding="utf-8")
    module_js.write_text(module_text, encoding="utf-8")
    print("Updated client.ts and modules/client.js:")
    for line in changed:
        print(f"  - {line}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
