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

# Code that runs inside a plugin's process, whose environment the host picks.
GUEST_SOURCES = (
    "crates/bookclerk-plugin-sdk/",
    "crates/bookclerk-plugins/",
    "crates/bookclerk-workerd/",
)

# Reads whose name is an expression: (file, expression) to the names without
# the prefix it can take. Add one only after reading the code behind it.
DYNAMIC: dict[tuple[str, str], tuple[str, ...]] = {
    # AUTH_PASSWORD_ENV and AUTH_PASSWORD_FILE_ENV; the systemd folder.
    ("crates/bookclerk-config/src/auth_password.rs", "secret_var_os"): ("CREDENTIALS_DIRECTORY",),
    ("crates/bookclerk-config/src/desktop.rs", "key"): (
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
    # Whatever name the caller asked for, seen where it asks.
    ("crates/bookclerk-config/src/secret_env.rs", "name"): (),
    # A sign-in provider's BOOKCLERK_OIDC_<ID>_* names.
    ("crates/bookclerk-config/src/settings.rs", "&env_key"): (),
    ("crates/bookclerk-config/src/settings.rs", "env_key"): (
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
    ),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "&oidc_client_secret_env_key(provider_id)"): (),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "&oidc_client_secret_env_key(&provider.id)"): (),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "&oidc_apple_private_key_env_key(provider_id)"): (),
    ("crates/bookclerkd-auth/src/oidc_rp.rs", "&oidc_apple_private_key_env_key(&provider.id)"): (),
    ("crates/bookclerk-desktop/src/window.rs", "name"): (),
    # The database settings under BOOKCLERK_DATABASE_.
    ("crates/bookclerk-node-client/src/shared_branch.rs", "secret_var"): (),
    # A plugin's consented host values, always BOOKCLERK_PLUGIN_<ID>__*.
    ("crates/bookclerk-plugin-host/src/host_grants.rs", "secret_var"): (),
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

# Files that go through the whole environment, to the file whose `ALLOW` list
# picks what a child process gets; `None` for a copy of what was picked before.
ENUMERATED: dict[str, str | None] = {
    "crates/bookclerk-media/src/cover_worker.rs": "crates/bookclerk-media/src/pool.rs",
    "crates/bookclerk-media/src/pcm_stream.rs": "crates/bookclerk-media/src/pool.rs",
    "crates/bookclerk-media/src/pool.rs": "crates/bookclerk-media/src/pool.rs",
    "crates/bookclerk-media/src/tag_worker.rs": "crates/bookclerk-media/src/pool.rs",
    "crates/bookclerk-plugin-host/src/spawn_stdio.rs": "crates/bookclerk-plugin-host/src/rpc.rs",
    # Takes the secrets out; hands them only to a restart of the same program.
    "crates/bookclerk-config/src/secret_env.rs": None,
    # The jail hands on the environment the plugin host gave it.
    "crates/bookclerk-sandbox/src/platform/windows_spawn.rs": None,
}

ARGUMENT = r"\(\s*((?:[^()]|\([^()]*\))*?)\s*,?\s*\)"
PLAIN_READ = re.compile(rf"(?<![\w.])(?:std::)?env::(?:var|var_os){ARGUMENT}")
# A variable that holds a secret is read through the module that takes those
# out of the environment.
SECRETS = "crates/bookclerk-config/src/secret_env.rs"
SECRET_READ = re.compile(rf"(?<!fn )(?<![\w.:])(?:(?:crate|bookclerk_config)::)?secret_var(?:_os)?{ARGUMENT}")
# The same function given to another one, which picks the names.
SECRET_LOOKUP = re.compile(r"\((?:(?:crate|bookclerk_config)::)?(secret_var(?:_os)?)\)")
ENUMERATION = re.compile(r"(?<![\w.])(?:std::)?env::vars(?:_os)?\(\)")
ALLOW_LIST = re.compile(r"\bconst ALLOW: &\[&str\] = &\[(.*?)\];", re.DOTALL)
# A string that looks like a variable's name, except one the compiler reads
# and an ABI's.
NAME_LIKE = re.compile(r"(?<!env!\()(?<!extern )\"([A-Z]+(?:_[A-Z0-9]+)*)\"")
# Imports that let a read be written without `env::` in front, or renamed.
IMPORTED = re.compile(
    r"\buse (?:std::)?env(?:::(?:vars?(?:_os)?\b|\*|\{[^;]*\b(?:vars?(?:_os)?\b|\*))|\s+as\b)"
    r"|\buse std::\{[^;]*\benv(?:::(?:vars?(?:_os)?\b|\*|\{[^}]*(?:\bvars?(?:_os)?\b|\*))|\s+as\b)"
)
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
    unknown |= set(SECRET_LOOKUP.findall(source))
    for argument in PLAIN_READ.findall(source) + SECRET_READ.findall(source):
        if literal := re.fullmatch(r'"([^"]*)"', argument):
            names.add(literal.group(1))
        elif re.fullmatch(r"&?(?:\w+::)*[A-Z][A-Z0-9_]*", argument) and (
            values := constants.get(argument.lstrip("&").rsplit("::", 1)[-1])
        ):
            names |= values
        else:
            unknown.add(argument)
    return names, unknown


def allow_list(source: str) -> set[str]:
    """Lists the names in a file's `ALLOW` list.

    Args:
        source: The file, without its tests.

    Returns:
        The variable names a child process may get.
    """
    return {name for body in ALLOW_LIST.findall(source) for name in re.findall(r'"([^"]+)"', body)}


def passed_names(source: str, argument: str) -> set[str]:
    """Lists the strings a file gives to a name an environment read takes.

    These are the arguments of calls to a function with that parameter, and
    the items of a list a loop takes the name from, however they are spelled.

    Args:
        source: The file, without its tests.
        argument: The expression passed to the read.

    Returns:
        The strings, or nothing when the expression is not a plain name.
    """
    name = re.escape(argument.lstrip("&"))
    listed = re.findall(rf"\bfor {name} in &?\[(.*?)\]", source, re.DOTALL)
    looped = rf"\bfor {name} in &?([A-Z]\w*)|\b([A-Z]\w*)\s*\.iter\(\)[^;|]*\|&*{name}\|"
    for constant in {found for pair in re.findall(looped, source) for found in pair if found}:
        listed += re.findall(rf"\b{constant}: &\[&str\] = &\[(.*?)\];", source, re.DOTALL)
    for function, parameters in re.findall(r"\bfn (\w+)(?:<[^(]*>)?\(([^)]*)\)", source):
        taken = [p for p in parameters.split(",") if not re.match(r"\s*&?(?:mut )?self\b", p)]
        for place, parameter in enumerate(taken):
            if re.match(rf"\s*(?:mut )?{name}\s*:", parameter):
                calls = re.findall(rf"(?<!fn )\b{function}\(((?:[^()]|\([^()]*\))*)\)", source)
                listed += [",".join(call.split(",")[place : place + 1]) for call in calls]
    return {text for body in listed for text in re.findall(r'"([^"]*)"', body)}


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

    def test_reads_of_secrets_are_seen(self) -> None:
        source = (
            'crate::secret_var("A");\nbookclerk_config::secret_var_os(&key(id));\nlookup(crate::secret_var);\n'
            "pub fn secret_var(name: &str) {}\n"
        )
        self.assertEqual(reads(source, {}), ({"A"}, {"&key(id)", "secret_var"}))

    def test_an_unknown_constant_is_an_expression(self) -> None:
        self.assertEqual(reads("env::var(OTHER)", {}), (set(), {"OTHER"}))

    def test_imports_that_hide_a_read_are_seen(self) -> None:
        for hidden in (
            "use std::env::var;",
            "use std::env::{temp_dir, var_os};",
            "use std::env::*;",
            "use std::env as process_env;",
            "use std::{env::var};",
            "use std::{\n    env::{self, vars},\n    fs,\n};",
            "use std::{fs, env as e};",
        ):
            self.assertRegex(hidden, IMPORTED)
        for plain in ("use std::env;", "use std::{env, fs};", "use std::env::temp_dir;", "use std::env::{self, args};"):
            self.assertNotRegex(plain, IMPORTED)

    def test_names_behind_an_expression_are_seen(self) -> None:
        source = 'env_nonempty("UNPREFIXED") || env!("CARGO_PKG_NAME") == "Bookclerk"'
        self.assertEqual(NAME_LIKE.findall(source), ["UNPREFIXED"])
        self.assertEqual(allow_list('const ALLOW: &[&str] = &[\n    "TZ",\n    "windir",\n];'), {"TZ", "windir"})

    def test_names_passed_to_a_helper_or_loop_are_seen_in_any_case(self) -> None:
        source = (
            'fn nonempty(key: &str) -> bool {\n    env::var_os(key).is_some()\n}\n'
            'nonempty("new_setting") || nonempty("Mixed");\nother("ignored");\n'
            'fn hold(at: u8, key: &str, stage: &str) {}\nhold(1, "third", "stage");\n'
            'const LIST: &[&str] = &[\n    "looped",\n];\nfor item in LIST {}\nLIST.iter().all(|part| x(part));\n'
            'for name in [\n    "lower",\n    "UPPER",\n] {\n    env::var(name);\n}\n'
        )
        self.assertEqual(passed_names(source, "key"), {"new_setting", "Mixed", "third"})
        self.assertEqual(passed_names(source, "item"), {"looped"})
        self.assertEqual(passed_names(source, "part"), {"looped"})
        self.assertEqual(passed_names(source, "&name"), {"lower", "UPPER"})
        self.assertEqual(passed_names(source, "key(&id)"), set())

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
        for filtered_in in filter(None, set(ENUMERATED.values())):
            for name in allow_list(cls.sources[filtered_in]):
                cls.names.setdefault(name, set()).add(filtered_in)

    def test_every_read_is_prefixed_or_documented(self) -> None:
        self.assertIn("BOOKCLERK_FILES_DIR", self.names)
        allowed = documented()
        bad = {n: sorted(p) for n, p in self.names.items() if not n.startswith(PREFIX) and n not in allowed}
        self.assertEqual(bad, {}, f"use a {PREFIX} name, or list it under {HEADING!r} in {DOC}")

    def test_secrets_are_read_where_they_are_kept(self) -> None:
        listed = re.search(r"\bconst SECRET_NAMES: \[&str; \d+\] = \[(.*?)\];", self.sources[SECRETS], re.DOTALL)
        assert listed is not None
        secret = {"BOOKCLERK_AUTH_PASSWORD", *re.findall(r'"([^"]+)"', listed.group(1))}
        self.assertIn("BOOKCLERK_OPERATOR_TOKEN", secret)
        bad = {
            (path, argument)
            for path, text in self.sources.items()
            for argument in PLAIN_READ.findall(text)
            if argument.strip('"') in secret or "_env_key(" in argument
        }
        self.assertEqual(bad, set(), "the variable is gone once the program runs; use bookclerk_config::secret_var")

    def test_the_hosts_plugin_settings_are_not_taken_as_secrets(self) -> None:
        read = {
            name
            for name, paths in self.names.items()
            if name.startswith("BOOKCLERK_PLUGIN_") and any(not path.startswith(GUEST_SOURCES) for path in paths)
        }
        self.assertIn("BOOKCLERK_PLUGIN_DIRS", read)
        taken = {name for name in read if "__" in name}
        self.assertEqual(taken, set(), "a double underscore marks a value for one plugin")

    def test_every_documented_variable_is_read(self) -> None:
        self.assertEqual(documented() - set(self.names), set(), f"no longer read; drop it from {DOC}")

    def test_every_expression_is_known(self) -> None:
        self.assertEqual(self.dynamic - set(DYNAMIC), set(), "add its names to DYNAMIC")
        self.assertEqual(set(DYNAMIC) - self.dynamic, set(), "no longer read; drop it from DYNAMIC")

    def test_no_name_joins_a_known_expression_unseen(self) -> None:
        # An expression in DYNAMIC stands for the names read so far. Another
        # one passed to the same helper or loop shows up as a string here.
        known = documented()
        bad = {
            (path, name)
            for path, argument in DYNAMIC
            for name in {*NAME_LIKE.findall(self.sources[path]), *passed_names(self.sources[path], argument)}
            if not name.startswith(PREFIX) and name not in known
        }
        self.assertEqual(bad, set(), f"use a {PREFIX} name, or list it under {HEADING!r} in {DOC}")

    def test_every_pass_over_the_environment_is_filtered(self) -> None:
        found = {path for path, text in self.sources.items() if ENUMERATION.search(text)}
        self.assertEqual(found, set(ENUMERATED), "keep ENUMERATED current")
        for filtered_in in filter(None, ENUMERATED.values()):
            self.assertTrue(allow_list(self.sources[filtered_in]), f"no ALLOW list in {filtered_in}")

    def test_reads_are_spelled_so_the_scan_sees_them(self) -> None:
        bad = [path for path, text in self.sources.items() if IMPORTED.search(text)]
        self.assertEqual(bad, [], "write env::var(…), not an imported var(…)")


if __name__ == "__main__":
    unittest.main()
