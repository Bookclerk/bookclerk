#!/usr/bin/env python3
"""Forbid database plugins from embedding Bookclerk domain SQL.

Database guests execute host-authored generic plans. Plugin sources must not
import `bookclerk-library` entities or mention application table identifiers.
See docs/adr/sql-database-contract.md.

Usage:
    python3 scripts/check-db-plugin-isolation.py
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLUGIN_GLOBS = (
    "crates/bookclerk-plugins/platform/database-*/src/**/*.rs",
    "crates/bookclerk-plugins/optional/database-*/src/**/*.rs",
    "crates/bookclerk-plugin-sdk/src/database_adapter/**/*.rs",
)

FORBIDDEN_IMPORTS = (
    re.compile(r"bookclerk_library::entities"),
    re.compile(r"use\s+bookclerk_library::entities"),
    re.compile(r"bookclerk_library::sql_plan"),
    re.compile(r"bookclerk_library::migrations"),
    # The same modules in the schema crate under the store.
    re.compile(r"bookclerk_library_schema::(entities|sql_plan|migrations)"),
    re.compile(r"\bDbAtomicParams\b"),
    re.compile(r"\batomic_status\b"),
    # Host semantic frontend — adapters must not rerun it.
    re.compile(r"\bdesugar_canonical_sql\b"),
    re.compile(r"\bdesugar_execute_request\b"),
    re.compile(r"\bUnresolvedExecuteRequest\b"),
)

# Application tables the host owns. Guests must not mention these identifiers.
FORBIDDEN_TABLES = (
    "domain_events",
    "event_deliveries",
    "event_outbox_stats",
    "event_subscriber_nodes",
    "users",
    "jobs",
    "job_temp_paths",
    "books",
    "accounts",
    "claim_tickets",
    "oidc_rp_states",
    "webauthn_challenges",
    "portal_identities",
    "portal_sessions",
    "operator_sessions",
    "encrypted_secrets",
    "bookclerk_receipts",
    "bookclerk_slots",
)

TABLE_RE = re.compile(
    r"(?:FROM|INTO|UPDATE|JOIN|TABLE|EXISTS)\s+(?:IF\s+NOT\s+EXISTS\s+)?"
    r"(" + "|".join(re.escape(t) for t in FORBIDDEN_TABLES) + r")\b",
    re.IGNORECASE,
)

JSON_EACH_RE = re.compile(r"\bjson_each\b", re.IGNORECASE)

# Production database guests must not take non-optional production deps on these
# crates. Use `bookclerk-plugin-sdk` (feature `db`) and `bookclerk-db-exec`
# instead. Optional (`host-helpers`) and `[dev-dependencies]` are allowed.
LIBRARY_ISOLATION_PACKAGES = (
    "bookclerk-plugin-database-sqlite",
    "bookclerk-plugin-database-postgres",
)

FORBIDDEN_PRODUCTION_DEPS = (
    "bookclerk-library",
    "bookclerk-library-schema",
    "bookclerk-secrets",
)


def check_cargo_metadata() -> list[str]:
    """Refuse forbidden production deps on database guest crates.

    Optional (`host-helpers`) and `[dev-dependencies]` are allowed, but the
    default/release feature graph must not enable `bookclerk-library`.
    """
    proc = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return [f"cargo metadata failed: {proc.stderr.strip() or proc.stdout.strip()}"]
    meta = json.loads(proc.stdout)
    hits: list[str] = []
    for pkg in meta.get("packages", []):
        if pkg.get("name") not in LIBRARY_ISOLATION_PACKAGES:
            continue
        manifest = Path(pkg.get("manifest_path", ""))
        try:
            manifest.relative_to(ROOT)
        except ValueError:
            continue
        features = pkg.get("features") or {}
        default_enabled = expand_feature_graph(features, "default")
        if "host-helpers" in (features.get("default") or []):
            hits.append(
                f"{pkg['name']}: default features enable host-helpers "
                "(production `cargo build -p` would compile bookclerk-library)"
            )
        for forbidden in FORBIDDEN_PRODUCTION_DEPS:
            if forbidden in default_enabled:
                hits.append(
                    f"{pkg['name']}: default/release feature graph depends on {forbidden}"
                )
        for dep in pkg.get("dependencies", []):
            dep_name = dep.get("name")
            if dep_name not in FORBIDDEN_PRODUCTION_DEPS:
                continue
            kind = dep.get("kind")
            optional = bool(dep.get("optional"))
            if kind in (None, "normal") and not optional:
                hits.append(
                    f"{pkg['name']}: non-optional dependency on {dep_name} "
                    "(use bookclerk-db-guest for first-party session workers, "
                    "bookclerk-plugin-sdk::database_adapter for author helpers, "
                    "optional host-helpers, or a dev-dependency)"
                )
    return hits


# Crates below the library store: no dependency of any kind (normal,
# optional, build or dev) on the store or the store-side test kit, so a store
# change never rebuilds them.
STORE_FREE_PACKAGES = (
    "bookclerk-plugin-database-sqlite",
    "bookclerk-db-guest",
    "bookclerk-db-testkit",
)

STORE_SIDE_DEPS = (
    "bookclerk-library",
    "bookclerk-db-testkit-store",
)

# Shipped binaries and helpers: their normal and build graphs never reach an
# in-process database engine (a database plugin crate, whose `host-helpers`
# open sqlite in process) or a database test kit.
SHIPPED_ROOTS = (
    "bookclerkd",
    "bookclerk-cli",
    "bookclerk-desktop",
    "bookclerk-media-worker",
    "bookclerk-jail",
    "bookclerk-workerd",
)

# Features a shipped root is packaged with, so the check reads the graph that
# ships: the desktop binary is built with its `window` feature, without which
# it is a stub that links no host at all.
SHIPPED_ROOT_FEATURES = {
    "bookclerk-desktop": ("--features", "window"),
}

TEST_DB_PACKAGES = (
    "bookclerk-db-testkit",
    "bookclerk-db-testkit-store",
    "bookclerk-plugin-database-sqlite",
    "bookclerk-plugin-database-postgres",
)


def store_side_hits(packages: list[dict]) -> list[str]:
    """Names each dependency a store-free package takes on the store side.

    Args:
        packages: The `packages` list of `cargo metadata`.
    """
    hits: list[str] = []
    for pkg in packages:
        if pkg.get("name") not in STORE_FREE_PACKAGES:
            continue
        for dep in pkg.get("dependencies", []):
            if dep.get("name") in STORE_SIDE_DEPS:
                kind = dep.get("kind") or "normal"
                hits.append(
                    f"{pkg['name']}: {kind} dependency on {dep['name']} "
                    "(store-side code belongs in bookclerk-db-testkit-store or the library)"
                )
    return hits


def shipped_tree_hits(root: str, tree: str) -> list[str]:
    """Names each test database crate in a shipped root's dependency tree.

    Args:
        root: The shipped package the tree was printed for.
        tree: `cargo tree -p <root> -e normal,build --prefix none --format {p}`
            output: one `name vX.Y.Z (...)` line per package.
    """
    found = {line.split(" ", 1)[0] for line in tree.splitlines() if line.strip()}
    return [
        f"{root}: normal/build graph reaches {name}"
        for name in TEST_DB_PACKAGES
        if name in found
    ]


def check_test_db_graphs() -> list[str]:
    """Runs `store_side_hits` and `shipped_tree_hits` on this workspace.

    The shipped graphs come from `cargo tree -p`, which resolves features for
    that package alone; `cargo metadata` unifies them across the workspace
    (a dev-dependency's `test-support` would show up as a normal edge).
    """
    proc = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return [f"cargo metadata failed: {proc.stderr.strip() or proc.stdout.strip()}"]
    hits = store_side_hits(json.loads(proc.stdout).get("packages", []))
    for root in SHIPPED_ROOTS:
        tree = subprocess.run(
            [
                "cargo",
                "tree",
                "-p",
                root,
                *SHIPPED_ROOT_FEATURES.get(root, ()),
                "-e",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        if tree.returncode != 0:
            hits.append(f"cargo tree -p {root} failed: {tree.stderr.strip()}")
            continue
        hits.extend(shipped_tree_hits(root, tree.stdout))
    return hits


def expand_feature_graph(features: dict, name: str) -> set[str]:
    """Expands Cargo feature `name` into enabled feature/dep names."""
    seen: set[str] = set()
    stack = list(features.get(name) or [])
    while stack:
        item = stack.pop()
        if item in seen:
            continue
        seen.add(item)
        if item.startswith("dep:"):
            seen.add(item[4:])
            continue
        if "/" in item:
            seen.add(item.split("/", 1)[0])
            continue
        stack.extend(features.get(item) or [])
    return seen


def iter_plugin_sources() -> list[Path]:
    files: list[Path] = []
    for glob in PLUGIN_GLOBS:
        files.extend(ROOT.glob(glob))
    return sorted({p.resolve() for p in files if p.is_file()})


def strip_cfg_test_regions(src: str) -> str:
    """Replace test-only modules and `#[test]` / `#[tokio::test]` items with spaces."""
    out = list(src)
    markers = ("#[cfg(test)]", "#[test]", "#[tokio::test")
    i = 0
    while True:
        idx = min(
            (src.find(m, i) for m in markers if src.find(m, i) >= 0),
            default=-1,
        )
        if idx < 0:
            break
        brace = src.find("{", idx)
        if brace < 0:
            break
        # `#[cfg(test)] mod tests;` declares an out-of-line module: blank
        # only up to its `;`, never the production item after it.
        semi = src.find(";", idx)
        if 0 <= semi < brace:
            for k in range(idx, semi + 1):
                if out[k] != "\n":
                    out[k] = " "
            i = semi + 1
            continue
        depth = 0
        j = brace
        while j < len(src):
            ch = src[j]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    j += 1
                    break
            j += 1
        for k in range(idx, min(j, len(src))):
            if out[k] != "\n":
                out[k] = " "
        i = j
    return "".join(out)


def strip_comments(src: str) -> str:
    """Blank line/block comments while preserving newlines.

    String and char literals are copied whole (see `skip_literal`), so a
    `//` or `/*` inside one (`"https://..."`) never starts a comment."""
    out: list[str] = []
    i = 0
    n = len(src)
    while i < n:
        past = skip_literal(src, i)
        if past != i:
            out.append(src[i:past])
            i = past
            continue
        if src.startswith("//", i):
            while i < n and src[i] != "\n":
                out.append(" ")
                i += 1
            continue
        if src.startswith("/*", i):
            while i + 1 < n and not src.startswith("*/", i):
                out.append("\n" if src[i] == "\n" else " ")
                i += 1
            out.extend("  ")
            i = min(i + 2, n)
            continue
        out.append(src[i])
        i += 1
    return "".join(out)


def check_file(path: Path) -> list[str]:
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for rx in FORBIDDEN_IMPORTS:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: forbidden host/domain symbol `{m.group(0)}` in database plugin"
            )
    for m in TABLE_RE.finditer(scanned):
        line = scanned.count("\n", 0, m.start()) + 1
        hits.append(f"{rel}:{line}: application table identifier `{m.group(1)}`")
    for m in JSON_EACH_RE.finditer(scanned):
        line = scanned.count("\n", 0, m.start()) + 1
        hits.append(f"{rel}:{line}: guest SQL must not use json_each (host filters in Rust)")
    return hits


# Host domain/planner crates must not read bootstrap-only engine identity.
LIBRARY_BOOTSTRAP_GLOBS = (
    "crates/bookclerk-library/src/**/*.rs",
    "crates/bookclerk-library-schema/src/**/*.rs",
    "crates/bookclerk-secrets/src/**/*.rs",
    "crates/bookclerk-control-plane/src/**/*.rs",
)

FORBIDDEN_BOOTSTRAP_READS = (
    re.compile(r"\bfamily_from_connect\b"),
    re.compile(r"\bmod\s+dialect\b"),
    re.compile(r"\.diagnostic_engine\b"),
    re.compile(r"\bdiagnostic_engine\s*:"),
)

# Host bookkeeping created inside plugin bindings must carry the `bookclerk_`
# prefix (the only name space reserved from plugin SQL). These are the
# pre-prefix spellings; matching one in production host code means a table
# escaped the rule. `DbCapabilities.schema_migrations` (a Rust field, always
# written `.schema_migrations` / `schema_migrations:`) is excluded. Patterns
# are case-insensitive so `SCHEMA_MIGRATIONS` / `BOOKCLERK_` string literals
# match the same invariant as runtime SQL identifier folding.
FORBIDDEN_UNPREFIXED_BOOKKEEPING = (
    re.compile(r"(?<![.\w])schema_migrations\b(?!\s*:(?!:))", re.IGNORECASE),
    re.compile(r"(?<![.\w])plugin_migrations\b(?!\s*:(?!:))", re.IGNORECASE),
    re.compile(r"(?<![.\w])db_atomic_receipts\b", re.IGNORECASE),
    re.compile(r"(?<![.\w])db_serialization_slots\b", re.IGNORECASE),
    re.compile(r"(?<!\w)_bc_src\b", re.IGNORECASE),
)
UNPREFIXED_BOOKKEEPING_GLOBS = (
    "crates/bookclerk-library/src/**/*.rs",
    "crates/bookclerk-library-schema/src/**/*.rs",
    "crates/bookclerk-secrets/src/**/*.rs",
    "crates/bookclerk-control-plane/src/**/*.rs",
    "crates/bookclerk-db-exec/src/**/*.rs",
    "crates/bookclerk-db-guest/src/**/*.rs",
    "crates/bookclerk-plugin-abi/src/**/*.rs",
    "crates/bookclerk-plugin-abi-sql/src/**/*.rs",
    "crates/bookclerk-plugin-abi-wire/src/**/*.rs",
    "crates/bookclerk-plugin-host/src/**/*.rs",
    "crates/bookclerk-plugins/platform/database-*/src/**/*.rs",
    "crates/bookclerk-plugins/optional/database-*/src/**/*.rs",
)

# Host domain/planner crates must not rewrite canonical `?` into engine `$n`.
FORBIDDEN_LIBRARY_PLACEHOLDER_REWRITE = (
    re.compile(r"rewrite_sql_placeholders"),
    re.compile(r"""push\(['\"]\$['\"]\)"""),
    re.compile(r"""push_str\(['\"]\$['\"]\)"""),
)

# Adapter-owned physical lowering: library production sources must not call it.
FORBIDDEN_LIBRARY_LOWERING = (
    re.compile(r"\blower_canonical_sql\b"),
    re.compile(r"\blower_canonical_sql_typed\b"),
    re.compile(r"\blower_canonical_to_postgres\b"),
    re.compile(r"\blower_canonical_ddl_to_postgres\b"),
    re.compile(r"\bschema_sql_for_backend\b"),
    re.compile(r"\bexpand_host_schema_batch\b"),
    re.compile(r"\bpostgres_identity_companions\b"),
    re.compile(r"\bbinding_companions\b"),
    re.compile(r"\brealize_host_ddl\b"),
    re.compile(r"\brealize_binding_ddl\b"),
    re.compile(r"\bfrom_adapter_backend\b"),
    re.compile(r"\bexecute_physical_sql\b"),
    re.compile(r"\bquery_physical_sql\b"),
    re.compile(r"\bquery_physical_sql_typed\b"),
    re.compile(r"\bload_physical_sql_type_env\b"),
    re.compile(r"bookclerk_db_exec::execute_typed_on_session"),
    re.compile(r"bookclerk_db_exec::execute_typed_on_txn\b"),
    re.compile(r"bookclerk_db_exec::execute_typed_join_body"),
    re.compile(r"bookclerk_db_exec::execute_typed_envelope(?!_on)"),
    re.compile(r"\bHostExecuteEnvelope\b"),
    re.compile(r"\bget_database_backend\b"),
)

# Host backup/schema must not emit engine catalog or isolation SQL.
FORBIDDEN_LIBRARY_DIALECT_SQL = (
    re.compile(r"FROM\s+sqlite_sequence\b", re.IGNORECASE),
    re.compile(r"INTO\s+sqlite_sequence\b", re.IGNORECASE),
    re.compile(r"FROM\s+sqlite_master\b", re.IGNORECASE),
    re.compile(r"\binformation_schema\b", re.IGNORECASE),
    re.compile(r"REPEATABLE\s+READ", re.IGNORECASE),
    re.compile(r"defer_foreign_keys", re.IGNORECASE),
    re.compile(r"DROP\s+FUNCTION\b", re.IGNORECASE),
    re.compile(r"PRAGMA\s+user_version", re.IGNORECASE),
)


TEST_HELPER_GATE = re.compile(
    r'#\[cfg\((?:test|any\(\s*test\s*,\s*feature\s*=\s*"test-support"\s*\))\)\]\s*'
    r"(?:pub(?:\(crate\))?\s+)?mod\s+test_support\s*;"
)


def is_test_helper(path: Path) -> bool:
    """Whether `path` is a crate's gated test-helper module.

    That is `src/test_support.rs` or a file under `src/test_support/`, and
    only when the crate root declares `mod test_support;` behind
    `#[cfg(test)]` or `#[cfg(any(test, feature = "test-support"))]`, so the
    module never compiles into a release build. Such files are skipped by
    every library/host production scan here, like `tests.rs`.
    """
    parts = path.parts
    if "src" not in parts:
        return False
    src = Path(*parts[: len(parts) - 1 - parts[::-1].index("src") + 1])
    rel = path.relative_to(src).parts
    if not (rel == ("test_support.rs",) or (len(rel) > 1 and rel[0] == "test_support")):
        return False
    root = ROOT / src if not src.is_absolute() else src
    for name in ("lib.rs", "main.rs"):
        lib = root / name
        if lib.is_file() and TEST_HELPER_GATE.search(lib.read_text(encoding="utf-8")):
            return True
    return False


def iter_library_sources() -> list[Path]:
    files: list[Path] = []
    for glob in LIBRARY_BOOTSTRAP_GLOBS:
        files.extend(ROOT.glob(glob))
    skip_names = {"tests.rs", "conformance.rs", "differential.rs"}
    return sorted(
        {
            p.resolve()
            for p in files
            if p.is_file() and p.name not in skip_names and not is_test_helper(p)
        }
    )


def check_library_bootstrap_isolation(path: Path) -> list[str]:
    """Forbid planner/domain reads of sqlFamily / diagnosticEngine / SqlFamily."""
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for rx in FORBIDDEN_BOOTSTRAP_READS:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: bootstrap-only engine metadata `{m.group(0)}` "
                "must not drive host schema/plan/domain code "
                "(see docs/plugins/sql-contract/v1.md; SeaORM bootstrap stays in plugin-host)"
            )
    for rx in FORBIDDEN_LIBRARY_PLACEHOLDER_REWRITE:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: host SQL must stay canonical `?` (`{m.group(0)}`); "
                "adapter SDK lowers placeholders"
            )
    for rx in FORBIDDEN_LIBRARY_LOWERING:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: host must not call adapter lowering `{m.group(0)}`; "
                "send canonical SQL through AdapterDatabaseSession.execute"
            )
    for rx in FORBIDDEN_LIBRARY_DIALECT_SQL:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: host must not emit engine dialect SQL `{m.group(0)}`; "
                "adapters own snapshot/identity/restore primitives"
            )
    return hits


PLUGIN_HOST_GLOBS = ("crates/bookclerk-plugin-host/src/**/*.rs",)

FORBIDDEN_PLUGIN_HOST_LOWERING = (
    re.compile(r"\blower_canonical_sql\b"),
    re.compile(r"\blower_canonical_sql_typed\b"),
    re.compile(r"\blower_canonical_ddl_to_postgres\b"),
    re.compile(r"\bschema_sql_for_backend\b"),
    re.compile(r"\brealize_host_ddl\b"),
    re.compile(r"\brealize_binding_ddl\b"),
    re.compile(r"\bfrom_adapter_backend\b"),
    re.compile(r"\bexecute_physical_sql\b"),
    re.compile(r"\bquery_physical_sql\b"),
)

# Schema/SQL packs must stay already-separate statements. Cookie/header
# `split(';')` lives outside these globs (the bookclerkd crates, media, OIDC).
SCHEMA_SPLIT_GLOBS = (
    "crates/bookclerk-plugins/platform/database-*/src/**/*.rs",
    "crates/bookclerk-plugins/optional/database-*/src/**/*.rs",
    "crates/bookclerk-plugin-sdk/src/database_adapter/**/*.rs",
    "crates/bookclerk-library/src/**/*.rs",
    "crates/bookclerk-library-schema/src/**/*.rs",
    "crates/bookclerk-secrets/src/**/*.rs",
    "crates/bookclerk-control-plane/src/**/*.rs",
    "crates/bookclerk-db-exec/src/**/*.rs",
    "crates/bookclerk-db-guest/src/**/*.rs",
    "crates/bookclerk-plugin-host/src/**/*.rs",
    "crates/bookclerk-plugin-abi/src/**/*.rs",
    "crates/bookclerk-plugin-abi-sql/src/**/*.rs",
    "crates/bookclerk-plugin-abi-wire/src/**/*.rs",
)

SPLIT_SEMI = re.compile(r"""\.split\(\s*(['"]);\1\s*\)""")

SQLITE_FALLBACK_GLOBS = (
    "crates/bookclerk-library/src/**/*.rs",
    "crates/bookclerk-library-schema/src/**/*.rs",
    "crates/bookclerk-secrets/src/**/*.rs",
    "crates/bookclerk-control-plane/src/**/*.rs",
    "crates/bookclerk-plugin-host/src/**/*.rs",
    "crates/bookclerk-db-guest/src/**/*.rs",
    "crates/bookclerk-db-exec/src/**/*.rs",
)

SQLITE_FALLBACK = re.compile(
    r"_ =>\s*(?:Self::Sqlite|PhysicalEngine::sqlite(?:\(\))?|"
    r"DbCapabilities::advertised_sqlite\(\)|advertised_sqlite\(\)|"
    r"DatabaseBackend::Sqlite|DbBackend::Sqlite)",
)

LIBRARY_BACKEND_IDENT = re.compile(r"\b(?:DatabaseBackend|DbBackend)::")
LIBRARY_PHYSICAL_ENGINE = re.compile(r"\bPhysicalEngine\b")


def iter_plugin_host_sources() -> list[Path]:
    files: list[Path] = []
    for glob in PLUGIN_HOST_GLOBS:
        files.extend(ROOT.glob(glob))
    return sorted({p.resolve() for p in files if p.is_file()})


def check_plugin_host_isolation(path: Path) -> list[str]:
    """Forbid plugin-host production from calling adapter physical lowering."""
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for rx in FORBIDDEN_PLUGIN_HOST_LOWERING:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: plugin-host must not call adapter lowering `{m.group(0)}`; "
                "send canonical AdapterExecuteRequest"
            )
    return hits


def iter_glob_sources(globs: tuple[str, ...], skip_names: set[str] | None = None) -> list[Path]:
    skip = skip_names or set()
    files: list[Path] = []
    for glob in globs:
        files.extend(ROOT.glob(glob))
    return sorted(
        {
            p.resolve()
            for p in files
            if p.is_file() and p.name not in skip and not is_test_helper(p)
        }
    )


def check_no_schema_split(path: Path) -> list[str]:
    """Forbid reconstructing statement lists with `split(';')`."""
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for m in SPLIT_SEMI.finditer(scanned):
        line = scanned.count("\n", 0, m.start()) + 1
        hits.append(
            f"{rel}:{line}: schema/SQL packs must be already-separate statements "
            f"(`{m.group(0)}`); do not split on ';'"
        )
    return hits


def check_no_sqlite_fallback(path: Path) -> list[str]:
    """Forbid `_ => sqlite` catch-alls; unknown engines fail closed."""
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for m in SQLITE_FALLBACK.finditer(scanned):
        line = scanned.count("\n", 0, m.start()) + 1
        hits.append(
            f"{rel}:{line}: unknown SeaORM backends must fail closed "
            f"(`{m.group(0).strip()}`); do not default to SQLite"
        )
    return hits


def check_prefixed_bookkeeping(path: Path) -> list[str]:
    """Forbid unprefixed host bookkeeping table names in production host code."""
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for rx in FORBIDDEN_UNPREFIXED_BOOKKEEPING:
        for m in rx.finditer(scanned):
            line = scanned.count("\n", 0, m.start()) + 1
            hits.append(
                f"{rel}:{line}: host bookkeeping `{m.group(0)}` must carry the "
                "`bookclerk_` prefix (the only name space reserved from plugin SQL)"
            )
    return hits


def check_library_no_backend_ident(path: Path) -> list[str]:
    """Forbid SeaORM backend identity and PhysicalEngine in library production."""
    rel = path.relative_to(ROOT).as_posix()
    src = path.read_text(encoding="utf-8")
    scanned = strip_comments(strip_cfg_test_regions(src))
    hits: list[str] = []
    for m in LIBRARY_BACKEND_IDENT.finditer(scanned):
        line = scanned.count("\n", 0, m.start()) + 1
        hits.append(
            f"{rel}:{line}: library production must not name `{m.group(0)}`; "
            "canonical transport lives in bookclerk-db-exec; adapters own engines"
        )
    for m in LIBRARY_PHYSICAL_ENGINE.finditer(scanned):
        line = scanned.count("\n", 0, m.start()) + 1
        hits.append(
            f"{rel}:{line}: library production must not name `PhysicalEngine`; "
            "stamp AdapterExecuteRequest and let adapters infer the engine"
        )
    return hits


# Store transactions (docs/adr/bookclerk-sql-v2.md, "named store
# operations"): host code opens one only from `bookclerk-library`'s store
# modules, and the body passed to `run_store_transaction` runs database
# statements only. A retry reruns the body, so values it must see unchanged
# (ids, timestamps, random tokens) are computed before the call, and side
# effects happen after it returns or through the outbox.
STORE_TXN_SCAN_GLOBS = ("crates/*/src/**/*.rs",)
STORE_TXN_ALLOWED_PREFIXES = (
    "crates/bookclerk-library/src/store/",
    "crates/bookclerk-library/src/store_txn",
)
STORE_TXN_NAME = re.compile(r"\brun_store_transaction\b")
STORE_TXN_FORBIDDEN_IN_BODY = (
    (re.compile(r"\b(?:SystemTime|Instant|Utc|Local|OffsetDateTime)::now\b"), "reads the clock"),
    (re.compile(r"\bnow_unix(?:_ms|_secs)?\s*\("), "reads the clock"),
    (re.compile(r"\bUuid::(?:new_v4|now_v7)\b"), "draws a random id"),
    (re.compile(r"\b(?:thread_rng|OsRng|rand::)"), "draws randomness"),
    (re.compile(r"\b(?:tokio::time::)?sleep(?:_until)?\s*\("), "waits on the clock"),
    (re.compile(r"\b(?:reqwest|hyper)::"), "calls the network"),
    (re.compile(r"\.fetch\s*\("), "calls the network"),
    (re.compile(r"\b(?:tokio::|std::thread::|task::)?spawn(?:_blocking)?\s*\("), "starts a task"),
    (re.compile(r"\b(?:std::process::|tokio::process::)?Command::new\b"), "starts a process"),
    (re.compile(r"\bplugin_host\b|\bPluginSession\b"), "calls a plugin"),
)


def skip_literal(src: str, j: int) -> int:
    """Answers the index just past a string or char literal starting at `j`,
    or `j` itself when none starts there, so delimiters inside literals
    never count. Covers `"..."`, `b"..."`, raw `r#"..."#` and `'x'`."""
    n = len(src)
    k = j
    if src[j] in "br" and j > 0 and (src[j - 1].isalnum() or src[j - 1] == "_"):
        # Inside an identifier (`sub`, `for`), not a literal prefix.
        return j
    if src.startswith("b", k) and k + 1 < n and src[k + 1] in "\"'r":
        k += 1
    if src.startswith("r", k) and k + 1 < n and src[k + 1] in '#"':
        h = k + 1
        while h < n and src[h] == "#":
            h += 1
        if h < n and src[h] == '"':
            close = '"' + "#" * (h - k - 1)
            end = src.find(close, h + 1)
            return n if end < 0 else end + len(close)
        return j
    if k < n and src[k] == '"':
        k += 1
        while k < n and src[k] != '"':
            k += 2 if src[k] == "\\" else 1
        return min(k + 1, n)
    if k < n and src[k] == "'":
        # A char literal ('x', '\n', '\u{..}'), not a lifetime ('a).
        m = re.match(r"'(?:\\.[^']*|[^'\\])'", src[k:])
        return k + m.end() if m else j
    return j


def call_arguments(src: str, open_paren: int) -> tuple[int, int]:
    """Answers the span of the argument list whose `(` is at `open_paren`."""
    depth = 0
    j = open_paren
    n = len(src)
    while j < n:
        past = skip_literal(src, j)
        if past != j:
            j = past
            continue
        ch = src[j]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
            if depth == 0:
                return open_paren + 1, j
        j += 1
    return open_paren + 1, n


def last_argument_span(src: str, start: int, end: int) -> tuple[int, int]:
    """Answers the span of the last top-level argument of `src[start:end]`,
    without surrounding whitespace or a trailing comma.

    A closure runs to the end of the list, so once an argument starts with
    one (`|..|`, `move |..|`) the rest is that argument: commas in its
    return type (`-> StoreTxnFuture<'_, ()>`) or body never split it.
    """
    depth = 0
    last = start
    j = start
    while j < end:
        past = skip_literal(src, j)
        if past != j:
            j = past
            continue
        ch = src[j]
        if ch == "|" and depth == 0 and src[last:j].strip() in ("", "move", "async move"):
            break
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == "," and depth == 0 and src[j + 1 : end].strip():
            last = j + 1
        j += 1
    lo, hi = last, end
    while lo < hi and src[lo].isspace():
        lo += 1
    while hi > lo and (src[hi - 1].isspace() or src[hi - 1] == ","):
        hi -= 1
    return lo, hi


def last_argument(src: str, start: int, end: int) -> str:
    """Answers the last top-level argument of the list `src[start:end]`
    (see `last_argument_span`)."""
    lo, hi = last_argument_span(src, start, end)
    return src[lo:hi]


def mask_literals(src: str, start: int, end: int) -> str:
    """Answers `src[start:end]` with the contents of string and char
    literals blanked (newlines kept), so a pattern never matches inside a
    literal such as `"rand::"`."""
    out: list[str] = []
    j = start
    while j < end:
        past = skip_literal(src, j)
        if past != j:
            out.append("".join("\n" if c == "\n" else " " for c in src[j:min(past, end)]))
            j = past
            continue
        out.append(src[j])
        j += 1
    return "".join(out)


def store_txn_call_paren(src: str, after_name: int) -> int | None:
    """Answers where the argument list of a `run_store_transaction` call
    opens, skipping a turbofish (`::<T, E>`), or `None` when the name is
    not followed by a call."""
    j = after_name
    n = len(src)
    while j < n and src[j].isspace():
        j += 1
    if src.startswith("::", j):
        j += 2
        while j < n and src[j].isspace():
            j += 1
        if j >= n or src[j] != "<":
            return None
        depth = 0
        while j < n:
            if src[j] == "<":
                depth += 1
            elif src[j] == ">" and src[j - 1] != "-":
                depth -= 1
                if depth == 0:
                    j += 1
                    break
            j += 1
        while j < n and src[j].isspace():
            j += 1
    return j if j < n and src[j] == "(" else None


def check_store_transactions(rel: str, src: str) -> list[str]:
    """Flags store transactions outside the store modules and bodies that
    do more than run database statements.

    `rel` is the repository-relative path, `src` the source with test
    regions and comments already blanked.
    """
    hits: list[str] = []
    # Names are looked for with literal contents blanked (same length, so
    # offsets still index `src`): `"run_store_transaction(&op, body)"` in a
    # string is not a call.
    for m in STORE_TXN_NAME.finditer(mask_literals(src, 0, len(src))):
        # The definition itself (`fn run_store_transaction<..>(`) is not a call.
        head = src[max(0, m.start() - 8) : m.start()]
        if re.search(r"\bfn\s*$", head):
            continue
        paren = store_txn_call_paren(src, m.end())
        if paren is None:
            continue
        line = src.count("\n", 0, m.start()) + 1
        if not rel.startswith(STORE_TXN_ALLOWED_PREFIXES):
            hits.append(
                f"{rel}:{line}: store transactions are opened only by named operations "
                "in bookclerk-library's store modules"
            )
        start, end = call_arguments(src, paren)
        lo, hi = last_argument_span(src, start, end)
        # Only an inline closure can be checked here: a body passed by name
        # (`run_store_transaction(&op, body)`) could read the clock or call
        # a plugin unseen.
        if not re.match(r"(?:move\s*)?\|", src[lo:hi]):
            hits.append(
                f"{rel}:{line}: pass the store transaction body inline as a closure "
                "so it can be checked"
            )
            continue
        # Only the closure runs on each attempt: the other arguments are
        # evaluated once, before the wrapper starts.
        body = mask_literals(src, lo, hi)
        for rx, what in STORE_TXN_FORBIDDEN_IN_BODY:
            for b in rx.finditer(body):
                bline = src.count("\n", 0, lo + b.start()) + 1
                hits.append(
                    f"{rel}:{bline}: a store transaction body {what} (`{b.group(0).strip()}`); "
                    "compute it before the transaction or do it after the commit"
                )
    return hits


def main() -> int:
    files = iter_plugin_sources()
    if not files:
        print("check-db-plugin-isolation: no database plugin sources found", file=sys.stderr)
        return 2
    hits: list[str] = []
    for path in files:
        hits.extend(check_file(path))
    hits.extend(check_cargo_metadata())
    hits.extend(check_test_db_graphs())
    library_files = iter_library_sources()
    for path in library_files:
        hits.extend(check_library_bootstrap_isolation(path))
        hits.extend(check_library_no_backend_ident(path))
    host_files = iter_plugin_host_sources()
    for path in host_files:
        hits.extend(check_plugin_host_isolation(path))
    skip_tests = {"tests.rs", "conformance.rs", "differential.rs"}
    for path in iter_glob_sources(SCHEMA_SPLIT_GLOBS, skip_tests):
        hits.extend(check_no_schema_split(path))
    for path in iter_glob_sources(SQLITE_FALLBACK_GLOBS, skip_tests):
        hits.extend(check_no_sqlite_fallback(path))
    for path in iter_glob_sources(UNPREFIXED_BOOKKEEPING_GLOBS, skip_tests):
        hits.extend(check_prefixed_bookkeeping(path))
    for path in iter_glob_sources(STORE_TXN_SCAN_GLOBS, skip_tests):
        # Test-only modules (`*_tests.rs`, declared under `#[cfg(test)]`)
        # drive the wrapper on purpose.
        if path.name.endswith("_tests.rs"):
            continue
        rel = path.relative_to(ROOT).as_posix()
        src = strip_comments(strip_cfg_test_regions(path.read_text(encoding="utf-8")))
        hits.extend(check_store_transactions(rel, src))
    if hits:
        print("Database plugin isolation violations:", file=sys.stderr)
        for h in hits:
            print(f"  {h}", file=sys.stderr)
        print(
            "Guests must execute host-authored plans only; host selects schema versions. "
            "Host SQL stays canonical; adapters own physical lowering. "
            "Diagnostic engine identity must not admit or generate SQL. "
            "See docs/adr/sql-database-contract.md and docs/plugins/sql-contract/v1.md",
            file=sys.stderr,
        )
        return 1
    print(
        f"ok: {len(files)} database plugin sources + {len(library_files)} library sources "
        f"+ {len(host_files)} plugin-host sources + cargo metadata"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
