#!/usr/bin/env python3
"""Gathers what one release ships into a folder, ready to attach to it.

``release_assets.py --version 1.2.3 --from <folder> --to <empty folder>``
looks through ``<folder>`` (the workflow artifacts of
``desktop-packages.yml``) for exactly one file of every kind a release has,
copies each, writes each platform's bill of materials beside them as
``bookclerk-<version>-<target>.cdx.json``, and lists the digest of every file
in ``SHA256SUMS``. With ``--images``, the digests of the container images that
were tested go in as ``bookclerk-<version>-images.json``, so that publishing
tags those and no others. ``sha256sum --check SHA256SUMS`` verifies a download.

It fails, and leaves no ``SHA256SUMS``, when a file is missing, doubled, empty,
of another version or unexpected, so a release is never half of one.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import sys
import tarfile
import zipfile
from pathlib import Path

#: The checksum list's name.
SUMS = "SHA256SUMS"

#: The bill of materials' name in a platform archive.
SBOM = "SBOM.cdx.json"

#: Largest bill of materials read from an archive, in bytes.
MAX_SBOM = 64 << 20

#: What a release ships: a name for each kind, and the file name it has, with
#: ``{version}`` for the release's version.
KINDS: dict[str, str] = {
    "desktop app for Debian and Ubuntu": r"Bookclerk_{version}_amd64\.deb",
    "desktop AppImage": r"Bookclerk_{version}_amd64\.AppImage",
    "desktop installer for Windows": r"Bookclerk_{version}_x64-setup\.exe",
    "desktop disk image for macOS": r"Bookclerk_{version}_aarch64\.dmg",
    "server for Debian and Ubuntu": r"bookclerk-server_{version}_amd64\.deb",
    "platform archive for Linux": r"bookclerk-platform-{version}-(?P<target>linux-x64-gnu)\.tar\.gz",
    "platform archive for macOS": r"bookclerk-platform-{version}-(?P<target>macos-arm64)\.tar\.gz",
    "platform archive for Windows": r"bookclerk-platform-{version}-(?P<target>windows-x64)\.zip",
}

#: A release's version: three numbers, as ``image_release_tags.py`` accepts.
VERSION = re.compile(r"(0|[1-9][0-9]{0,8})(\.(0|[1-9][0-9]{0,8})){2}", re.ASCII)


#: The images a release tags, as repository names under ``ghcr.io/<owner>/``.
IMAGES = ("bookclerk", "bookclerk-demo", "bookclerk-dev")


class ReleaseAssetsError(Exception):
    """The files are not one complete release."""


def select(names: list[str], version: str) -> dict[str, str]:
    """Returns the file name of each kind in ``KINDS``.

    # Arguments
    * ``names``: every file name found, without folders.
    * ``version``: the release's version, such as ``1.2.3``.

    # Errors
    ``ReleaseAssetsError`` when a kind has no file or two, or a file is of no
    kind.
    """
    if VERSION.fullmatch(version) is None:
        raise ReleaseAssetsError(f"not a release version: {version!r}")
    chosen: dict[str, str] = {}
    problems: list[str] = []
    left = list(names)
    for kind, pattern in KINDS.items():
        expression = pattern.replace("{version}", re.escape(version))
        found = [name for name in names if re.fullmatch(expression, name, re.ASCII)]
        left = [name for name in left if name not in found]
        if len(found) == 1:
            chosen[kind] = found[0]
        else:
            problems.append(f"{kind}: {'none' if not found else 'more than one'} of version {version}")
    problems += [f"unexpected file: {name}" for name in sorted(left)]
    if problems:
        raise ReleaseAssetsError("; ".join(problems))
    return chosen


def bill_of_materials(archive: Path) -> bytes:
    """Returns the bill of materials in a platform archive.

    # Errors
    ``ReleaseAssetsError`` when it is missing, too large or no CycloneDX file.
    """
    raw = b""
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as packed:
            for entry in packed.infolist():
                if len(Path(entry.filename).parts) <= 2 and Path(entry.filename).name == SBOM and entry.file_size <= MAX_SBOM:
                    raw = packed.read(entry)
    else:
        with tarfile.open(archive, "r:gz") as packed_tar:
            for member in packed_tar:
                if len(Path(member.name).parts) <= 2 and Path(member.name).name == SBOM and member.size <= MAX_SBOM:
                    file = packed_tar.extractfile(member)
                    raw = file.read() if file is not None else b""
                    break
    try:
        document = json.loads(raw)
    except ValueError as err:
        raise ReleaseAssetsError(f"{archive.name} has no readable {SBOM}") from err
    if not isinstance(document, dict) or document.get("bomFormat") != "CycloneDX" or not document.get("components"):
        raise ReleaseAssetsError(f"{archive.name}: {SBOM} is no bill of materials")
    return raw


def image_list(raw: str) -> bytes:
    """Returns the content of the image list for ``{"<repository>": "sha256:…"}``.

    # Arguments
    * ``raw``: the JSON text the images' check wrote.

    # Errors
    ``ReleaseAssetsError`` when it is not one digest for each of ``IMAGES``,
    all of one owner on ``ghcr.io``.
    """
    try:
        images = json.loads(raw)
    except ValueError as err:
        raise ReleaseAssetsError("the image digests are not JSON") from err
    if not isinstance(images, dict):
        raise ReleaseAssetsError("the image digests are not an object")
    owners = set()
    for repository, value in images.items():
        name = re.fullmatch(r"ghcr\.io/([a-z0-9-]+)/([a-z-]+)", repository, re.ASCII)
        if name is None or not isinstance(value, str) or re.fullmatch(r"sha256:[0-9a-f]{64}", value, re.ASCII) is None:
            raise ReleaseAssetsError(f"not an image digest: {repository!r}: {value!r}")
        owners.add(name[1])
    if len(owners) != 1 or sorted(repository.rsplit("/", 1)[1] for repository in images) != sorted(IMAGES):
        raise ReleaseAssetsError(f"the image digests are not those of {', '.join(IMAGES)}")
    return (json.dumps(images, indent=2, sort_keys=True) + "\n").encode()


def digest(path: Path) -> str:
    """Returns a file's SHA-256 as hex digits."""
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def assemble(source: Path, target: Path, version: str, images: str | None = None) -> list[str]:
    """Copies a release's files into ``target`` and returns the lines of its checksum list.

    # Arguments
    * ``source``: folder searched, with its subfolders.
    * ``target``: folder to fill; it must be empty or missing.
    * ``version``: the release's version.
    * ``images``: the tested images' digests as JSON; ``None`` leaves their
      list out, which only a rehearsal does.

    # Errors
    ``ReleaseAssetsError`` when the files are not one complete release, or
    ``target`` holds something.
    """
    listed = None if images is None else image_list(images)
    files = [path for path in sorted(source.rglob("*")) if path.is_file()]
    chosen = set(select([path.name for path in files], version).values())
    empty = [path.name for path in files if path.stat().st_size == 0]
    if empty:
        raise ReleaseAssetsError(f"empty: {', '.join(empty)}")
    target.mkdir(parents=True, exist_ok=True)
    if any(target.iterdir()):
        raise ReleaseAssetsError(f"{target} is not empty")
    for path in files:
        if path.name in chosen:
            shutil.copyfile(path, target / path.name)
    for pattern in KINDS.values():
        match = next(filter(None, (re.fullmatch(pattern.replace("{version}", re.escape(version)), n) for n in chosen)))
        if "target" in match.groupdict():
            name = f"bookclerk-{version}-{match['target']}.cdx.json"
            (target / name).write_bytes(bill_of_materials(target / match[0]))
    if listed is not None:
        (target / f"bookclerk-{version}-images.json").write_bytes(listed)
    lines = [f"{digest(path)}  {path.name}" for path in sorted(target.iterdir())]
    (target / SUMS).write_text("".join(f"{line}\n" for line in lines), encoding="utf-8")
    return lines


def main() -> int:
    """Reads the command line and returns the exit status."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n", 1)[0])
    parser.add_argument("--version", required=True)
    parser.add_argument("--from", dest="source", type=Path, required=True)
    parser.add_argument("--to", dest="target", type=Path, required=True)
    parser.add_argument("--images", help="the tested images' digests, as JSON")
    args = parser.parse_args()
    try:
        lines = assemble(args.source, args.target, args.version, args.images)
    except (ReleaseAssetsError, OSError, tarfile.TarError, zipfile.BadZipFile) as err:
        print(f"::error::release files: {err}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
