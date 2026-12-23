"""Every environment variable the host reads is prefixed or documented.

The host reads its own settings under ``BOOKCLERK_`` only. A name without
the prefix may be set for another program, so reading one by accident gives
Bookclerk a value nobody meant for it. The few the host does need, such as
``PATH`` or a desktop session's bus address, are listed with their reason
under "Platform variables" in ``docs/server/configuration.md``. This test
reads the shipped Rust sources and fails when a read is neither prefixed nor
listed, when a listed variable is no longer read, and when a read takes its
name from an expression this file does not know.
"""

from __future__ import annotations

import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DOC = "docs/server/configuration.md"
HEADING = "### Platform variables"
PREFIX = "BOOKCLERK_"

# Programs only developers run; none of them ships with the host.
DEVELOPER_TOOLS = (
    "crates/bookclerk-db-testkit/",
    "crates/bookclerk-demo-seed/",
    "crates/bookclerk-dev/",
    "crates/bookclerk-jail/src/bin/bookclerk-ac-probe.rs",
    "crates/bookclerk-plugin-e2e/",
    "crates/bookclerk-plugin-tools/",
)

# Reads whose name is an expression: (file, expression) to the names without
# the prefix it can take. Add one only after reading the code behind it.
DYNAMIC: dict[tuple[str, str], tuple[str, ...]] = {
    # AUTH_PASSWORD_ENV and AUTH_PASSWORD_FILE_ENV; the systemd folder.
    ("crates/bookclerk-config/src/auth_password.rs", "key"): ("CREDENTIALS_DIRECTORY",),
    ("crates/bookclerk-config/src/desktop.rs", "key"): (
        "DBUS_SESSION_BUS_ADDRESS",
        "DISPLAY",
        "WAYLAND_DISPLAY",
    ),
    ("crates/bookclerk-config/src/logging.rs", "EnvFilter::DEFAULT_ENV"): ("RUST_LOG",),
    # Registers the values so logs never show them.
    ("crates/bookclerk-config/src/redact.rs", "key"): (
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "GITHUB_TOKEN",
    ),
    # A sign-in provider's BOOKCLERK_OIDC_<ID>_* names.
    ("crates/bookclerk-config/src/settings.rs", "&env_key"): (),
    ("crates/bookclerk-config/src/settings.rs", "env_key"): (
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
    ),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "oidc_client_secret_env_key(provider_id)"): (),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "oidc_client_secret_env_key(&provider.id)"): (),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "oidc_apple_private_key_env_key(provider_id)"): (),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "oidc_apple_private_key_env_key(&provider.id)"): (),
    ("crates/bookclerk-desktop/src/window.rs", "name"): (),
    # The database settings under BOOKCLERK_DATABASE_.
    ("crates/bookclerk-node-client/src/shared_branch.rs", "name"): (),
    # A plugin's consented host values, always BOOKCLERK_PLUGIN_<ID>_*.
    ("crates/bookclerk-plugin-host/src/host_grants.rs", "variable"): (),
    ("crates/bookclerk-plugin-host/src/host_paths.rs", "var"): (
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "SystemRoot",
    ),
    # BOOKCLERK_TEST_* folders.
    ("crates/bookclerk-plugin-host/src/rpc_session.rs", "env_key"): (),
    ("crates/bookclerk-plugin-host/src/rpc_session.rs", "key"): (),
    ("crates/bookclerk-workerd/src/grant.rs", "key"): (),
    ("crates/bookclerk-workerd/src/python_snapshot.rs", "name"): (),
}

READ = re.compile(r"(?<![\w.])(?:std::)?env::(?:var|var_os)\(\s*((?:[^()]|\([^()]*\))*?)\s*,?\s*\)")
IMPORTED = re.compile(r"\buse std::env::(?:var\b|var_os\b|\{[^}]*\bvar(?:_os)?\b)")
CONSTANT = re.compile(r"\b(?:const|static) (\w+): &(?:'static )?str =\s*\"([^\"]*)\"")
TEST_MODULE = re.compile(
    r"#\[cfg\((?:test|all\(test\b[^\n]*)\)\]\s*(?:#\[path = \"([^\"]+)\"\]\s*)?(?:pub(?:\([^)]*\))? )?mod (\w+);"
)

PATH_MODULE = re.compile(r"#\[path = \"([^\"]+)\"\]")


def without_tests(source: str) -> str:
    """Blanks comments and items compiled only for tests.

    Args:
        source: One rustfmt-formatted Rust file.

    Returns:
        The same number of lines, with those lines empty.
    """
    lines = source.split("\n")
    kept: list[str] = []
    index = 0
    while index < len(lines):
        line = lines[index]
        if not re.match(r"\s*#\[cfg\((?:test\)|all\(test\b)", line):
            kept.append("" if line.lstrip().startswith("//") else line)
            index += 1
            continue
        indent = line[: len(line) - len(line.lstrip())]
        end = index + 1
        while end < len(lines) and lines[end].lstrip().startswith(("#[", "//")):
            end += 1
        # rustfmt closes an item at the indent it opened at.
        if end < len(lines) and not lines[end].rstrip().endswith((";", "}")):
            end += 1
            while end < len(lines) and not re.match(rf"{indent}[}}\])]", lines[end]):
                end += 1
        kept.extend([""] * (min(end + 1, len(lines)) - index))
        index = end + 1
    return "\n".join(kept)


def reads(source: str, constants: dict[str, set[str]]) -> tuple[set[str], set[str]]:
    """Finds the environment variables one file reads.

    Args:
        source: The file, without its tests.
        constants: String constants of the workspace, by name.

    Returns:
        The names read, and the expressions whose name is not known here.
    """
    names: set[str] = set()
    unknown: set[str] = set()
    for match in READ.finditer(source):
        argument = match.group(1)
        if literal := re.fullmatch(r'"([^"]*)"', argument):
            names.add(literal.group(1))
        elif re.fullmatch(r"&?(?:\w+::)*[A-Z][A-Z0-9_]*", argument) and (
            values := constants.get(argument.lstrip("&").rsplit("::", 1)[-1])
        ):
            names |= values
        else:
            unknown.add(argument)
    return names, unknown


def shipped_sources() -> dict[str, str]:
    """Reads every Rust file of the shipped crates, without tests.

    Returns:
        The text by repository path.
    """
    listed = subprocess.run(
        ["git", "ls-files", "-z", "crates/*.rs"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.split("\0")
    raw: dict[str, str] = {}
    for path in filter(None, listed):
        parts = path.split("/")
        if parts[-1] == "build.rs" or {"tests", "benches", "examples"} & set(parts):
            continue
        if not path.startswith(DEVELOPER_TOOLS) and (ROOT / path).is_file():
            raw[path] = (ROOT / path).read_text(encoding="utf-8")
    test_only: set[str] = set()
    for path, text in raw.items():
        folder = path.rsplit("/", 1)[0]
        stem = path.rsplit("/", 1)[1][: -len(".rs")]
        inner = folder if stem in {"lib", "main", "mod"} else f"{folder}/{stem}"
        for named, module in TEST_MODULE.findall(text):
            if named:
                test_only.add(f"{folder}/{named}")
            test_only |= {f"{inner}/{module}.rs", f"{inner}/{module}/"}
    # A test module's own files, when it names them with `#[path]`.
    for path in sorted(test_only & raw.keys()):
        folder = path.rsplit("/", 1)[0]
        test_only |= {f"{folder}/{named}" for named in PATH_MODULE.findall(raw[path])}
    return {
        path: without_tests(text)
        for path, text in raw.items()
        if not any(path == t or (t.endswith("/") and path.startswith(t)) for t in test_only)
    }


def documented() -> set[str]:
    """Lists the names in the first column of the "Platform variables" table.

    Returns:
        The variable names.
    """
    section = (ROOT / DOC).read_text(encoding="utf-8").split(f"{HEADING}\n", 1)[1]
    section = re.split(r"^#{1,3} ", section, maxsplit=1, flags=re.MULTILINE)[0]
    return {
        name
        for line in section.splitlines()
        if line.startswith("| `")
        for name in re.findall(r"`([^`]+)`", line.split(" | ", 1)[0])
    }


class ParserTest(unittest.TestCase):
    """The scan itself, on small sources."""

    def test_literals_constants_and_expressions(self) -> None:
        source = (
            'std::env::var("A");\nenv::var_os(NAME);\nenv::var(\n    crate::NAME,\n);\n'
            "std::env::var(key(&id));\nself.var(\"NOT\");\n"
        )
        self.assertEqual(reads(source, {"NAME": {"B"}}), ({"A", "B"}, {"key(&id)"}))

    def test_an_unknown_constant_is_an_expression(self) -> None:
        self.assertEqual(reads("env::var(OTHER)", {}), (set(), {"OTHER"}))

    def test_test_items_and_comments_are_skipped(self) -> None:
        source = (
            '// env::var("C")\n#[cfg(test)]\nmod tests {\n    fn a() {\n        env::var("T");\n'
            '    }\n}\nenv::var("A");\n#[cfg(test)]\nuse x;\nenv::var("B");\n'
        )
        self.assertEqual(reads(without_tests(source), {})[0], {"A", "B"})
        self.assertEqual(without_tests(source).count("\n"), source.count("\n"))


class EnvironmentReadsTest(unittest.TestCase):
    """The shipped sources against the documented list."""

    sources: dict[str, str]
    names: dict[str, set[str]]
    dynamic: set[tuple[str, str]]

    @classmethod
    def setUpClass(cls) -> None:
        cls.sources = shipped_sources()
        constants: dict[str, set[str]] = {}
        for text in cls.sources.values():
            for name, value in CONSTANT.findall(text):
                constants.setdefault(name, set()).add(value)
        cls.names = {}
        cls.dynamic = set()
        for path, text in cls.sources.items():
            names, unknown = reads(text, constants)
            for name in names:
                cls.names.setdefault(name, set()).add(path)
            for argument in unknown:
                cls.dynamic.add((path, argument))
                for name in DYNAMIC.get((path, argument), ()):
                    cls.names.setdefault(name, set()).add(path)

    def test_every_read_is_prefixed_or_documented(self) -> None:
        self.assertIn("BOOKCLERK_FILES_DIR", self.names)
        allowed = documented()
        bad = {n: sorted(p) for n, p in self.names.items() if not n.startswith(PREFIX) and n not in allowed}
        self.assertEqual(bad, {}, f"use a {PREFIX} name, or list it under {HEADING!r} in {DOC}")

    def test_every_documented_variable_is_read(self) -> None:
        self.assertEqual(documented() - set(self.names), set(), f"no longer read; drop it from {DOC}")

    def test_every_expression_is_known(self) -> None:
        self.assertEqual(self.dynamic - set(DYNAMIC), set(), "add its names to DYNAMIC")
        self.assertEqual(set(DYNAMIC) - self.dynamic, set(), "no longer read; drop it from DYNAMIC")

    def test_reads_are_spelled_so_the_scan_sees_them(self) -> None:
        bad = [path for path, text in self.sources.items() if IMPORTED.search(text)]
        self.assertEqual(bad, [], "write env::var(…), not an imported var(…)")


if __name__ == "__main__":
    unittest.main()
