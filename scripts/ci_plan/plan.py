"""Selective CI planner for Bookclerk.

Stage 1 (affected analysis) maps changed paths to packages, target types and
non-Cargo surfaces using ``cargo metadata --no-deps`` plus the small
declaration file ``relations.toml`` (relationships Cargo cannot describe).

Stage 2 (prerequisite expansion) turns each selected check into the builds,
installed/staged guests and pinned binaries it needs on a clean runner.

Every package, check and prerequisite records *why* it was selected. Anything
the planner cannot place fails closed to the full suite.
"""

from __future__ import annotations

import json
import re
import subprocess
import tomllib
from collections import defaultdict
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence

RELATIONS_FILE = Path(__file__).resolve().parent / "relations.toml"

# Paths that always force the full suite (exact or prefix).
FULL_SUITE_PATHS = frozenset(
    {
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        # Node.js and uv for every workflow and image (scripts/tests/test_dev_env.py).
        ".tool-versions",
        "scripts/ci-plan.py",
        "scripts/ci-exec.py",
        "scripts/check-store-free-hosts.sh",
        "scripts/generate-api-docs.sh",
    }
)

# Inputs of the Rust reference the docs publish renders from rustdoc JSON:
# a change to any of them (a Rust bump moves rust-toolchain.toml) also renders that
# reference in `api_docs`, so a new rustdoc JSON format fails the pull
# request rather than the publish on main. All of them force the full suite.
RUST_MARKDOWN_PATHS = frozenset(
    {
        "rust-toolchain.toml",
        "scripts/docs-markdown.py",
        "scripts/rustdoc_markdown.py",
        ".github/workflows/docs-publish.yml",
    }
)

FULL_SUITE_PATH_PREFIXES = (
    ".cargo/",
    # nextest profiles: every Rust test run reads them.
    ".config/",
    ".github/workflows/",
    "scripts/ci_plan/",
    "fuzz/",
)

# Fuzz inputs the main workflow never compiles: targets and dictionaries only
# build under the ClusterFuzzLite workflows, which select themselves by path;
# seed corpora are replayed by the owning crate's tests, declared as
# `test_input` in relations.toml (an undeclared corpus stays a full suite).
FUZZ_SELF_SELECTING_PREFIXES = (
    "fuzz/fuzz_targets/",
    "fuzz/dictionaries/",
)
FUZZ_CORPUS_PREFIX = "fuzz/corpus/"
# Oracles shared by a fuzz target and the owning crate's replay test
# (`#[path]`-included); like a corpus they are declared `test_input` in
# relations.toml and an undeclared oracle stays a full suite.
FUZZ_ORACLE_PREFIX = "fuzz/oracles/"

# Crates documented/linted as the public plugin authoring surface.
PUBLISH_CRATES = frozenset(
    {
        "bookclerk-paths",
        "bookclerk-plugin-abi",
        "bookclerk-plugin-abi-sql",
        "bookclerk-plugin-abi-wire",
        "bookclerk-plugin-manifest",
        "bookclerk-plugin-sdk",
    }
)

E2E_PACKAGE = "bookclerk-plugin-e2e"
SDK_PACKAGE = "bookclerk-plugin-sdk"
STORE_FREE_PACKAGES = frozenset({"bookclerk-cli", "bookclerkd", "bookclerk-plugin-host"})
UI_HOST_PACKAGE = "bookclerkd"

# Non-Cargo surfaces.
UI_PREFIX = "ui/"
TS_SDK_PREFIX = "packages/plugin-sdk/"
PY_SDK_PREFIX = "packages/plugin-sdk-python/"
ABI_SYNC_PATHS = frozenset(
    {
        "scripts/gen-plugin-abi.py",
        "scripts/sync-workerd-pin.py",
        "workerd.pin.json",
        # Quotes the pinned compatibility date.
        "docs/plugins/manifest.md",
    }
)
# Shared vectors the TypeScript and Python SDK tests read besides the owning
# crate: fuzz seed corpora (docs/contributing/fuzzing.md) and the host's
# receipt-wrap vector for the isolate adapter batch helpers.
SHARED_SDK_VECTOR_PREFIXES = (
    "fuzz/corpus/db_stream/",
    "crates/bookclerk-library-schema/fixtures/guest_receipt/",
)
DOCS_PREFIX = "docs/"
# The bookclerk.app website (Worker, generator and its tests), the brand
# assets its build copies, the diagnostics collector Worker and the hosted
# demo Worker.
SITE_PREFIX = "tools/site/"
BRAND_PREFIX = "assets/brand/"
COLLECTOR_PREFIX = "tools/diagnostics-collector/"
# Files outside ui/ the `ui_visual` check reads: the app pages check every
# sample API answer against the daemon's OpenAPI document
# (ui/visual/app/openapi.ts).
VISUAL_INPUT_FILES = ("crates/bookclerkd/openapi.json",)
DEMO_PREFIX = "tools/demo/"
# The global catalog Worker (docs/adr/global-catalog.md).
CATALOG_PREFIX = "tools/catalog/"
# The sign-in relay Worker (docs/adr/sign-in-relay.md).
LINK_PREFIX = "tools/link/"
# The Discord bot Worker (docs/adr/discord-bot.md).
DISCORD_PREFIX = "tools/discord/"
# The scripts that train the embedding model. A maintainer runs them by hand;
# the plan job's test_embedding_training.py covers what needs no packages.
EMBEDDING_TRAINING_PREFIX = "tools/embedding-training/"
# The search-words Worker (docs/adr/global-catalog.md). Its Wasm module and
# test model come from crates (relations.toml).
SEARCH_WORDS_PREFIX = "tools/search-words/"
# Run by every Worker check to profile its Worker's startup.
WORKER_STARTUP_FILES = frozenset({"scripts/worker_startup.py", "scripts/worker_startup.toml"})
# Files outside tools/demo/ that its tests read: the route table must give
# every operation in the daemon's OpenAPI document a verdict, and the demo's
# pages must carry the website's footer note, fonts, and the app's mark and
# icons unchanged.
DEMO_TEST_INPUTS = frozenset(
    {
        "crates/bookclerkd/openapi.json",
        "tools/site/src/partials/footer.html",
        "tools/site/src/fonts/literata-v40-latin.woff2",
        "tools/site/src/fonts/literata-v40-latin-ext.woff2",
        "tools/site/src/fonts/source-sans-3-v20-latin.woff2",
        "tools/site/src/fonts/source-sans-3-v20-latin-ext.woff2",
        "tools/site/src/fonts/OFL-literata.txt",
        "tools/site/src/fonts/OFL-sourcesans3.txt",
        "ui/public/bookclerk-mark.svg",
        "ui/public/favicon.ico",
        "ui/public/favicon-32x32.png",
        "ui/public/apple-touch-icon.png",
    }
)
# Files outside tools/site/ that its tests read: the privacy page must name
# every cookie the demo and the diagnostics dashboard set.
SITE_TEST_INPUTS = frozenset(
    {
        "tools/demo/src/inputs.ts",
        "tools/diagnostics-collector/dashboard/auth.ts",
        "tools/diagnostics-collector/dashboard/session.ts",
    }
)
# Files outside tools/diagnostics-collector/ that its tests read: the seed
# corpora and Python oracles its TypeScript ports are fuzzed against (the
# summary comment renderer and the Triage now plan reader; the corpora also
# run in the plan job's Python tests).
COLLECTOR_TEST_INPUT_PREFIXES = (
    "scripts/tests/summary_comment_corpus/",
    "scripts/tests/summary_comment_oracle.py",
    "scripts/tests/diagnostics_plan_corpus/",
    "scripts/tests/diagnostics_plan_oracle.py",
)
# The production image and its build context. No PR check builds them; the
# path-filtered `docker-image.yml` workflow does.
DOCKER_IMAGE_PREFIX = "packaging/docker/"
# The hosted demo's image, layered on the production image. No PR check
# builds it; the path-filtered `demo-deploy.yml` workflow does.
DEMO_IMAGE_PREFIX = "packaging/demo/"
DOCKER_IMAGE_FILES = frozenset({".dockerignore"})
# Repository-wide formatting and Markdown lint (the ``lint`` check): its
# tooling package, its configuration, and the file types it reads.
LINT_PREFIX = "tools/lint/"
LINT_CONFIG_FILES = frozenset({".prettierrc.json", ".prettierignore", ".markdownlint-cli2.jsonc"})
LINT_SUFFIXES = (
    ".md",
    ".ts",
    ".tsx",
    ".js",
    ".mjs",
    ".cjs",
    ".json",
    ".jsonc",
    ".yml",
    ".yaml",
    ".css",
    ".webmanifest",
)
# Files with a lint suffix that both tools skip (.prettierignore).
LINT_SKIPPED_NAMES = frozenset({"package-lock.json"})
# Repository files the website renders as pages of their own
# (tools/site/build.ts `PAGES`, `source`).
SITE_SOURCE_FILES = frozenset({"SECURITY.md"})
# Prose outside `docs/` that no build, test or script reads.
DOC_FILES = frozenset(
    {
        "AGENTS.md",
        "CHANGELOG.md",
        "CLA.md",
        "CODE_OF_CONDUCT.md",
        "CONTRIBUTING.md",
        "LICENSE",
        "README.md",
        "TRADEMARK.md",
        "config/config.example.toml",
    }
)
# Tests and fixtures the plan job runs on every event, before any check.
PLAN_JOB_TEST_PREFIX = "scripts/tests/"
# Scripts that only plan-job tests exercise (the CLA checker, the
# maintainer review check and the signed commits check run in their own workflows, from the default
# branch, and build nothing; the coverage gate
# runs in CI Gate on every run, as does the Web API contract report, Codecov reads its settings itself, and the
# bundle uploader in tools/codecov only runs in coverage-upload.yml; the
# mutation testing plans, reports, settings and starting commit only run in mutation.yml,
# mutation-workers.yml and mutation-python.yml; the merge-queue re-enqueue
# check only runs in merge-queue-requeue.yml; the ClusterFuzzLite artifact
# lookup, the split of the fuzz targets and the choice of a pull request's
# only run inside the cflite-*.yml fuzzing jobs; the demo deploy's
# registry and health readers only run in demo-deploy.yml; the pull request
# lane picker runs in the plan job itself, after the plan is resolved; the
# model pack builder, its pins, check texts and Python packages only run in
# model-packs.yml, which triggers on these paths itself).
PLAN_JOB_SCRIPT_FILES = frozenset(
    {
        "scripts/model_packs.py",
        "scripts/model-packs/models.json",
        "scripts/model-packs/check-texts.json",
        "scripts/model-packs/requirements.in",
        "scripts/model-packs/requirements.txt",
        "scripts/model-packs/build-spm-to-fb.sh",
        "scripts/cla_check.py",
        "scripts/maintainer_review.py",
        "scripts/signed_commits.py",
        "scripts/project_status.py",
        "scripts/cla_branch/README.md",
        "scripts/cla_branch/setup-rulesets.sh",
        "scripts/coverage_gate.py",
        "scripts/coverage_areas.toml",
        "scripts/contract_coverage.py",
        ".github/codecov.yml",
        "tools/codecov/package.json",
        "tools/codecov/package-lock.json",
        "scripts/mutation_report.py",
        "scripts/codeql_languages.py",
        "scripts/codeql_reuse.py",
        "scripts/merge_queue_requeue.py",
        "scripts/ci_lanes.py",
        "scripts/cflite_artifacts.py",
        "scripts/demo_image.py",
        ".cargo/mutants.toml",
        "scripts/stryker_report.py",
        "scripts/stryker.config.json",
        "scripts/mutmut_report.py",
        "scripts/mutation_base.py",
        "scripts/mutation_plan.py",
        "scripts/mutation_security.toml",
        "scripts/fuzz_shard.py",
        "scripts/fuzz_affected.py",
    }
)

KNOWN_TOP_LEVEL = frozenset(
    {
        ".cargo",
        ".config",
        ".cursor",
        ".dockerignore",
        ".devcontainer",
        ".github",
        ".vscode",
        "BookclerkFiles",
        "assets",
        "config",
        "crates",
        "docs",
        "examples",
        "fuzz",
        "packages",
        "packaging",
        "scripts",
        "third_party",
        "tools",
        "ui",
        "AGENTS.md",
        "Cargo.lock",
        "Cargo.toml",
        "CHANGELOG.md",
        "CLA.md",
        "CODE_OF_CONDUCT.md",
        "CONTRIBUTING.md",
        "LICENSE",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "SECURITY.md",
        "TRADEMARK.md",
        "deny.toml",
        "osv-scanner.toml",
        "rust-toolchain.toml",
        ".tool-versions",
        "rustfmt.toml",
        "workerd.pin.json",
        ".gitattributes",
        ".gitignore",
        ".gitmodules",
        *LINT_CONFIG_FILES,
    }
)

# Package-relative directories whose files are only compiled into test,
# bench or example targets (Cargo's default target auto-discovery roots).
TEST_INPUT_DIRS = {"tests": "tests", "benches": "benches", "examples": "examples"}

# Jobs in ``.github/workflows/ci.yml`` and the checks each job executes.
JOB_CHECKS: dict[str, tuple[str, ...]] = {
    "check": (
        "lint",
        "ui",
        "plugin_sdk_abi",
        "python_sdk",
        "workerd_guests",
        "plugin_examples",
        "author_surface",
        "fmt",
        "clippy",
        "clippy_publish",
        "api_docs",
        "doctest",
        "store_free",
        "license_notices",
    ),
    # Unit + integration tests and the staged installation suite each get a
    # runner, so the slowest check no longer waits behind lints and docs.
    "test": ("rust_test",),
    "e2e": ("e2e",),
    # The release build, then the small-VPS envelope on the binaries it just
    # built: the envelope's own `install-platform --release` finds them
    # current, so the hosts are compiled once per run, not twice.
    "release": ("release", "envelope"),
    "confinement": ("confinement",),
    "native-gateway": ("native_gateway",),
    "tray": ("tray",),
    # The desktop window (`bookclerk-desktop --features window`), Linux
    # only: the workspace checks build it without the feature, so the
    # Tauri code is compiled nowhere else.
    "desktop": ("desktop",),
    "postgres": ("postgres",),
    # Ubuntu `rust_test` does not run on windows-latest. This job is the
    # Windows execution of the enrolled CLI startup target and the identity
    # file tests. It is not a substitute for confinement or native-gateway.
    "windows-cluster": ("windows_cluster",),
    # The Workers outside the Cargo workspace: the website's generator and
    # Worker tests, its Lighthouse and axe-core audit, and the diagnostics
    # collector's tests, the hosted demo Worker's tests, the global catalog
    # Worker's tests, the sign-in relay Worker's tests, the Discord bot
    # Worker's tests and the search-words Worker's tests. Only the last one
    # needs the Rust toolchain, for its Wasm module.
    "site": ("site_test", "site_audit", "collector_test", "demo_test", "catalog_test", "link_test", "discord_test", "search_words_test"),
    # The SPA's Storybook stories checked with axe-core and compared with
    # baseline screenshots, inside the pinned Playwright image. No Rust
    # toolchain (docs/contributing/ui/visual-testing.md).
    "ui-visual": ("ui_visual",),
}
CHECK_JOB = {check: job for job, checks in JOB_CHECKS.items() for check in checks}
ALL_CHECKS = tuple(CHECK_JOB)

# Jobs that run each selected check as its own step, gated by a
# ``check_<name>`` plan output.
STEP_GATED_JOBS = ("check", "release", "site")

# Jobs that run other jobs' checks on more OSes, gated by their owning
# jobs' ``job_<name>`` plan outputs. The macOS legs of three matrix jobs
# share one runner so a run asks GitHub for one macOS runner instead of
# three (docs/contributing/ci.md#macos-job); ``test-os`` runs the ``test``
# job's whole `rust_test` suite on Windows, and on macOS ``test-os-build``
# compiles it once and ``test-os-shared`` runs its parts from that build
# (docs/contributing/ci.md#full-suite-on-windows-and-macos). Such a job is
# expected to run when any of its owning jobs is, outside Linux-only pull
# request runs.
OS_LEG_JOBS: dict[str, tuple[str, ...]] = {
    "macos": ("confinement", "native-gateway", "tray"),
    "test-os": ("test",),
    "test-os-build": ("test",),
    "test-os-shared": ("test",),
}

# ``OS_LEG_JOBS`` jobs that run tests only, so a build-only push, which
# compiles and saves caches, skips them: the parts that run from a shared
# macOS test build (docs/contributing/ci.md#full-suite-on-windows-and-macos).
OS_LEG_TEST_ONLY_JOBS = frozenset({"test-os-shared"})

# Jobs that run another job's checks on more OSes and only report: their
# result never reaches CI Gate and their name says "report only", so a
# failure shows in the run without keeping a pull request out of `main`
# while the failures a new leg finds are fixed. None today: ``test-os``
# started here and became an ``OS_LEG_JOBS`` job once each OS had three
# green runs in a row.
REPORT_JOBS: dict[str, tuple[str, ...]] = {}

# Checks in the ``check`` (lint and docs) job that need no Cargo toolchain.
# ``python_sdk`` is not one: its tests launch the ``bookclerk-db-testkit``
# executable (a ``check_input`` in relations.toml), which the check builds.
NON_CARGO_CHECKS = frozenset({"lint", "ui"})

PREREQ_ORDER = ("build", "ensure_workerd", "install_platform", "stage_plugins")


class PlanError(Exception):
    """Hard planner failure — callers escalate to the full suite."""


# ---------------------------------------------------------------------------
# Workspace model


@dataclass
class PackageInfo:
    """One workspace member as seen by the planner."""

    name: str
    manifest_dir: str  # repo-relative, forward slashes, no trailing slash
    tier: str | None = None  # "platform" | "optional" | "example" | None
    supports_doctest: bool = False
    has_benches: bool = False
    has_examples: bool = False
    # Package-relative dirs holding test/bench/example target sources.
    test_input_dirs: dict[str, str] = field(default_factory=dict)


@dataclass
class PackageIndex:
    """Workspace members and their path-dependency edges by kind."""

    by_name: dict[str, PackageInfo]
    dirs: list[tuple[str, str]]  # (manifest_dir, name), longest first
    # dep -> consumers via normal or build edges (compiled into consumers).
    compile_consumers: dict[str, set[str]]
    # dep -> consumers via dev edges (tests/examples/benches/doctests only).
    dev_consumers: dict[str, set[str]]
    workspace_root: str


@dataclass
class Guest:
    """A first-party plugin discovered from ``plugin.toml``."""

    id: str
    tier: str
    runtime: str
    rel_dir: str
    package: str | None
    # An example whose own suite opens its ``[[databases]]`` binding through
    # an SDK test kit: the runner ``bookclerk-plugin test`` picks for it
    # (``npm`` or ``pytest``, see ``plugin_test_runner``), or ``None``.
    plugin_tests: str | None = None


@dataclass
class Relations:
    """Parsed ``relations.toml``."""

    embeds: list[dict[str, Any]]
    test_inputs: list[dict[str, Any]]
    fixtures: list[dict[str, Any]]
    check_inputs: list[dict[str, Any]]
    test_guests: dict[str, dict[str, Any]]
    feature_tests: list[dict[str, Any]]
    postgres_steps: dict[str, str]
    e2e_full_packages: frozenset[str]
    e2e_full_paths: tuple[str, ...]
    runtime_smoke: tuple[str, ...]
    runtime_smoke_packages: frozenset[str]
    platform_jobs: dict[str, frozenset[str]]
    native_gateway_packages: frozenset[str]
    native_gateway_paths: tuple[str, ...]
    windows_cluster_paths: tuple[str, ...]
    desktop_paths: tuple[str, ...]
    envelope_packages: frozenset[str]
    envelope_paths: tuple[str, ...]
    release_shipped: tuple[str, ...]
    release_full_packages: frozenset[str]
    release_full_paths: tuple[str, ...]
    reviewed: list[dict[str, str]]


def load_relations(path: str | Path | None = None) -> Relations:
    """Loads and validates ``relations.toml``."""
    p = Path(path) if path else RELATIONS_FILE
    try:
        raw = tomllib.loads(p.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise PlanError(f"relations: cannot read {p}: {exc}") from exc
    e2e = raw.get("staged_e2e", {})
    release = raw.get("release", {})
    jobs = raw.get("platform_jobs", {})
    gateway = raw.get("native_gateway", {})
    windows_cluster = raw.get("windows_cluster", {})
    desktop = raw.get("desktop", {})
    envelope = raw.get("envelope", {})
    return Relations(
        embeds=list(raw.get("embed", [])),
        test_inputs=list(raw.get("test_input", [])),
        fixtures=list(raw.get("fixture", [])),
        check_inputs=list(raw.get("check_input", [])),
        test_guests=dict(raw.get("test_guests", {})),
        feature_tests=list(raw.get("feature_tests", [])),
        postgres_steps=dict(raw.get("postgres", {}).get("steps", {})),
        e2e_full_packages=frozenset(e2e.get("full_packages", [])),
        e2e_full_paths=tuple(e2e.get("full_paths", [])),
        runtime_smoke=tuple(e2e.get("runtime_smoke", [])),
        runtime_smoke_packages=frozenset(e2e.get("runtime_smoke_packages", [])),
        platform_jobs={k: frozenset(v) for k, v in jobs.items()},
        native_gateway_packages=frozenset(gateway.get("packages", [])),
        native_gateway_paths=tuple(gateway.get("paths", [])),
        windows_cluster_paths=tuple(windows_cluster.get("paths", [])),
        desktop_paths=tuple(desktop.get("paths", [])),
        envelope_packages=frozenset(envelope.get("packages", [])),
        envelope_paths=tuple(envelope.get("paths", [])),
        release_shipped=tuple(release.get("shipped", [])),
        release_full_packages=frozenset(release.get("full_packages", [])),
        release_full_paths=tuple(release.get("full_paths", [])),
        reviewed=list(raw.get("reviewed", [])),
    )


def validate_relations(rel: Relations, index: PackageIndex) -> list[str]:
    """Returns problems (unknown packages) in ``rel`` for ``index``."""
    problems: list[str] = []
    names = set(index.by_name)

    def need(pkg: str, where: str) -> None:
        if pkg not in names:
            problems.append(f"{where}: unknown package `{pkg}`")

    for e in rel.embeds:
        need(e["package"], "embed")
    for f in rel.fixtures:
        for check in f.get("checks", []):
            if check not in CHECK_JOB:
                problems.append(f"fixture: unknown check `{check}`")
    for c in rel.check_inputs:
        for check in c.get("checks", []):
            if check not in CHECK_JOB:
                problems.append(f"check_input: unknown check `{check}`")
    for t in rel.test_inputs:
        need(t["package"], "test_input")
    for pkg, spec in rel.test_guests.items():
        need(pkg, "test_guests")
        for b in spec.get("build", []):
            need(b, f"test_guests.{pkg}.build")
    for f in rel.feature_tests:
        need(f["package"], "feature_tests")
    for step, owner in rel.postgres_steps.items():
        need(owner, f"postgres.steps.{step}")
    for pkg in rel.e2e_full_packages | rel.runtime_smoke_packages:
        need(pkg, "staged_e2e")
    for job, pkgs in rel.platform_jobs.items():
        if job not in CHECK_JOB:
            problems.append(f"platform_jobs: unknown check `{job}`")
        for pkg in pkgs:
            need(pkg, f"platform_jobs.{job}")
    for pkg in rel.native_gateway_packages:
        need(pkg, "native_gateway")
    for pkg in rel.envelope_packages:
        need(pkg, "envelope")
    for pkg in (*rel.release_shipped, *rel.release_full_packages):
        need(pkg, "release")
    return problems


def _norm_path(path: str) -> str:
    norm = path.replace("\\", "/")
    while norm.startswith("./"):
        norm = norm[2:]
    return norm


def _repo_rel(path: str, workspace_root: str) -> str:
    p = Path(path).resolve()
    root = Path(workspace_root).resolve()
    try:
        return _norm_path(str(p.relative_to(root)))
    except ValueError:
        return _norm_path(str(p))


_GLOB_CACHE: dict[str, re.Pattern[str]] = {}


def glob_match(path: str, pattern: str) -> bool:
    """Matches repo-relative ``path`` against a ``*``/``**`` glob."""
    rx = _GLOB_CACHE.get(pattern)
    if rx is None:
        out = []
        i = 0
        while i < len(pattern):
            if pattern.startswith("**/", i):
                out.append("(?:.*/)?")
                i += 3
            elif pattern.startswith("**", i):
                out.append(".*")
                i += 2
            elif pattern[i] == "*":
                out.append("[^/]*")
                i += 1
            elif pattern[i] == "?":
                out.append("[^/]")
                i += 1
            else:
                out.append(re.escape(pattern[i]))
                i += 1
        rx = re.compile("^" + "".join(out) + "$")
        _GLOB_CACHE[pattern] = rx
    return bool(rx.match(path))


def load_metadata(
    workspace_root: str | Path | None = None,
    metadata: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Loads ``cargo metadata --no-deps`` JSON (live or injected)."""
    if metadata is not None:
        return dict(metadata)
    root = Path(workspace_root or Path.cwd())
    try:
        out = subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"],
            cwd=root,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as exc:
        raise PlanError(f"cargo metadata failed: {exc}") from exc
    return json.loads(out)


def package_index_from_metadata(meta: Mapping[str, Any]) -> PackageIndex:
    """Builds the package index and kind-separated reverse edges."""
    workspace_root = _norm_path(meta.get("workspace_root", ""))
    by_name: dict[str, PackageInfo] = {}
    dirs: list[tuple[str, str]] = []

    for pkg in meta.get("packages", []):
        name = pkg["name"]
        manifest_dir = _repo_rel(str(Path(pkg["manifest_path"]).parent), workspace_root)
        if manifest_dir.startswith("crates/bookclerk-plugins/platform/"):
            tier = "platform"
        elif manifest_dir.startswith("crates/bookclerk-plugins/optional/"):
            tier = "optional"
        elif manifest_dir.startswith("examples/plugins-"):
            tier = "example"
        else:
            tier = None
        info = PackageInfo(name=name, manifest_dir=manifest_dir, tier=tier)
        info.test_input_dirs = dict(TEST_INPUT_DIRS)
        for target in pkg.get("targets", []):
            kinds = target.get("kind") or []
            if "lib" in kinds and target.get("doctest", True) is not False:
                info.supports_doctest = True
            if "bench" in kinds:
                info.has_benches = True
            if "example" in kinds:
                info.has_examples = True
            for kind, label in (("test", "tests"), ("bench", "benches"), ("example", "examples")):
                if kind in kinds:
                    src = _repo_rel(str(Path(target["src_path"]).parent), workspace_root)
                    prefix = manifest_dir + "/"
                    if src.startswith(prefix):
                        info.test_input_dirs.setdefault(src[len(prefix) :], label)
        by_name[name] = info
        dirs.append((manifest_dir, name))

    dirs.sort(key=lambda t: len(t[0]), reverse=True)

    compile_consumers: dict[str, set[str]] = defaultdict(set)
    dev_consumers: dict[str, set[str]] = defaultdict(set)
    for pkg in meta.get("packages", []):
        consumer = pkg["name"]
        for dep in pkg.get("dependencies", []):
            dep_name = dep["name"]
            if not dep.get("path") or dep_name not in by_name:
                continue
            # Cargo metadata: kind null = normal, "build", or "dev". Optional
            # normal edges stay compile edges (no feature resolution here).
            if dep.get("kind") == "dev":
                dev_consumers[dep_name].add(consumer)
            else:
                compile_consumers[dep_name].add(consumer)

    return PackageIndex(
        by_name=by_name,
        dirs=dirs,
        compile_consumers=dict(compile_consumers),
        dev_consumers=dict(dev_consumers),
        workspace_root=workspace_root,
    )


def _guest_dir(path: str) -> str:
    """The guest directory ``path`` would sit in, by the tier layouts.

    ``examples/plugins-<name>/...`` and
    ``crates/bookclerk-plugins/<tier>/<name>/...``; any other path yields a
    prefix no guest has.
    """
    parts = path.split("/")
    if parts[:2] == ["crates", "bookclerk-plugins"]:
        return "/".join(parts[:4])
    return "/".join(parts[:2])


def discover_guests(workspace_root: str | Path, index: PackageIndex) -> dict[str, Guest]:
    """First-party guests by manifest id (platform, optional, examples)."""
    root = Path(workspace_root)
    by_dir = {info.manifest_dir: name for name, info in index.by_name.items()}
    out: dict[str, Guest] = {}
    roots = (
        ("platform", root / "crates/bookclerk-plugins/platform", "*"),
        ("optional", root / "crates/bookclerk-plugins/optional", "*"),
        ("example", root / "examples", "plugins-*"),
    )
    for tier, base, pattern in roots:
        if not base.is_dir():
            continue
        for manifest in sorted(base.glob(f"{pattern}/plugin.toml")):
            try:
                data = tomllib.loads(manifest.read_text(encoding="utf-8"))
            except (OSError, tomllib.TOMLDecodeError) as exc:
                raise PlanError(f"cannot parse {manifest}: {exc}") from exc
            rel_dir = _repo_rel(str(manifest.parent), str(root))
            gid = data.get("id")
            if not gid:
                raise PlanError(f"{manifest} has no id")
            out[gid] = Guest(
                id=gid,
                tier=tier,
                runtime=str(data.get("runtime", "native")),
                rel_dir=rel_dir,
                package=by_dir.get(rel_dir),
                plugin_tests=plugin_test_runner(manifest.parent, data) if tier == "example" else None,
            )
    return out


def plugin_test_runner(plugin_dir: Path, manifest: Mapping[str, Any]) -> str | None:
    """The runner ``bookclerk-plugin test`` uses for a database suite here.

    The plugin must declare a ``[[databases]]`` binding. The runner then
    follows ``bookclerk-plugin``'s own choice: ``npm`` when ``package.json``
    has a ``test`` script, else ``pytest`` when there is a ``pyproject.toml``,
    else ``cargo`` when there is a ``Cargo.toml``.

    Args:
        plugin_dir: Directory holding ``plugin.toml``.
        manifest: The parsed ``plugin.toml``.

    Returns:
        ``"npm"``, ``"pytest"``, ``"cargo"``, or ``None`` when there is no
        database suite.

    Raises:
        PlanError: When ``package.json`` exists but is not valid JSON.
    """
    if not manifest.get("databases"):
        return None
    package_json = plugin_dir / "package.json"
    if package_json.is_file():
        try:
            scripts = json.loads(package_json.read_text(encoding="utf-8")).get("scripts") or {}
        except (OSError, ValueError) as exc:
            raise PlanError(f"cannot parse {package_json}: {exc}") from exc
        if isinstance(scripts.get("test"), str):
            return "npm"
    if (plugin_dir / "pyproject.toml").is_file():
        return "pytest"
    if (plugin_dir / "Cargo.toml").is_file():
        return "cargo"
    return None


def example_runners(guest_map: Mapping[str, Guest]) -> list[str]:
    """The runners the database examples' suites need, sorted.

    Args:
        guest_map: Every discovered guest.

    Returns:
        Each distinct :attr:`Guest.plugin_tests` runner (``"cargo"``,
        ``"npm"``, ``"pytest"``).
    """
    return sorted({g.plugin_tests for g in guest_map.values() if g.plugin_tests})


def list_changed_paths(
    base: str,
    head: str,
    workspace_root: str | Path | None = None,
    paths: Sequence[str] | None = None,
) -> list[str]:
    """Changed paths; renames contribute both old and new paths."""
    if paths is not None:
        return sorted({_norm_path(p) for p in paths if p})
    root = Path(workspace_root or Path.cwd())
    try:
        out = subprocess.check_output(
            ["git", "diff", "--name-only", "--no-renames", f"{base}...{head}"],
            cwd=root,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as exc:
        raise PlanError(f"git diff failed: {exc}") from exc
    return sorted({_norm_path(line) for line in out.splitlines() if line.strip()})


# Root manifests whose contents the planner reads: a change confined to
# workspace members (a path-dependency edge, a new member) selects those
# members like their own manifests instead of the full suite.
SCOPED_ROOT_MANIFESTS = ("Cargo.lock", "Cargo.toml")

# ``[workspace]`` keys whose changes ``workspace_manifest_scope`` resolves to
# members; any other root ``Cargo.toml`` change stays a full suite.
SCOPED_WORKSPACE_KEYS = frozenset({"members", "dependencies"})


def _parse_toml(text: str | None) -> dict[str, Any] | None:
    """Parsed TOML, ``{}`` for an absent file, or ``None`` when it does not parse."""
    if text is None:
        return {}
    try:
        return tomllib.loads(text)
    except tomllib.TOMLDecodeError:
        return None


def _lock_packages(lock: Mapping[str, Any]) -> list[dict[str, Any]] | None:
    """The lockfile's ``[[package]]`` entries, or ``None`` when they are not a list of tables."""
    packages = lock.get("package", [])
    if not isinstance(packages, list) or not all(isinstance(p, dict) for p in packages):
        return None
    return packages


def _lock_members(packages: Sequence[Mapping[str, Any]]) -> dict[str, Any] | None:
    """Entries without a ``source`` (workspace and path packages) by name, ``None`` on a bad or repeated name."""
    out: dict[str, Any] = {}
    for pkg in packages:
        if "source" in pkg:
            continue
        name = pkg.get("name")
        if not isinstance(name, str) or name in out:
            return None
        out[name] = pkg
    return out


def _lock_external(packages: Sequence[Mapping[str, Any]]) -> list[Mapping[str, Any]]:
    """Entries with a ``source`` (registry and git), in file order."""
    return [p for p in packages if "source" in p]


def _lock_scope(old: Mapping[str, Any], new: Mapping[str, Any], index: PackageIndex) -> list[str] | None:
    """Members whose lockfile entries changed, or ``None`` when anything else did."""
    if {k: v for k, v in old.items() if k != "package"} != {
        k: v for k, v in new.items() if k != "package"
    }:
        return None
    old_packages, new_packages = _lock_packages(old), _lock_packages(new)
    if old_packages is None or new_packages is None:
        return None
    if _lock_external(old_packages) != _lock_external(new_packages):
        return None
    old_members, new_members = _lock_members(old_packages), _lock_members(new_packages)
    if old_members is None or new_members is None:
        return None
    changed = sorted(
        name
        for name in old_members.keys() | new_members.keys()
        if old_members.get(name) != new_members.get(name)
    )
    # A removed member, or a path package outside the workspace, stays full.
    if any(name not in index.by_name for name in changed):
        return None
    return changed


def _path_dependency_package(
    key: str, spec: Any, index: PackageIndex
) -> str | None:
    """Workspace member a ``[workspace.dependencies]`` path entry names, else ``None``."""
    if not isinstance(spec, dict) or not isinstance(spec.get("path"), str):
        return None
    if "git" in spec or "registry" in spec:
        return None
    rel = _norm_path(spec["path"]).removeprefix("./")
    for manifest_dir, name in index.dirs:
        if manifest_dir == rel:
            return name if name == spec.get("package", key) else None
    return None


def _root_manifest_scope(
    old: Mapping[str, Any], new: Mapping[str, Any], index: PackageIndex
) -> list[str] | None:
    """Members a root ``Cargo.toml`` change touches, or ``None`` for any other change."""
    if {k: v for k, v in old.items() if k != "workspace"} != {
        k: v for k, v in new.items() if k != "workspace"
    }:
        return None
    old_ws, new_ws = old.get("workspace", {}), new.get("workspace", {})
    if not isinstance(old_ws, dict) or not isinstance(new_ws, dict):
        return None
    for key in old_ws.keys() | new_ws.keys():
        if key not in SCOPED_WORKSPACE_KEYS and old_ws.get(key) != new_ws.get(key):
            return None
    touched: set[str] = set()
    old_members = old_ws.get("members", [])
    new_members = new_ws.get("members", [])
    for members in (old_members, new_members):
        if not isinstance(members, list) or not all(isinstance(m, str) for m in members):
            return None
    if set(old_members) - set(new_members):
        # A removed member (or glob) stays full: its files no longer resolve.
        return None
    for added in set(new_members) - set(old_members):
        name = next((n for d, n in index.dirs if d == _norm_path(added)), None)
        if name is None:
            return None
        touched.add(name)
    old_deps = old_ws.get("dependencies", {})
    new_deps = new_ws.get("dependencies", {})
    if not isinstance(old_deps, dict) or not isinstance(new_deps, dict):
        return None
    for key in old_deps.keys() | new_deps.keys():
        if old_deps.get(key) == new_deps.get(key):
            continue
        names = set()
        for spec in (old_deps.get(key), new_deps.get(key)):
            if spec is None:
                continue
            name = _path_dependency_package(key, spec, index)
            if name is None:
                # A registry or git dependency changed: every build may differ.
                return None
            names.add(name)
        touched |= names
    return sorted(touched)


def workspace_manifest_scope(
    path: str, old_text: str | None, new_text: str | None, index: PackageIndex
) -> list[str] | None:
    """Workspace members a root ``Cargo.lock`` or ``Cargo.toml`` change is confined to.

    Args:
        path: ``Cargo.lock`` or ``Cargo.toml`` (repository root).
        old_text: The file at the base, or ``None`` when absent there.
        new_text: The file at the head, or ``None`` when deleted.
        index: The head's workspace model.

    Returns:
        The members whose entries changed (possibly empty), or ``None`` when
        the change reaches past workspace members (a registry or git package,
        the lockfile format, profiles, lints, patches, a removed member) or
        a file does not parse, so the full suite runs.
    """
    if old_text is None or new_text is None:
        return None
    old, new = _parse_toml(old_text), _parse_toml(new_text)
    if old is None or new is None:
        return None
    if path == "Cargo.lock":
        return _lock_scope(old, new, index)
    if path == "Cargo.toml":
        return _root_manifest_scope(old, new, index)
    return None


def _git_show(rev: str, path: str, root: Path) -> str | None:
    """``path`` at ``rev``, or ``None`` when it does not exist there."""
    try:
        return subprocess.check_output(
            ["git", "show", f"{rev}:{path}"], cwd=root, text=True, stderr=subprocess.DEVNULL
        )
    except (OSError, subprocess.CalledProcessError):
        return None


def scoped_root_manifests(
    base: str,
    head: str,
    changed: Sequence[str],
    workspace_root: str | Path | None,
    index: PackageIndex,
) -> dict[str, list[str]]:
    """Changed root manifests confined to workspace members, with those members."""
    root = Path(workspace_root or Path.cwd())
    out: dict[str, list[str]] = {}
    merge_base = base
    try:
        merge_base = subprocess.check_output(
            ["git", "merge-base", base, head], cwd=root, text=True
        ).strip() or base
    except (OSError, subprocess.CalledProcessError):
        return out
    for path in SCOPED_ROOT_MANIFESTS:
        if path not in changed:
            continue
        scope = workspace_manifest_scope(
            path, _git_show(merge_base, path, root), _git_show(head, path, root), index
        )
        if scope is not None:
            out[path] = scope
    return out


def package_for_path(path: str, index: PackageIndex) -> str | None:
    """Workspace package owning ``path`` (longest manifest-dir prefix)."""
    norm = _norm_path(path)
    for manifest_dir, name in index.dirs:
        if norm == manifest_dir or norm.startswith(manifest_dir + "/"):
            return name
    return None


def test_input_kind(path: str, info: PackageInfo) -> str | None:
    """``tests`` / ``benches`` / ``examples`` when ``path`` only feeds those targets."""
    rel = _norm_path(path)[len(info.manifest_dir) + 1 :]
    best: tuple[int, str] | None = None
    for d, kind in info.test_input_dirs.items():
        if rel == d or rel.startswith(d + "/"):
            if best is None or len(d) > best[0]:
                best = (len(d), kind)
    return best[1] if best else None


def _top_level(path: str) -> str:
    return path.split("/", 1)[0]


# ---------------------------------------------------------------------------
# Plan model


@dataclass
class PackageSelection:
    """What runs for one package, and why."""

    compiled: bool = False
    tests: bool = False
    # False when only files under the package's own ``tests/`` changed:
    # ``--lib`` / ``src/``-level suites (postgres steps, Windows gateway
    # ``--lib`` checks) are unaffected.
    unit_tests: bool = False
    benches: bool = False
    examples: bool = False
    doctest: bool = False
    docs: bool = False
    why: list[str] = field(default_factory=list)

    def add_why(self, reason: str) -> None:
        if reason not in self.why:
            self.why.append(reason)


@dataclass
class Plan:
    """A selective (or full) CI plan."""

    full_suite: bool = False
    reasons: list[str] = field(default_factory=list)
    changed_paths: list[str] = field(default_factory=list)
    changed_packages: list[str] = field(default_factory=list)
    packages: dict[str, PackageSelection] = field(default_factory=dict)
    # check id -> {"why": [...], "params": {...}, "prereqs": [...]}
    checks: dict[str, dict[str, Any]] = field(default_factory=dict)
    jobs: dict[str, bool] = field(default_factory=dict)

    def mark_full(self, reason: str) -> None:
        if reason not in self.reasons:
            self.reasons.append(reason)
        self.full_suite = True

    def selected(self, check: str) -> bool:
        return check in self.checks

    def params(self, check: str) -> dict[str, Any]:
        return self.checks.get(check, {}).get("params", {})

    def prereqs(self, check: str) -> list[dict[str, Any]]:
        return self.checks.get(check, {}).get("prereqs", [])

    def lint_packages(self) -> list[str]:
        return sorted(self.packages)

    def test_packages(self) -> list[str]:
        return sorted(n for n, s in self.packages.items() if s.tests and n != E2E_PACKAGE)

    def doc_packages(self) -> list[str]:
        return sorted(n for n, s in self.packages.items() if s.docs)

    def doctest_packages(self) -> list[str]:
        return sorted(n for n, s in self.packages.items() if s.doctest)


# How many parts the `test` job splits a whole-workspace `rust_test` run
# into, and the most a selective run splits into. Each part compiles every
# test binary and runs its share of the tests (`--partition
# count:<part>/<parts>`), so the job takes about a third of the time for
# two more compiles (docs/contributing/ci.md#test-runner-and-retries).
TEST_PARTS = 3
# How many tests one part of a selective `rust_test` run takes before the run
# splits into another part, counted as test attributes in the sources (see
# estimated_tests). A change to a crate most of the workspace depends on,
# such as `bookclerk-library` or `bookclerk-config`, tests about 5,000 of
# them, about 43 minutes in one job; a leaf crate tests a few hundred, too
# few to repay another compile.
TESTS_PER_PART = 1500
# A test function's attribute: `#[test]` or a runtime's `#[tokio::test]`.
_TEST_ATTRIBUTE = re.compile(rb"^[ \t]*#\[(?:[A-Za-z_][A-Za-z0-9_]*::)*test\b", re.M)
# Directories under a package that hold no sources of its own.
_NOT_SOURCES = frozenset({"target", "node_modules", ".git"})


def estimated_tests(index: PackageIndex, packages: Iterable[str]) -> int:
    """Estimates how many tests nextest runs for some workspace members.

    Counts the test attributes (see ``_TEST_ATTRIBUTE``) in the Rust files
    under each package's directory, leaving out files that belong to a
    member nested inside it. Tests a macro generates are not counted; on
    14 December 2026 the estimate for the 22 packages a `bookclerk-library`
    change tests was 5,099 against nextest's 5,084.

    Args:
        index: The workspace members; their directories are read from
            ``index.workspace_root``.
        packages: The member names whose tests run.

    Returns:
        The number of test attributes found; 0 where a directory is missing.
    """
    root = Path(index.workspace_root)
    nested = [d for d, _ in index.dirs]
    total = 0
    for name in sorted(set(packages)):
        info = index.by_name.get(name)
        if info is None:
            continue
        own = info.manifest_dir
        inner = [d for d in nested if d != own and (own == "" or d.startswith(own + "/"))]
        base = root / own
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*.rs")):
            rel = path.relative_to(root).as_posix()
            if _NOT_SOURCES & set(path.relative_to(base).parts) or any(rel.startswith(d + "/") for d in inner):
                continue
            try:
                total += len(_TEST_ATTRIBUTE.findall(path.read_bytes()))
            except OSError:
                continue
    return total


def selective_test_parts(estimate: int) -> int:
    """How many parts a selective `rust_test` run of ``estimate`` tests takes.

    Args:
        estimate: The run's test count from ``estimated_tests``.

    Returns:
        One part per ``TESTS_PER_PART`` tests, rounded up, from 1 to
        ``TEST_PARTS``.
    """
    return max(1, min(TEST_PARTS, -(-estimate // TESTS_PER_PART)))


def _select(plan: Plan, check: str, why: Iterable[str], **params: Any) -> None:
    entry = plan.checks.setdefault(check, {"why": [], "params": {}, "prereqs": []})
    for w in why:
        if w not in entry["why"]:
            entry["why"].append(w)
    entry["params"].update(params)


# ---------------------------------------------------------------------------
# Stage 1 + 2


class _Surfaces:
    """Non-Cargo inputs touched by the change set."""

    def __init__(self) -> None:
        self.ui: list[str] = []
        # Paths that change a page the `ui_visual` check screenshots: the
        # SPA's, the website's and the diagnostics collector's.
        self.visual: list[str] = []
        self.ts_sdk: list[str] = []
        self.python_sdk: list[str] = []
        self.abi: list[str] = []
        self.site: list[str] = []
        self.site_inputs: list[str] = []
        self.collector: list[str] = []
        self.demo: list[str] = []
        self.catalog: list[str] = []
        self.link: list[str] = []
        self.discord: list[str] = []
        self.search_words: list[str] = []
        self.docs: list[str] = []
        self.lint: list[str] = []
        self.e2e_full: list[str] = []
        self.e2e_ids: dict[str, str] = {}
        self.release_full: list[str] = []
        self.native_gateway: list[str] = []
        self.windows_cluster: list[str] = []
        self.desktop: list[str] = []
        self.envelope: list[str] = []
        self.fixture_checks: dict[str, list[str]] = {}
        self.check_input_checks: dict[str, list[str]] = {}
        self.workerd_guests: list[str] = []
        self.plugin_examples: list[str] = []


def build_plan(
    changed_paths: Sequence[str],
    index: PackageIndex,
    relations: Relations | None = None,
    *,
    force_full: bool = False,
    force_full_reason: str | None = None,
    guests: Mapping[str, Guest] | None = None,
    scoped_manifests: Mapping[str, Sequence[str]] | None = None,
) -> Plan:
    """Plans checks for ``changed_paths``.

    ``scoped_manifests`` maps a changed root ``Cargo.lock`` / ``Cargo.toml``
    to the workspace members its change is confined to (see
    ``scoped_root_manifests``); those select the members as if their own
    manifests changed instead of forcing the full suite.
    """
    scoped = dict(scoped_manifests or {})
    rel = relations or load_relations()
    guest_map = dict(guests) if guests is not None else discover_guests(index.workspace_root, index)
    plan = Plan(changed_paths=sorted({_norm_path(p) for p in changed_paths}))

    if force_full:
        plan.mark_full(force_full_reason or "forced by caller")
        return _finalize_full(plan, index, rel, guest_map)
    if not plan.changed_paths:
        return plan

    compiled_seeds: dict[str, list[str]] = defaultdict(list)
    test_seeds: dict[str, dict[str, list[str]]] = defaultdict(lambda: defaultdict(list))
    e2e_direct: list[str] = []
    surf = _Surfaces()
    guest_by_dir = {g.rel_dir: g for g in guest_map.values()}
    changed_pkgs: set[str] = set()

    # A scoped root manifest stands for its members' own manifests, so every
    # rule keyed on a member's manifest path (staged E2E for the launcher,
    # the desktop job, ...) still applies.
    classify = [p for p in plan.changed_paths if p not in scoped]
    for path in sorted(scoped):
        for member in scoped[path]:
            manifest = f"{index.by_name[member].manifest_dir}/Cargo.toml"
            if manifest not in classify:
                classify.append(manifest)

    for path in classify:
        fuzz_input = (
            path.startswith(FUZZ_CORPUS_PREFIX)
            or path.startswith(FUZZ_ORACLE_PREFIX)
            or path.startswith(FUZZ_SELF_SELECTING_PREFIXES)
        )
        # Plan-job-only files under a full-suite prefix (.cargo/mutants.toml)
        # are read by no build or test the planner selects.
        if not fuzz_input and path not in PLAN_JOB_SCRIPT_FILES and (
            path in FULL_SUITE_PATHS or any(path.startswith(p) for p in FULL_SUITE_PATH_PREFIXES)
        ):
            plan.mark_full(f"global path {path}")
            continue
        top = _top_level(path)
        if top not in KNOWN_TOP_LEVEL or ("/" not in path and path not in KNOWN_TOP_LEVEL):
            plan.mark_full(f"unknown top-level path {path}")
            continue
        pkg = package_for_path(path, index)
        if path.endswith("Cargo.toml") and pkg is None:
            plan.mark_full(f"unresolved package manifest {path}")
            continue

        classified = False
        fixture = next(
            (f for f in rel.fixtures if any(glob_match(path, p) for p in f["paths"])), None
        )
        if fixture is not None:
            classified = True
            for check in fixture.get("checks", []):
                surf.fixture_checks.setdefault(check, []).append(path)
        elif pkg is not None:
            classified = True
            changed_pkgs.add(pkg)
            # Smoke-only inputs (its target, support and fixture guest) do
            # not feed the staged installation suite.
            smoke_only = any(glob_match(path, p) for p in rel.native_gateway_paths)
            if pkg == E2E_PACKAGE and not smoke_only:
                e2e_direct.append(path)
            kind = test_input_kind(path, index.by_name[pkg])
            if kind is None:
                compiled_seeds[pkg].append(f"{'smoke input' if smoke_only else 'changed'} {path}")
            else:
                test_seeds[pkg][kind].append(f"{kind} input {path}")

        # A path a check launches at run time (a workspace executable): the
        # check re-runs on top of whatever the owner's own targets select.
        for check_input in rel.check_inputs:
            if any(glob_match(path, p) for p in check_input["paths"]):
                classified = True
                for check in check_input.get("checks", []):
                    surf.check_input_checks.setdefault(check, []).append(path)

        for embed in rel.embeds:
            if path in embed["paths"]:
                compiled_seeds[embed["package"]].append(f"embeds {path}")
                if embed.get("e2e") == "workerd-runtime":
                    for g in guest_map.values():
                        if g.runtime == "workerd":
                            surf.e2e_ids.setdefault(g.id, f"workerd runtime embed {path}")
                classified = True
        for ti in rel.test_inputs:
            if any(glob_match(path, p) for p in ti["paths"]):
                # Declared inputs may feed ``src/`` test modules too.
                test_seeds[ti["package"]]["declared"].append(f"test input {path}")
                classified = True

        if path.startswith(UI_PREFIX):
            surf.ui.append(path)
            surf.visual.append(path)
            classified = True
        if path.startswith(TS_SDK_PREFIX):
            surf.ts_sdk.append(path)
            classified = True
        if path.startswith(PY_SDK_PREFIX):
            surf.python_sdk.append(path)
            classified = True
        if path in ABI_SYNC_PATHS or path.startswith(SHARED_SDK_VECTOR_PREFIXES):
            surf.abi.append(path)
            classified = True
        if path.startswith(SITE_PREFIX) or path.startswith(BRAND_PREFIX) or path in SITE_SOURCE_FILES:
            surf.site.append(path)
            surf.visual.append(path)
            classified = True
        if path.startswith(COLLECTOR_PREFIX):
            surf.collector.append(path)
            surf.visual.append(path)
            classified = True
        if path in VISUAL_INPUT_FILES:
            surf.visual.append(path)
        if path.startswith(DEMO_PREFIX):
            surf.demo.append(path)
            classified = True
        if path.startswith(CATALOG_PREFIX):
            surf.catalog.append(path)
            classified = True
        if path.startswith(LINK_PREFIX):
            surf.link.append(path)
            classified = True
        if path.startswith(DISCORD_PREFIX) or path in (
            "tools/catalog/recommendation.ts",
            "tools/catalog/podcast-cover.ts",
            "tools/catalog/podcast-id.ts",
            "tools/catalog/podcast-links.ts",
        ):
            surf.discord.append(path)
            # The Playwright gallery calls the bot's real response builders,
            # including their shared catalog imports and test-support inputs.
            if path.endswith(".ts") and not path.endswith(".test.ts"):
                surf.visual.append(path)
            classified = True
        if path.startswith(SEARCH_WORDS_PREFIX):
            surf.search_words.append(path)
            classified = True
        if path in WORKER_STARTUP_FILES:
            surf.site.append(path)
            surf.collector.append(path)
            surf.demo.append(path)
            surf.catalog.append(path)
            surf.link.append(path)
            surf.discord.append(path)
            surf.search_words.append(path)
            classified = True
        if path in DEMO_TEST_INPUTS:
            # Also a bookclerkd, website or UI file, classified with its
            # owner above.
            surf.demo.append(path)
        if path in SITE_TEST_INPUTS:
            # Also a demo or collector file, classified with its owner above.
            # Read only by the site's tests, so the audit does not run.
            surf.site_inputs.append(path)
        if path.startswith(COLLECTOR_TEST_INPUT_PREFIXES):
            # Also plan-job test files, classified below.
            surf.collector.append(path)
        if path.startswith(DEMO_IMAGE_PREFIX):
            classified = True
        if path.startswith(DOCKER_IMAGE_PREFIX) or path in DOCKER_IMAGE_FILES:
            classified = True
        if path.startswith(DOCS_PREFIX):
            # The site's tests check the links in the docs it publishes.
            surf.docs.append(path)
        if path.startswith(DOCS_PREFIX) or path in DOC_FILES or path.startswith(PLAN_JOB_TEST_PREFIX) or path in PLAN_JOB_SCRIPT_FILES:
            classified = True
        if path.startswith(EMBEDDING_TRAINING_PREFIX):
            classified = True
        if path.startswith(FUZZ_SELF_SELECTING_PREFIXES):
            classified = True
        if path in LINT_CONFIG_FILES or path.startswith(LINT_PREFIX):
            surf.lint.append(path)
            classified = True
        elif path.endswith(LINT_SUFFIXES) and path.rsplit("/", 1)[-1] not in LINT_SKIPPED_NAMES:
            # Also classified with its owner; Prettier or markdownlint reads it.
            surf.lint.append(path)
        if pkg is None:
            guest = guest_by_dir.get(_guest_dir(path))
            if guest is not None:
                surf.e2e_ids.setdefault(guest.id, f"guest files {path}")
                if guest.tier != "example" and guest.runtime == "workerd":
                    surf.workerd_guests.append(path)
                if guest.plugin_tests:
                    surf.plugin_examples.append(path)
                classified = True
        if any(glob_match(path, p) for p in rel.e2e_full_paths):
            surf.e2e_full.append(path)
        if any(glob_match(path, p) for p in rel.release_full_paths):
            surf.release_full.append(path)
        if any(glob_match(path, p) for p in rel.native_gateway_paths):
            surf.native_gateway.append(path)
        if any(glob_match(path, p) for p in rel.windows_cluster_paths):
            surf.windows_cluster.append(path)
        if any(glob_match(path, p) for p in rel.desktop_paths):
            surf.desktop.append(path)
        if any(glob_match(path, p) for p in rel.envelope_paths):
            surf.envelope.append(path)
            # scripts/bench is not a Cargo package. Classifying it here keeps a
            # harness-only edit from escalating to the full suite.
            classified = True

        if not classified:
            plan.mark_full(f"unclassified path {path}")

    plan.changed_packages = sorted(changed_pkgs)
    if plan.full_suite:
        return _finalize_full(plan, index, rel, guest_map)

    # Compiled closure over normal/build edges.
    sel: dict[str, PackageSelection] = {}
    compiled: set[str] = set()
    stack = [(p, w) for p, ws in compiled_seeds.items() for w in ws]
    while stack:
        name, why = stack.pop()
        s = sel.setdefault(name, PackageSelection())
        s.add_why(why)
        if name in compiled:
            continue
        compiled.add(name)
        for consumer in sorted(index.compile_consumers.get(name, ())):
            stack.append((consumer, f"depends on {name}"))

    for name in compiled:
        info = index.by_name[name]
        s = sel[name]
        s.compiled = s.tests = s.unit_tests = s.docs = True
        s.benches = info.has_benches
        s.examples = info.has_examples
        s.doctest = info.supports_doctest

    # Dev edges: consumers' tests (and doctests), no further propagation.
    for name in sorted(compiled):
        for consumer in sorted(index.dev_consumers.get(name, ())):
            if consumer in compiled:
                continue
            info = index.by_name[consumer]
            s = sel.setdefault(consumer, PackageSelection())
            s.add_why(f"dev-depends on {name}")
            s.tests = s.unit_tests = True
            s.benches = s.benches or info.has_benches
            s.examples = s.examples or info.has_examples
            s.doctest = s.doctest or info.supports_doctest

    # Tests that launch a changed workspace executable re-run (no further
    # propagation); building it for them is a prerequisite, not a selection.
    for consumer, spec in sorted(rel.test_guests.items()):
        launched = sorted(set(spec.get("build", [])) & compiled)
        if not launched or consumer in compiled:
            continue
        s = sel.setdefault(consumer, PackageSelection())
        for g in launched:
            s.add_why(f"tests launch {g}")
        s.tests = s.unit_tests = True

    # Test-input changes: only the owning target type.
    for name, kinds in test_seeds.items():
        s = sel.setdefault(name, PackageSelection())
        for kind, whys in kinds.items():
            for w in whys:
                s.add_why(w)
            if kind == "tests":
                s.tests = True
            elif kind == "declared":
                s.tests = s.unit_tests = True
            elif kind == "benches":
                s.benches = True
            elif kind == "examples":
                s.examples = True

    plan.packages = dict(sorted(sel.items()))
    _select_checks(plan, index, rel, guest_map, surf, compiled, e2e_direct)
    _expand_prereqs(plan, index, rel, guest_map)
    _derive_jobs(plan)
    return plan


def _why(sel: Mapping[str, PackageSelection], names: Iterable[str], label: str) -> list[str]:
    return [f"{label} {n}" for n in sorted(names) if n in sel]


def _select_checks(
    plan: Plan,
    index: PackageIndex,
    rel: Relations,
    guest_map: Mapping[str, Guest],
    surf: _Surfaces,
    compiled: set[str],
    e2e_direct: list[str],
) -> None:
    sel = plan.packages
    lint = set(sel)
    tests = set(plan.test_packages())

    if lint:
        _select(plan, "fmt", [f"{len(lint)} Rust package(s) affected"])
        _select(plan, "clippy", [f"{len(lint)} package(s) to lint"], packages=sorted(lint))
    publish = lint & PUBLISH_CRATES
    if publish:
        _select(plan, "clippy_publish", _why(sel, publish, "publish crate"))
    if SDK_PACKAGE in compiled:
        _select(plan, "author_surface", [f"{SDK_PACKAGE} compiled"])

    abi_why = (
        [f"path {p}" for p in surf.ts_sdk + surf.python_sdk + surf.abi]
        + _why(sel, compiled & PUBLISH_CRATES, "publish crate compiled")
    )
    if abi_why:
        _select(plan, "plugin_sdk_abi", abi_why)
        _select(plan, "python_sdk", abi_why)
    # First-party workerd guests type-check against the TypeScript SDK.
    guests_why = [f"path {p}" for p in surf.workerd_guests + surf.ts_sdk]
    if guests_why and any(g.tier != "example" and g.runtime == "workerd" for g in guest_map.values()):
        _select(plan, "workerd_guests", guests_why)
    # Database examples run their suites against their SDK's test kit: the
    # TypeScript SDK for `npm` suites, the Python SDK for `pytest` ones. A
    # `cargo` example is a workspace package, so it is selected whenever its
    # tests are affected: its own sources or tests, the Rust SDK, or the kit
    # it opens the binding with (a dev-dependency).
    runners = example_runners(guest_map)
    examples_why = [f"path {p}" for p in surf.plugin_examples]
    if "npm" in runners:
        examples_why += [f"path {p}" for p in surf.ts_sdk]
    if "pytest" in runners:
        examples_why += [f"path {p}" for p in surf.python_sdk]
    cargo_examples = {g.package for g in guest_map.values() if g.plugin_tests == "cargo" and g.package}
    examples_why += _why(sel, (compiled | tests) & cargo_examples, "database example affected")
    if examples_why:
        _select(plan, "plugin_examples", examples_why)
    for check, paths in surf.fixture_checks.items():
        _select(plan, check, [f"shared fixture {p}" for p in paths])
    for check, paths in surf.check_input_checks.items():
        _select(plan, check, [f"check input {p}" for p in paths])
    _record_example_runners(plan, guest_map)
    if surf.lint:
        _select(plan, "lint", [f"path {p}" for p in surf.lint])

    site_why = [f"path {p}" for p in surf.site]
    if site_why or surf.docs or surf.site_inputs:
        _select(
            plan,
            "site_test",
            site_why + [f"site links into {p}" for p in surf.docs] + [f"site test input {p}" for p in surf.site_inputs],
        )
    if site_why:
        _select(plan, "site_audit", site_why)
    if surf.collector:
        _select(plan, "collector_test", [f"path {p}" for p in surf.collector])
    if surf.demo:
        _select(plan, "demo_test", [f"path {p}" for p in surf.demo])
    if surf.catalog:
        _select(plan, "catalog_test", [f"path {p}" for p in surf.catalog])
    if surf.link:
        _select(plan, "link_test", [f"path {p}" for p in surf.link])
    if surf.discord:
        _select(plan, "discord_test", [f"path {p}" for p in surf.discord])
    if surf.search_words:
        _select(plan, "search_words_test", [f"path {p}" for p in surf.search_words])

    ui_why = [f"path {p}" for p in surf.ui]
    if UI_HOST_PACKAGE in compiled:
        ui_why.append(f"{UI_HOST_PACKAGE} serves ui/dist")
    if ui_why:
        _select(plan, "ui", ui_why)
    if surf.visual:
        # Only the SPA's own sources change what a story renders, and only the
        # website's and the collector's sources what their pages render (the
        # website's docs pages are screenshotted from a fixture, not docs/).
        _select(plan, "ui_visual", [f"path {p}" for p in surf.visual])

    doc_pkgs = plan.doc_packages()
    if doc_pkgs or surf.ts_sdk or surf.ui or surf.python_sdk:
        _select(
            plan,
            "api_docs",
            [f"{len(doc_pkgs)} compiled package(s)"] if doc_pkgs else ["non-Rust doc surface"],
            rust_packages=doc_pkgs,
            typescript=bool(surf.ts_sdk),
            ui=bool(surf.ui),
            python=bool(surf.python_sdk),
        )
    doctests = plan.doctest_packages()
    if doctests:
        _select(plan, "doctest", [f"{len(doctests)} doctestable package(s)"], packages=doctests)

    store_free = compiled & STORE_FREE_PACKAGES
    if store_free:
        _select(plan, "store_free", _why(sel, store_free, "compiled"))

    # Nearly every crate ends up in some package, and the check is quick.
    if compiled:
        _select(plan, "license_notices", [f"{len(compiled)} compiled package(s)"])

    benches = sorted(n for n, s in sel.items() if s.benches and index.by_name[n].has_benches)
    examples = sorted(n for n, s in sel.items() if s.examples and index.by_name[n].has_examples)
    feature_tests = [
        {"package": f["package"], "features": list(f["features"])}
        for f in rel.feature_tests
        if f["package"] in tests
    ]
    if tests or benches or examples:
        estimate = estimated_tests(index, tests)
        parts = selective_test_parts(estimate)
        _select(
            plan,
            "rust_test",
            [f"{len(tests)} package(s) with tests (about {estimate:,} tests, {parts} part(s))"],
            packages=sorted(tests),
            parts=parts,
            benches=benches,
            examples=examples,
            feature_tests=feature_tests,
        )

    # E2E: full beats subsets; subsets union; prerequisites add nothing.
    full_why = [f"e2e crate {p}" for p in e2e_direct]
    full_why += [
        f"direct source change in {n}"
        for n in sorted(rel.e2e_full_packages)
        if n in sel and any(w.startswith("changed ") for w in sel[n].why)
    ]
    full_why += [f"inventory path {p}" for p in surf.e2e_full]
    if full_why:
        _select(plan, "e2e", full_why, scope="full")
    else:
        ids: dict[str, str] = dict(surf.e2e_ids)
        for g in guest_map.values():
            if g.package and g.package in compiled:
                ids.setdefault(g.id, f"guest package {g.package} compiled")
        if compiled & rel.runtime_smoke_packages:
            for gid in rel.runtime_smoke:
                ids.setdefault(gid, "runtime smoke for shared host runtime")
        if ids:
            _select(
                plan,
                "e2e",
                [f"{gid}: {w}" for gid, w in sorted(ids.items())],
                scope=sorted(ids),
            )

    unit = {n for n, s in sel.items() if s.unit_tests}
    for check in ("confinement", "tray"):
        hit = lint & rel.platform_jobs.get(check, frozenset())
        if hit:
            _select(plan, check, _why(sel, hit, "affected"))

    # Shipped launch-path code (Cargo-compiled closure), not test-only edits.
    gateway_why = _why(sel, compiled & rel.native_gateway_packages, "launch path compiled")
    gateway_why += [f"smoke input {p}" for p in surf.native_gateway]
    if gateway_why:
        _select(plan, "native_gateway", gateway_why)

    if surf.desktop:
        _select(plan, "desktop", [f"desktop window input {p}" for p in surf.desktop])

    if surf.windows_cluster:
        _select(
            plan,
            "windows_cluster",
            [f"windows cluster input {p}" for p in surf.windows_cluster],
        )

    envelope_why = [f"envelope input {p}" for p in surf.envelope]
    envelope_why += _why(sel, compiled & rel.envelope_packages, "envelope path compiled")
    if envelope_why:
        _select(plan, "envelope", envelope_why)

    steps = [step for step, owner in rel.postgres_steps.items() if owner in unit]
    if steps:
        owners = sorted({rel.postgres_steps[s] for s in steps})
        _select(plan, "postgres", [f"{o} tests selected" for o in owners], steps=steps)

    release_full_why = [f"packaging input {p}" for p in surf.release_full]
    release_full_why += [
        f"direct change in {n}"
        for n in sorted(rel.release_full_packages)
        if n in sel and any(w.startswith("changed ") for w in sel[n].why)
    ]
    shipped = [n for n in rel.release_shipped if n in compiled]
    if release_full_why:
        _select(plan, "release", release_full_why, mode="full")
    elif shipped:
        _select(plan, "release", [f"shipped binary {n} compiled" for n in shipped], mode="affected", packages=shipped)


def _record_example_runners(plan: Plan, guest_map: Mapping[str, Guest]) -> None:
    """Name the test runners a selected ``plugin_examples`` check needs.

    However the check was selected (an example's files, an SDK, the kit, or
    the full suite), the job installs Node for ``npm`` suites and uv for
    ``pytest`` ones from this list; ``cargo`` suites need neither, and the
    job runs only the examples whose runner is listed.

    Args:
        plan: The plan being built.
        guest_map: Every discovered guest.
    """
    if plan.selected("plugin_examples"):
        plan.checks["plugin_examples"]["params"]["runners"] = example_runners(guest_map)


def _finalize_full(
    plan: Plan, index: PackageIndex, rel: Relations, guest_map: Mapping[str, Guest]
) -> Plan:
    """Every package, check and prerequisite at full scope."""
    reason = "full suite: " + "; ".join(plan.reasons)
    plan.packages = {}
    for name, info in sorted(index.by_name.items()):
        plan.packages[name] = PackageSelection(
            compiled=True,
            tests=True,
            benches=info.has_benches,
            examples=info.has_examples,
            doctest=info.supports_doctest,
            docs=True,
            why=["full suite"],
        )
    why = [reason]
    plan.checks = {}
    for check in ALL_CHECKS:
        _select(plan, check, why)
    plan.checks["clippy"]["params"] = {"workspace": True}
    plan.checks["api_docs"]["params"] = {"all": True}
    if RUST_MARKDOWN_PATHS.intersection(plan.changed_paths):
        plan.checks["api_docs"]["params"]["rust_markdown"] = True
    plan.checks["doctest"]["params"] = {"workspace": True}
    plan.checks["rust_test"]["params"] = {
        "workspace": True,
        "exclude": [E2E_PACKAGE],
        "benches": sorted(n for n, i in index.by_name.items() if i.has_benches),
        "examples": sorted(n for n, i in index.by_name.items() if i.has_examples),
        "feature_tests": [
            {"package": f["package"], "features": list(f["features"])} for f in rel.feature_tests
        ],
    }
    plan.checks["e2e"]["params"] = {"scope": "full"}
    plan.checks["release"]["params"] = {"mode": "full"}
    plan.checks["postgres"]["params"] = {"steps": list(rel.postgres_steps)}
    _record_example_runners(plan, guest_map)
    _expand_prereqs(plan, index, rel, guest_map)
    _derive_jobs(plan)
    return plan


def _prereq(plan: Plan, check: str, kind: str, why: str, **args: Any) -> None:
    items = plan.checks[check]["prereqs"]
    for item in items:
        if item["kind"] == kind:
            if "packages" in args:
                merged = list(item.get("packages", []))
                for p in args["packages"]:
                    if p not in merged:
                        merged.append(p)
                item["packages"] = merged
            if why not in item["why"]:
                item["why"].append(why)
            return
    items.append({"kind": kind, "why": [why], **args})
    items.sort(key=lambda i: PREREQ_ORDER.index(i["kind"]))


def _expand_prereqs(
    plan: Plan, index: PackageIndex, rel: Relations, guest_map: Mapping[str, Guest]
) -> None:
    """Stage 2: builds, pinned binaries, installs and staging per check."""
    if plan.selected("rust_test"):
        params = plan.params("rust_test")
        if params.get("workspace"):
            tested = [n for n in index.by_name if n not in params.get("exclude", [])]
        else:
            tested = list(params.get("packages", []))
        tested += [f["package"] for f in params.get("feature_tests", [])]
        for pkg in sorted(set(tested)):
            spec = rel.test_guests.get(pkg)
            if not spec:
                continue
            if spec.get("build"):
                _prereq(plan, "rust_test", "build", f"{pkg} tests launch them", packages=list(spec["build"]))
            if spec.get("ensure_workerd"):
                _prereq(plan, "rust_test", "ensure_workerd", f"{pkg} tests spawn through pinned workerd")

    if plan.selected("e2e"):
        scope = plan.params("e2e")["scope"]
        if scope == "full":
            ids = sorted(guest_map)
        else:
            ids = sorted(set(scope) | {g.id for g in guest_map.values() if g.tier == "platform"})
        native = [
            guest_map[i].package
            for i in ids
            if i in guest_map and guest_map[i].runtime != "workerd" and guest_map[i].package
        ]
        _prereq(
            plan,
            "e2e",
            "build",
            "launcher, jail and native guests for the staged installation",
            packages=["bookclerk-jail", "bookclerk-workerd", *sorted(set(native))],
        )
        _prereq(plan, "e2e", "ensure_workerd", "guests run behind pinned workerd")
        _prereq(plan, "e2e", "install_platform", "platform guests live in FILES_DIR")
        staged = [i for i in ids if i in guest_map and guest_map[i].tier != "platform"]
        if scope == "full":
            _prereq(plan, "e2e", "stage_plugins", "full installation", all=True)
        else:
            _prereq(plan, "e2e", "stage_plugins", "scoped guests", plugins=staged)

    if plan.selected("postgres") and "rpc_like" in plan.params("postgres").get("steps", []):
        _prereq(
            plan,
            "postgres",
            "build",
            "rpc_like spawns the postgres guest through workerd + jail",
            packages=["bookclerk-plugin-database-postgres", "bookclerk-workerd", "bookclerk-jail"],
        )
        _prereq(plan, "postgres", "ensure_workerd", "rpc_like spawns through pinned workerd")

    if plan.selected("native_gateway"):
        _prereq(
            plan,
            "native_gateway",
            "build",
            "the smoke spawns its guest through bookclerk-jail + bookclerk-workerd",
            packages=["bookclerk-jail", "bookclerk-workerd"],
        )
        _prereq(plan, "native_gateway", "ensure_workerd", "the front door runs pinned workerd")

    if plan.selected("windows_cluster"):
        _prereq(
            plan,
            "windows_cluster",
            "build",
            "library_secret_startup stages the sqlite guest and spawns it through jail + bookclerk-workerd",
            packages=[
                "bookclerk-plugin-database-sqlite",
                "bookclerk-jail",
                "bookclerk-workerd",
            ],
        )
        _prereq(
            plan,
            "windows_cluster",
            "ensure_workerd",
            "library_secret_startup spawns through pinned workerd",
        )


def _derive_jobs(plan: Plan) -> None:
    plan.jobs = {job: any(c in plan.checks for c in checks) for job, checks in JOB_CHECKS.items()}


def full_plan(
    index: PackageIndex,
    relations: Relations | None = None,
    *,
    reason: str,
    guests: Mapping[str, Guest] | None = None,
    changed_paths: Sequence[str] = (),
) -> Plan:
    """Full-suite plan (``main`` / ``merge_group`` / shadow execution)."""
    return build_plan(
        changed_paths,
        index,
        relations,
        force_full=True,
        force_full_reason=reason,
        guests=guests,
    )


def plan_from_event(
    *,
    base: str | None,
    head: str | None,
    workspace_root: str | Path | None = None,
    metadata: Mapping[str, Any] | None = None,
    paths: Sequence[str] | None = None,
    force_full: bool = False,
    relations: Relations | None = None,
) -> Plan:
    """Plans from a git range (or explicit paths); errors escalate to full."""
    changed: list[str] = []
    try:
        meta = load_metadata(workspace_root, metadata)
        index = package_index_from_metadata(meta)
        rel = relations or load_relations()
        problems = validate_relations(rel, index)
        if problems:
            raise PlanError("; ".join(problems))
        guests = discover_guests(workspace_root or index.workspace_root, index)
        if paths is None and (not base or not head):
            raise PlanError("base and head SHAs are required unless --paths is provided")
        changed = list_changed_paths(base or "", head or "", workspace_root, paths)
        # Only a git range has contents to compare; explicit paths stay full.
        scoped = (
            scoped_root_manifests(base or "", head or "", changed, workspace_root, index)
            if paths is None and not force_full
            else {}
        )
        return build_plan(
            changed,
            index,
            rel,
            force_full=force_full,
            force_full_reason="forced (main / merge_group)",
            guests=guests,
            scoped_manifests=scoped,
        )
    except PlanError as exc:
        # A recoverable error (for example an unavailable diff) still runs the
        # normal full plan. An incomplete handwritten plan is not executable:
        # without metadata or the guest inventory, resolve must fail.
        reason = f"planner error: {exc}"
        try:
            meta = load_metadata(workspace_root, metadata)
            index = package_index_from_metadata(meta)
            rel = relations or load_relations()
            guests = discover_guests(workspace_root or index.workspace_root, index)
        except PlanError as blocked:
            raise PlanError(
                f"{reason}; cannot build a prerequisite-complete full plan "
                f"(metadata, relations, and guest inventory are required): {blocked}"
            ) from blocked
        return build_plan(
            changed, index, rel, force_full=True, force_full_reason=reason, guests=guests
        )


# ---------------------------------------------------------------------------
# Serialization


def plan_to_dict(plan: Plan) -> dict[str, Any]:
    return asdict(plan)


def plan_from_dict(data: Mapping[str, Any]) -> Plan:
    plan = Plan(
        full_suite=bool(data["full_suite"]),
        reasons=list(data["reasons"]),
        changed_paths=list(data["changed_paths"]),
        changed_packages=list(data["changed_packages"]),
        checks={k: dict(v) for k, v in data["checks"].items()},
        jobs=dict(data["jobs"]),
    )
    plan.packages = {k: PackageSelection(**v) for k, v in data["packages"].items()}
    return plan


def plan_to_json(plan: Plan) -> str:
    return json.dumps(plan_to_dict(plan), indent=2, sort_keys=True) + "\n"


def _fmt_prereq(p: Mapping[str, Any]) -> str:
    kind = p["kind"]
    if kind == "build":
        return "build " + ", ".join(p["packages"])
    if kind == "stage_plugins":
        return "stage all" if p.get("all") else "stage " + (", ".join(p["plugins"]) or "(platform only)")
    return kind.replace("_", "-")


# Why a summary row reads "deferred" (see ``scripts/ci_plan/execute.py``).
DEFERRED_DRAFT = "draft pull request, runs when ready for review"
DEFERRED_REASONS = {"windows_cluster": "Windows, runs in the merge queue"}


def plan_to_summary(plan: Plan, title: str = "CI plan", deferred: Iterable[str] = ()) -> str:
    """Markdown summary of ``plan``.

    Args:
        plan: The plan to describe.
        title: The section heading.
        deferred: Checks a pull request run left for later (the ready run
            or the merge queue); they read ``deferred`` with the reason
            rather than ``not affected``.

    Returns:
        The summary as Markdown.
    """
    waiting = frozenset(deferred)
    lines = [f"## {title}", "", f"- **full_suite:** `{plan.full_suite}`"]
    for r in plan.reasons:
        lines.append(f"  - {r}")
    lines.append(f"- **changed paths:** {len(plan.changed_paths)}")
    lines.append(f"- **changed packages:** {', '.join(plan.changed_packages) or '(none)'}")
    lines.append("")
    lines.append("### Jobs")
    lines.append("")
    for job, on in plan.jobs.items():
        lines.append(f"- `{job}`: **{'run' if on else 'skip'}**")
    lines.append("")
    lines.append("### Checks")
    lines.append("")
    lines.append("| Check | Why | Prerequisites |")
    lines.append("| --- | --- | --- |")
    for check in ALL_CHECKS:
        if check in waiting:
            lines.append(f"| `{check}` | deferred: {DEFERRED_REASONS.get(check, DEFERRED_DRAFT)} | |")
            continue
        if check not in plan.checks:
            lines.append(f"| `{check}` | skip: not affected | |")
            continue
        entry = plan.checks[check]
        why = "; ".join(entry["why"][:4]) + (" …" if len(entry["why"]) > 4 else "")
        pre = "; ".join(_fmt_prereq(p) for p in entry["prereqs"])
        lines.append(f"| `{check}` | {why} | {pre} |")
    if not plan.full_suite and plan.packages:
        lines.append("")
        lines.append("### Packages")
        lines.append("")
        lines.append("| Package | Scope | Why |")
        lines.append("| --- | --- | --- |")
        for name, s in plan.packages.items():
            scope = [
                k
                for k, on in (
                    ("compiled", s.compiled),
                    ("tests", s.tests),
                    ("benches", s.benches),
                    ("examples", s.examples),
                    ("doctest", s.doctest),
                )
                if on
            ] or ["lint"]
            lines.append(f"| `{name}` | {', '.join(scope)} | {'; '.join(s.why[:3])} |")
    lines.append("")
    return "\n".join(lines)
