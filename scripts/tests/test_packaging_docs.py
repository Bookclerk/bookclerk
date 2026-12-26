#!/usr/bin/env python3
"""Checks that the packaging and installing pages name things that exist.

Run with ``python3 scripts/tests/test_packaging_docs.py`` from the repository
root. In each page of ``PAGES``, every repository path, ``cargo`` alias,
``bookclerk`` command with its options, package file name and workflow input
must be real. The commands come from the generated CLI reference, which a Rust
test keeps current. Links are checked by the docs build.
"""

from __future__ import annotations

import re
import sys
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import release_assets  # noqa: E402

#: The pages somebody packages, installs, updates or removes Bookclerk by.
PAGES = (
    "docs/server/install.md",
    "docs/server/operations.md",
    "docs/server/backups.md",
    "docs/contributing/packaging.md",
    "docs/contributing/licensing.md",
)

#: Folders of the repository a page names files in.
TOP = r"(?:\.github|\.devcontainer|config|crates|docs|packaging|schema|scripts|tools|ui)"

#: Old names the CLI still answers to, which its reference leaves out.
HIDDEN = {"migrate import", "copydb"}

#: Cargo's own commands that the pages use.
CARGO = {"add", "build", "install", "metadata", "publish", "run", "test", "tree"}


def code(text: str) -> list[str]:
    """Returns the code in a page: each inline span, and each line of its shell blocks.

    A line that ends in a backslash is joined with the next.
    """
    blocks = re.findall(r"^ *```(?:sh|bash)\n(.*?)^ *```", text, re.MULTILINE | re.DOTALL)
    lines = [line.strip() for block in blocks for line in block.replace("\\\n", " ").splitlines()]
    prose = re.sub(r"^ *```.*?^ *```", "", text, flags=re.MULTILINE | re.DOTALL)
    return lines + [" ".join(span.split()) for span in re.findall(r"`([^`]+)`", prose)]


def cli_commands() -> dict[str, set[str]]:
    """Returns every ``bookclerk`` command and its options, from the CLI reference."""
    text = (ROOT / "docs/server/cli-reference.md").read_text(encoding="utf-8")
    common = set(re.findall(r"^- .*?`(?:-\w, )?(--[a-z-]+)", text.split("## Commands")[0], re.MULTILINE))
    commands: dict[str, set[str]] = {}
    for part in re.split(r"^#{2,} `bookclerk ", text, flags=re.MULTILINE)[1:]:
        name, _, body = part.partition("`")
        commands[name] = common | {"--help"} | set(re.findall(r"^- `(?:-\w, )?(--[a-z-]+)", body, re.MULTILINE))
    return commands


def unknown_command(words: list[str], commands: dict[str, set[str]]) -> str | None:
    """Returns what is wrong with ``bookclerk <words>``, or ``None``.

    Plugins add commands of their own under ``bookclerk plugins <plugin>``,
    and words after a command's name are its arguments.
    """
    while words and words[0].startswith("--"):
        words = words[2:]
    if " ".join(words) in HIDDEN:
        return None
    known = ""
    for word in words:
        if f"{known} {word}".strip() not in commands:
            break
        known = f"{known} {word}".strip()
    rest = words[len(known.split()):]
    if not known:
        return f"no command {' '.join(words)!r}" if words and re.fullmatch(r"[a-z][a-z-]*", words[0]) else None
    parent = any(name.startswith(f"{known} ") for name in commands)
    if parent and rest and re.fullmatch(r"[a-z][a-z-]*", rest[0]) and known != "plugins":
        return f"no command {known} {rest[0]}"
    wrong = [word.split("=")[0] for word in rest if re.match(r"--[a-z]", word)]
    wrong = [word for word in wrong if word not in commands[known]]
    return f"{known} has no option {wrong[0]}" if wrong and known != "plugins" else None


class PackagingDocsTests(unittest.TestCase):
    """What a page tells a person to use is there."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.pages = {page: (ROOT / page).read_text(encoding="utf-8") for page in PAGES}
        cls.code = [(page, line) for page, text in cls.pages.items() for line in code(text)]

    def test_paths_exist(self) -> None:
        for page, line in self.code:
            for path in re.findall(rf"(?<![\w/.<>$-]){TOP}/[\w./*@-]+", line):
                path = path.rstrip(".")
                # Built, not committed.
                if path.startswith("ui/dist") or "<" in line:
                    continue
                with self.subTest(page=page, path=path):
                    found = any(ROOT.glob(path)) if "*" in path else (ROOT / path).exists()
                    self.assertTrue(found, f"{page} names {path}, which is not in the repository")

    def test_cargo_commands_exist(self) -> None:
        aliases = tomllib.loads((ROOT / ".cargo/config.toml").read_text(encoding="utf-8"))["alias"]
        for page, line in self.code:
            for name in re.findall(r"(?:^|[\s|;&(])cargo ([a-z][a-z-]*)", line):
                with self.subTest(page=page, command=line):
                    self.assertIn(name, {*aliases, *CARGO, "tauri"})

    def test_bookclerk_commands_exist(self) -> None:
        commands = cli_commands()
        self.assertIn("daemon health", commands)
        checked = 0
        for page, line in self.code:
            # `bookclerk` as a program: first, or after sudo, an option or a container's name.
            for call in re.findall(r"(?:^|sudo (?:-u \w+ )?|\./|\bbookclerk )bookclerk ([^|;&#]+)", line):
                problem = unknown_command(call.split(), commands)
                checked += 1
                with self.subTest(page=page, command=line):
                    self.assertIsNone(problem)
        self.assertGreater(checked, 30)

    def test_package_names_are_the_released_ones(self) -> None:
        kinds = [re.compile(kind.replace("{version}", "1.2.3")) for kind in release_assets.KINDS.values()]
        text = self.pages["docs/server/install.md"]
        named = set(re.findall(r"[Bb]ookclerk(?:-server)?_<version>_[\w.-]+?\.(?:deb|exe|dmg|AppImage)", text))
        self.assertEqual(len(named), 5)
        for name in named:
            with self.subTest(package=name):
                self.assertTrue(any(kind.fullmatch(name.replace("<version>", "1.2.3")) for kind in kinds))

    def test_installed_paths_are_the_packages_own(self) -> None:
        unit = (ROOT / "packaging/systemd/bookclerkd.service").read_text(encoding="utf-8")
        dockerfile = (ROOT / "packaging/docker/Dockerfile").read_text(encoding="utf-8")
        self.assertIn("ExecStart=/usr/lib/bookclerk/bookclerkd", unit)
        self.assertIn("BOOKCLERK_FILES_DIR=/var/lib/bookclerk", unit)
        self.assertIn('VOLUME ["/config", "/data"]', dockerfile)
        self.assertRegex(dockerfile, r'CMD \["/opt/bookclerk/bookclerk", "daemon", "health"\]')
        install = self.pages["docs/server/install.md"]
        for path in ("/var/lib/bookclerk", "bookclerk-config:/config", "bookclerk-data:/data"):
            self.assertIn(path, install)

    def test_the_checker_notices_mistakes(self) -> None:
        commands = cli_commands()
        for wrong in ("daemon helth", "bakup create", "db backup create --file x", "db backup make"):
            with self.subTest(wrong=wrong):
                self.assertIsNotNone(unknown_command(wrong.split(), commands))
        for right in ("daemon health", "--bookclerk-files /x library accounts", "plugins audible devices --all",
                      "library acquire --isbn 978", "<command>"):
            with self.subTest(right=right):
                self.assertIsNone(unknown_command(right.split(), commands))


if __name__ == "__main__":
    unittest.main()
