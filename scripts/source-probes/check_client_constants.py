#!/usr/bin/env python3
"""Assert reverse-engineered client constants still match probe expectations.

Reads path/URL string literals from the store clients and fails if the probe
contract drifts (catch rename/typo before CI live smoke).
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

CONTRACTS = {
    "graphicaudio": {
        "client": ROOT / "crates/bookclerk-plugins/optional/source-graphicaudio/src/client.ts",
        "must_contain": [
            "https://www.graphicaudio.net/access",
            "/activation/login",
            "/activation/remove",
            "/api/products",
            "/api/links",
        ],
        "magento": ROOT / "crates/bookclerk-plugins/optional/source-graphicaudio/src/magento.ts",
        "magento_must_contain": [
            "https://www.graphicaudio.net",
            "/downloadable/customer/products/",
            "/library/index/content_library",
        ],
    },
    "chirp": {
        "client": ROOT / "crates/bookclerk-plugins/optional/source-chirp/src/client.ts",
        # The guest's GraphQL operation documents.
        "also": [ROOT / "crates/bookclerk-plugins/optional/source-chirp/src/queries.ts"],
        "must_contain": [
            "https://api.chirpbooks.com/api/graphql",
            "mutation signIn",
            "AndroidCurrentUserAudiobooks",
            "AndroidSingleAudiobook",
            "CHIRP_AUDIO",
        ],
    },
}


def check_source(name: str) -> list[str]:
    cfg = CONTRACTS[name]
    errors: list[str] = []
    text = cfg["client"].read_text(encoding="utf-8")
    searched = "\n".join([text, *(p.read_text(encoding="utf-8") for p in cfg.get("also", []))])
    for needle in cfg["must_contain"]:
        if needle not in searched:
            errors.append(f"{name}: missing in {cfg['client'].name}: {needle!r}")
    if "magento" in cfg:
        mtext = cfg["magento"].read_text(encoding="utf-8")
        for needle in cfg["magento_must_contain"]:
            if needle not in mtext:
                errors.append(f"{name}: missing in {cfg['magento'].name}: {needle!r}")
    # Const sanity: LOGIN_PATH style assignments (Rust `pub const` or
    # TypeScript `export const`) should be non-empty string literals.
    for match in re.finditer(
        r'(?:pub|export) const ([A-Z0-9_]+)\s*(?::\s*&str\s*)?=\s*"([^"]*)"', text
    ):
        ident, value = match.group(1), match.group(2)
        if not value:
            errors.append(f"{name}: empty const {ident}")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--sources",
        default="graphicaudio,chirp",
        help="Comma-separated sources to check",
    )
    args = parser.parse_args()
    sources = [s.strip() for s in args.sources.split(",") if s.strip()]
    errors: list[str] = []
    for source in sources:
        if source not in CONTRACTS:
            errors.append(f"unknown source {source!r}")
            continue
        errors.extend(check_source(source))
    if errors:
        print("client constant contract failures:")
        for err in errors:
            print(f"  - {err}")
        return 1
    print(f"ok — checked {', '.join(sources)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
