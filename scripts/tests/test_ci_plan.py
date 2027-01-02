#!/usr/bin/env python3
"""Unit tests for scripts/ci_plan (no live git history required).

Scenario tests assert the *executed* plan: selected checks, their
prerequisites, and the exact commands ``ci-exec.py run`` would issue.
"""

from __future__ import annotations

import copy
import dataclasses
import importlib.util
import json
import random
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
REPO = SCRIPTS.parent
sys.path.insert(0, str(SCRIPTS))

from ci_plan import execute  # noqa: E402
from ci_plan.execute import (  # noqa: E402
    BUILD_ONLY_HOSTED_CHECKS,
    BUILD_ONLY_JOBS,
    DRAFT_JOBS,
    NEXTEST_RUN,
    QUEUE_ONLY_CHECKS,
    SCHEMA_VERSION,
    TEST_PARTS,
    Command,
    Context,
    ExecError,
    build_only_command,
    execution_mode,
    expected_jobs,
    gate,
    job_outputs,
    planned_commands,
    resolve,
    run_check,
    validate,
)
from ci_plan.github_paths import (  # noqa: E402
    github_actions_file_path,
    open_github_actions_append,
)
from ci_plan.plan import (  # noqa: E402
    ALL_CHECKS,
    DEMO_TEST_INPUTS,
    E2E_PACKAGE,
    JOB_CHECKS,
    OS_LEG_JOBS,
    SITE_SOURCE_FILES,
    SITE_TEST_INPUTS,
    STEP_GATED_JOBS,
    TESTS_PER_PART,
    PackageIndex,
    PackageInfo,
    build_plan,
    estimated_tests,
    selective_test_parts,
    discover_guests,
    plugin_test_runner,
    glob_match,
    list_changed_paths,
    load_relations,
    package_for_path,
    package_index_from_metadata,
    PlanError,
    plan_from_dict,
    plan_from_event,
    plan_to_dict,
    plan_to_json,
    plan_to_summary,
    validate_relations,
    workspace_manifest_scope,
)

FIXTURES = Path(__file__).resolve().parent / "ci_plan_fixtures"
META = json.loads((FIXTURES / "workspace_metadata.json").read_text(encoding="utf-8"))
INDEX = package_index_from_metadata(META)
# The fixture's members rooted at this checkout, so the planner's test
# estimate (estimated_tests) reads the real sources; INDEX's root does not
# exist, so its estimates are 0 and every selective run stays in one part.
SOURCE_INDEX = dataclasses.replace(INDEX, workspace_root=str(REPO))
RELATIONS = load_relations()
GUESTS = discover_guests(REPO, INDEX)
WORKERD_RUNTIME = sorted(g.id for g in GUESTS.values() if g.runtime == "workerd")


def plan(*paths: str, index=INDEX):
    return build_plan(list(paths), index, RELATIONS, guests=GUESTS)


def artifact(p, mode: str = "selective") -> dict:
    return {
        "schema_version": SCHEMA_VERSION,
        "execution_id": "fixtureexec0001",
        "run_id": "1",
        "event": "pull_request",
        "base_sha": "b",
        "head_sha": "h",
        "checkout_sha": "c",
        "selective_ci": "1",
        "mode": mode,
        "build_only": False,
        "draft": False,
        "linux_only": False,
        "deferred": [],
        "predicted": plan_to_dict(p),
        "execution": plan_to_dict(p),
    }


CTX = Context(
    workspace=Path("/ws"),
    os_name="Linux",
    tmp=Path("/tmp/x"),
    files_dir=Path("/tmp/x/files"),
    artifacts=Path("/tmp/x/art"),
)


def commands(p, check: str) -> list[list[str]]:
    return [c.argv for _, c in planned_commands(artifact(p), check, CTX)]


def check_argv(p, check: str) -> list[list[str]]:
    """Check commands only (no prerequisites)."""
    return [c.argv for key, c in planned_commands(artifact(p), check, CTX) if not key]


class WorkspaceModelTests(unittest.TestCase):
    def test_fixture_matches_live_workspace_members(self) -> None:
        if shutil.which("cargo") is None:
            self.skipTest("cargo not installed")
        live = json.loads(
            subprocess.check_output(
                ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=REPO, text=True
            )
        )
        self.assertEqual(
            sorted(p["name"] for p in META["packages"]),
            sorted(p["name"] for p in live["packages"]),
            "regenerate scripts/tests/ci_plan_fixtures/workspace_metadata.json "
            "(cargo metadata --no-deps --format-version 1)",
        )

    def test_relations_reference_real_packages(self) -> None:
        self.assertEqual(validate_relations(RELATIONS, INDEX), [])

    def test_dev_edges_are_separate_from_compile_edges(self) -> None:
        # library dev-depends on the sqlite guest; that edge must not make
        # sqlite changes recompile library's production consumers.
        self.assertIn("bookclerk-library", INDEX.dev_consumers["bookclerk-plugin-database-sqlite"])
        self.assertNotIn(
            "bookclerk-library", INDEX.compile_consumers.get("bookclerk-plugin-database-sqlite", set())
        )

    def test_sdk_no_longer_depends_on_workerd(self) -> None:
        self.assertNotIn(
            "bookclerk-plugin-sdk", INDEX.compile_consumers.get("bookclerk-workerd", set())
        )
        self.assertIn(
            "bookclerk-plugin-tools", INDEX.compile_consumers["bookclerk-workerd"]
        )

    def test_guest_inventory(self) -> None:
        self.assertEqual(GUESTS["audible"].package, "bookclerk-plugin-source-audible")
        self.assertEqual(GUESTS["libro"].runtime, "workerd")
        self.assertIsNone(GUESTS["libro"].package)
        self.assertEqual(GUESTS["sqlite"].tier, "platform")
        self.assertEqual(GUESTS["echo_workerd_ts"].runtime, "workerd")
        self.assertIsNone(GUESTS["echo_workerd_ts"].package)

    def test_glob_match(self) -> None:
        self.assertTrue(glob_match("crates/bookclerk-plugins/optional/source-libro/plugin.toml", "crates/bookclerk-plugins/*/*/plugin.toml"))
        self.assertFalse(glob_match("crates/bookclerk-plugin-abi/fixtures/tools/x/plugin.toml", "crates/bookclerk-plugins/*/*/plugin.toml"))
        self.assertTrue(glob_match("a/b/c.rs", "a/**"))
        self.assertTrue(glob_match("plugin.toml", "**/plugin.toml"))

    def test_package_for_path_counts_every_file(self) -> None:
        self.assertEqual(package_for_path("crates/bookclerk-config/README.md", INDEX), "bookclerk-config")


class ScenarioTests(unittest.TestCase):
    def test_docs_only_runs_the_site_link_check_and_lint(self) -> None:
        p = plan("docs/internals/architecture.md", "docs/README.md")
        self.assertFalse(p.full_suite)
        self.assertEqual(sorted(p.checks), ["lint", "site_test"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site"})

    def test_site_only_runs_the_site_checks(self) -> None:
        p = plan("tools/site/worker.ts", "tools/site/src/site.css")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["lint", "site_audit", "site_test", "ui_visual"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site", "ui-visual"})

    def test_brand_assets_run_the_site_checks(self) -> None:
        p = plan("assets/brand/README.md")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["lint", "site_audit", "site_test", "ui_visual"])

    def test_collector_only_runs_its_tests(self) -> None:
        p = plan("tools/diagnostics-collector/worker.ts")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["collector_test", "lint", "ui_visual"])

    def test_collector_test_type_checks_before_testing(self) -> None:
        art = artifact(plan("tools/diagnostics-collector/worker.ts"))
        labels = [c.label for _, c in planned_commands(art, "collector_test", CTX)]
        self.assertEqual(
            labels,
            [
                "npm ci (tools/diagnostics-collector)",
                "tsc (tools/diagnostics-collector)",
                "oxlint (tools/diagnostics-collector)",
                "npm test (tools/diagnostics-collector)",
            ],
        )

    def test_demo_only_runs_its_tests(self) -> None:
        p = plan("tools/demo/src/app.ts", "tools/demo/corpus/route/acquire")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["demo_test", "lint"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site"})

    def test_demo_test_type_checks_before_testing(self) -> None:
        art = artifact(plan("tools/demo/src/app.ts"))
        labels = [c.label for _, c in planned_commands(art, "demo_test", CTX)]
        self.assertEqual(
            labels, ["npm ci (tools/demo)", "tsc (tools/demo)", "oxlint (tools/demo)", "npm test (tools/demo)"]
        )

    def test_catalog_only_runs_its_tests(self) -> None:
        p = plan("tools/catalog/inflate.ts", "tools/catalog/corpus/ol_dump/work.txt")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["catalog_test", "lint"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site"})

    def test_catalog_test_type_checks_before_testing(self) -> None:
        art = artifact(plan("tools/catalog/worker.ts"))
        labels = [c.label for _, c in planned_commands(art, "catalog_test", CTX)]
        self.assertEqual(
            labels,
            ["npm ci (tools/catalog)", "tsc (tools/catalog)", "oxlint (tools/catalog)", "npm test (tools/catalog)"],
        )

    def test_link_only_runs_its_tests(self) -> None:
        p = plan("tools/link/requests.ts", "tools/link/corpus/callback/code.txt")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["link_test", "lint"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site"})

    def test_link_test_type_checks_before_testing(self) -> None:
        art = artifact(plan("tools/link/worker.ts"))
        labels = [c.label for _, c in planned_commands(art, "link_test", CTX)]
        self.assertEqual(
            labels,
            ["npm ci (tools/link)", "tsc (tools/link)", "oxlint (tools/link)", "npm test (tools/link)"],
        )

    def test_discord_replies_and_gallery_inputs_run_visual_checks(self) -> None:
        for path in ("worker.ts", "render-books.ts", "test-support/gallery-reading.ts"):
            p = plan("tools/discord/" + path)
            self.assertFalse(p.full_suite, p.reasons)
            self.assertEqual(sorted(p.checks), ["discord_test", "lint", "ui_visual"])

    def test_discord_test_only_avoids_visual_checks(self) -> None:
        p = plan("tools/discord/render.test.ts", "tools/discord/corpus/frame/hello.json")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["discord_test", "lint"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site"})

    def test_shared_catalog_modules_run_both_consumers(self) -> None:
        for module in ("recommendation", "podcast-cover", "podcast-id", "podcast-links"):
            checks = plan(f"tools/catalog/{module}.ts").checks
            self.assertIn("catalog_test", checks)
            self.assertIn("discord_test", checks)
            self.assertIn("ui_visual", checks)

    def test_the_discord_protocol_runs_the_plugins_tests_too(self) -> None:
        for path in ("tools/discord/frames.ts", "tools/discord/library-key.ts"):
            p = plan(path)
            self.assertFalse(p.full_suite, p.reasons)
            self.assertEqual(sorted(p.checks), ["discord_test", "lint", "ui_visual", "workerd_guests"])

    def test_discord_test_type_checks_before_testing(self) -> None:
        art = artifact(plan("tools/discord/worker.ts"))
        labels = [c.label for _, c in planned_commands(art, "discord_test", CTX)]
        self.assertEqual(
            labels,
            ["npm ci (tools/discord)", "tsc (tools/discord)", "oxlint (tools/discord)", "npm test (tools/discord)"],
        )

    def test_search_words_only_runs_its_tests(self) -> None:
        p = plan("tools/search-words/engine.ts")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["lint", "search_words_test"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "site"})

    def test_search_words_test_builds_its_module_first(self) -> None:
        art = artifact(plan("tools/search-words/worker.ts"))
        labels = [c.label for _, c in planned_commands(art, "search_words_test", CTX)]
        self.assertEqual(
            labels,
            [
                "npm ci (tools/search-words)",
                "npm run build (tools/search-words)",
                "tsc (tools/search-words)",
                "oxlint (tools/search-words)",
                "npm test (tools/search-words)",
            ],
        )

    def test_the_search_words_modules_crates_run_its_tests(self) -> None:
        for path in ("crates/bookclerk-sentencepiece/src/lib.rs", "crates/bookclerk-model-pack/src/rows.rs"):
            self.assertIn("search_words_test", plan(path).checks)

    def test_openapi_change_runs_the_demo_tests(self) -> None:
        p = plan("crates/bookclerkd/openapi.json")
        self.assertIn("demo_test", p.checks)

    def test_files_the_demo_copies_run_the_demo_tests(self) -> None:
        for path in sorted(DEMO_TEST_INPUTS):
            p = plan(path)
            self.assertIn("demo_test", p.checks, path)
        for font in ("literata-v40-latin.woff2", "source-sans-3-v20-latin-ext.woff2", "OFL-literata.txt"):
            self.assertIn(f"tools/site/src/fonts/{font}", DEMO_TEST_INPUTS)

    def test_pages_the_site_renders_run_the_site_checks(self) -> None:
        for path in sorted(SITE_SOURCE_FILES):
            p = plan(path)
            self.assertFalse(p.full_suite, p.reasons)
            self.assertIn("site_test", p.checks, path)
            self.assertIn("site_audit", p.checks, path)

    def test_cookie_sources_run_the_site_tests(self) -> None:
        for path in sorted(SITE_TEST_INPUTS):
            p = plan(path)
            self.assertIn("site_test", p.checks, path)
            self.assertNotIn("site_audit", p.checks, path)

    def test_summary_corpus_change_runs_the_collector_tests(self) -> None:
        p = plan("scripts/tests/summary_comment_corpus/normal.json", "scripts/tests/summary_comment_oracle.py")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertIn("collector_test", p.checks)

    def test_plan_corpus_change_runs_the_collector_tests(self) -> None:
        p = plan("scripts/tests/diagnostics_plan_corpus/empty_plan.txt", "scripts/tests/diagnostics_plan_oracle.py")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertIn("collector_test", p.checks)

    def test_demo_image_selects_no_check(self) -> None:
        p = plan("packaging/demo/Dockerfile")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), [])

    def test_docker_image_files_select_no_check(self) -> None:
        p = plan("packaging/docker/Dockerfile", "packaging/docker/smoke.sh", ".dockerignore")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), [])

    def test_other_packaging_paths_stay_full_suite(self) -> None:
        self.assertTrue(plan("packaging/new-format/spec").full_suite)

    def test_other_tools_paths_stay_full_suite(self) -> None:
        self.assertTrue(plan("tools/new-tool/main.js").full_suite)

    def test_site_audit_builds_the_checked_out_commit(self) -> None:
        art = artifact(plan("tools/site/worker.ts"))
        argv = {c.label: c for _, c in planned_commands(art, "site_audit", CTX)}
        build = argv["npm run build (tools/site)"]
        self.assertEqual(build.env["SITE_COMMIT"], art["checkout_sha"])
        self.assertEqual(argv["Lighthouse + axe-core (tools/site/audit)"].argv[:2], ["node", "audit.ts"])

    def test_site_test_type_checks_before_testing(self) -> None:
        art = artifact(plan("tools/site/worker.ts"))
        labels = [c.label for _, c in planned_commands(art, "site_test", CTX)]
        self.assertEqual(
            labels, ["npm ci (tools/site)", "tsc (tools/site)", "oxlint (tools/site)", "npm test (tools/site)"]
        )

    def test_ui_only(self) -> None:
        p = plan("ui/src/App.tsx")
        self.assertEqual(sorted(p.checks), ["api_docs", "lint", "ui", "ui_visual"])
        self.assertEqual(p.params("api_docs"), {"rust_packages": [], "typescript": False, "ui": True, "python": False})
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check", "ui-visual"})

    def test_ui_visual_follows_spa_sources_not_the_host(self) -> None:
        """Stories render the SPA's sources; a host change alone renders nothing new."""
        for path in ("ui/src/components/ui/button.tsx", "ui/.storybook/preview.tsx", "ui/visual/stories.spec.ts"):
            with self.subTest(path=path):
                self.assertTrue(plan(path).selected("ui_visual"))
        p = plan("crates/bookclerkd/src/lib.rs")
        self.assertTrue(p.selected("ui"))
        self.assertFalse(p.selected("ui_visual"))

    def test_ui_visual_follows_the_api_document(self) -> None:
        """The app pages check their sample answers against the daemon's OpenAPI document."""
        self.assertTrue(plan("crates/bookclerkd/openapi.json").selected("ui_visual"))

    def test_ui_visual_builds_the_app_and_checks_coverage(self) -> None:
        cmds = [c for key, c in planned_commands(artifact(plan("ui/src/App.tsx")), "ui_visual", CTX) if not key]
        self.assertIn(["npm", "run", "build:visual"], [c.argv for c in cmds])
        record = next(c for c in cmds if c.label == "record screenshots + axe-core (ui)")
        self.assertEqual(record.env["VISUAL_COVERAGE_CHECK"], "1")

    def test_ui_visual_follows_worker_pages(self) -> None:
        """The website's and the collector's sources change pages the check screenshots; docs do not."""
        for path in (
            "tools/site/src/site.css",
            "tools/site/audit/visual-docs/layout.md",
            "assets/brand/svg/bookclerk-mark.svg",
            "SECURITY.md",
            "tools/diagnostics-collector/dashboard/pages.ts",
        ):
            with self.subTest(path=path):
                self.assertTrue(plan(path).selected("ui_visual"))
        for path in ("docs/guide/getting-started.md", "scripts/worker_startup.py", "tools/demo/worker.ts"):
            with self.subTest(path=path):
                self.assertFalse(plan(path).selected("ui_visual"))

    def test_ui_visual_builds_the_website_from_a_fixed_commit(self) -> None:
        cmds = [c for key, c in planned_commands(artifact(plan("tools/site/src/site.css")), "ui_visual", CTX) if not key]
        build = next(c for c in cmds if c.label == "npm run build (tools/site)")
        self.assertEqual(build.env, {"SITE_COMMIT": "0000000", "SITE_BUILT_ON": "2026-01-01"})
        self.assertIn("npm ci (tools/diagnostics-collector)", [c.label for c in cmds])

    def test_ui_visual_records_then_compares_with_baselines(self) -> None:
        p = plan("ui/src/App.tsx")
        record = ["npm", "run", "test:visual", "--", "--update-snapshots=all"]
        with mock.patch.dict(os.environ):
            os.environ.pop("CI_VISUAL_BASELINES", None)
            cmds = [c for key, c in planned_commands(artifact(p), "ui_visual", CTX) if not key]
            self.assertEqual(cmds[-2].argv, record)
            self.assertTrue(cmds[-2].env["VISUAL_BASELINES_DIR"].endswith("baselines"))
            self.assertEqual(cmds[-1].argv[0], "touch")
            self.assertTrue(cmds[-1].argv[1].endswith("record-complete"))
        with mock.patch.dict(os.environ, {"CI_VISUAL_BASELINES": "/b"}):
            cmds = [c for key, c in planned_commands(artifact(p), "ui_visual", CTX) if not key]
            self.assertEqual([cmds[-3].argv, cmds[-1].argv], [record, ["npm", "run", "compare:visual"]])
            # What is compared is what the recording run wrote.
            self.assertEqual(cmds[-1].env["VISUAL_RECORDED_DIR"], cmds[-3].env["VISUAL_BASELINES_DIR"])
            self.assertEqual(cmds[-1].env["VISUAL_BASELINES_DIR"], "/b")
            self.assertNotEqual(cmds[-3].env["VISUAL_OUTPUT_DIR"], cmds[-1].env["VISUAL_OUTPUT_DIR"])

    def test_cli_only_binary_package_uses_tests_target_selection(self) -> None:
        p = plan("crates/bookclerk-cli/src/main.rs")
        self.assertEqual(p.lint_packages(), ["bookclerk-cli"])
        self.assertEqual(check_argv(p, "rust_test"), [[*NEXTEST_RUN, "--no-fail-fast", "-p", "bookclerk-cli"]])
        self.assertNotIn("--lib", sum(check_argv(p, "rust_test"), []))
        self.assertFalse(p.selected("doctest"))
        self.assertEqual(p.params("postgres")["steps"], ["cli_export"])
        self.assertFalse(p.selected("e2e"))
        self.assertEqual(p.params("release"), {"mode": "affected", "packages": ["bookclerk-cli"]})
        self.assertEqual(
            check_argv(p, "release"), [["cargo", "build", "--release", "-p", "bookclerk-cli"]]
        )
        # library_secret_startup launches the jailed sqlite guest through workerd.
        self.assertEqual(
            p.prereqs("rust_test"),
            [
                {
                    "kind": "build",
                    "why": ["bookclerk-cli tests launch them"],
                    "packages": [
                        "bookclerk-plugin-database-sqlite",
                        "bookclerk-jail",
                        "bookclerk-workerd",
                    ],
                },
                {
                    "kind": "ensure_workerd",
                    "why": ["bookclerk-cli tests spawn through pinned workerd"],
                },
            ],
        )

    def test_host_only(self) -> None:
        p = plan("crates/bookclerk-plugin-host/src/rpc.rs")
        self.assertEqual(p.params("e2e")["scope"], sorted(RELATIONS.runtime_smoke))
        self.assertNotIn(E2E_PACKAGE, p.params("rust_test")["packages"])
        self.assertIn(E2E_PACKAGE, p.lint_packages())
        build = next(x for x in p.prereqs("rust_test") if x["kind"] == "build")
        for pkg in ("bookclerk-plugin-database-sqlite", "bookclerk-plugin-database-postgres", "bookclerk-jail", "bookclerk-workerd"):
            self.assertIn(pkg, build["packages"])
        self.assertIn("ensure_workerd", [x["kind"] for x in p.prereqs("rust_test")])
        self.assertEqual(p.params("postgres")["steps"], ["cli_export", "rpc_like"])
        self.assertTrue(p.selected("native_gateway"))
        self.assertFalse(p.selected("confinement"))
        self.assertEqual(p.params("release")["packages"], ["bookclerk-cli", "bookclerkd"])
        stage = next(x for x in p.prereqs("e2e") if x["kind"] == "stage_plugins")
        self.assertEqual(stage["plugins"], sorted(RELATIONS.runtime_smoke))

    def test_host_discovery_change_checks_full_installation(self) -> None:
        p = plan("crates/bookclerk-plugin-host/src/discover.rs")
        self.assertEqual(p.params("e2e")["scope"], "full")

    def test_workerd_source_change(self) -> None:
        p = plan("crates/bookclerk-workerd/src/config.rs")
        self.assertEqual(p.params("e2e")["scope"], "full")
        self.assertEqual(
            sorted(p.lint_packages()),
            # host, cli, and the daemon: their tests spawn guests through the launcher.
            # manifest: its compatibility page names tests in this file.
            [
                "bookclerk-cli",
                "bookclerk-dev",
                "bookclerk-plugin-host",
                "bookclerk-plugin-manifest",
                "bookclerk-plugin-tools",
                "bookclerk-workerd",
                "bookclerkd",
            ],
        )
        self.assertFalse(p.packages["bookclerk-cli"].compiled)
        self.assertTrue(p.packages["bookclerk-cli"].tests)
        self.assertFalse(p.packages["bookclerk-plugin-host"].compiled)
        build = next(x for x in p.prereqs("rust_test") if x["kind"] == "build")
        self.assertLessEqual(
            {"bookclerk-plugin-database-sqlite", "bookclerk-plugin-destination-local", "bookclerk-plugin-echo-native-rust"},
            set(build["packages"]),
        )
        stage = next(x for x in p.prereqs("e2e") if x["kind"] == "stage_plugins")
        self.assertTrue(stage["all"])

    def test_embedded_ts_sdk_selects_workerd_runtime_subset(self) -> None:
        p = plan("packages/plugin-sdk/embed/bookclerk_plugin.js")
        self.assertIn("bookclerk-workerd", p.test_packages())
        self.assertTrue(p.packages["bookclerk-workerd"].compiled)
        self.assertEqual(p.params("e2e")["scope"], WORKERD_RUNTIME)
        self.assertTrue(p.selected("plugin_sdk_abi"))
        self.assertTrue(p.params("api_docs")["typescript"])

    def test_shared_sdk_vectors_select_both_sdk_checks(self) -> None:
        # The TypeScript and Python SDK tests replay the `db_stream` corpus as
        # shared vectors, so a seed change runs them besides the abi crate.
        p = plan("fuzz/corpus/db_stream/regression_1.bin")
        self.assertTrue(p.selected("plugin_sdk_abi"))
        self.assertTrue(p.selected("python_sdk"))
        self.assertIn("bookclerk-plugin-abi", p.test_packages())

    def test_embedded_python_sdk_selects_workerd_runtime_subset(self) -> None:
        p = plan("packages/plugin-sdk-python/src/bookclerk_plugin_sdk/workerd.py")
        self.assertIn("bookclerk-workerd", p.test_packages())
        self.assertEqual(p.params("e2e")["scope"], WORKERD_RUNTIME)
        self.assertTrue(p.selected("python_sdk"))

    def test_non_embedded_python_sdk_file_does_not_select_workerd(self) -> None:
        p = plan("packages/plugin-sdk-python/src/bookclerk_plugin_sdk/__init__.py")
        self.assertNotIn("bookclerk-workerd", p.packages)
        self.assertFalse(p.selected("e2e"))

    def test_single_optional_plugin(self) -> None:
        p = plan("crates/bookclerk-plugins/optional/database-postgres/src/lib.rs")
        # The plugin host replays the adapter against its own tests.
        self.assertEqual(
            p.test_packages(), ["bookclerk-plugin-database-postgres", "bookclerk-plugin-host"]
        )
        self.assertEqual(p.params("e2e")["scope"], ["postgres"])
        build = next(x for x in p.prereqs("e2e") if x["kind"] == "build")
        self.assertIn("bookclerk-plugin-database-postgres", build["packages"])
        self.assertNotIn("bookclerk-plugin-source-audible", build["packages"])
        stage = next(x for x in p.prereqs("e2e") if x["kind"] == "stage_plugins")
        self.assertEqual(stage["plugins"], ["postgres"])
        self.assertFalse(p.selected("release"))
        self.assertTrue(p.selected("postgres"))
        e2e_cmd = [c for key, c in planned_commands(artifact(p), "e2e", CTX) if not key][0]
        self.assertEqual(
            e2e_cmd.argv,
            ["cargo", "test", "-p", E2E_PACKAGE, "--lib", "--test", "staged_plugins", "--test", "installed_plugin_path", "--test", "cold_start", "--test", "workerd_isolate_egress", "--test", "workerd_email_notifier", "--test", "workerd_notifier_routes", "--test", "workerd_otlp_destination", "--test", "workerd_tail_consumer", "--test", "workerd_listening_history", "--test", "workerd_storefront_settings", "--test", "workerd_remote_library_state", "--test", "workerd_durable_state", "--test", "workerd_python_storefront"],
        )
        self.assertEqual(e2e_cmd.env["BOOKCLERK_STAGED_PLUGINS"], "postgres")
        self.assertEqual(e2e_cmd.env["BOOKCLERK_REQUIRE_STAGED_PLUGINS"], "1")
        stage_cmd = [c.argv for key, c in planned_commands(artifact(p), "e2e", CTX) if key.startswith("stage_plugins")]
        self.assertEqual(
            stage_cmd,
            [["cargo", "stage-plugins", "--skip-build", "--dest", "/tmp/x/art", "--plugin", "postgres"]],
        )

    def test_test_only_file_selects_owner_only(self) -> None:
        p = plan("crates/bookclerk-plugin-host/tests/guest_jail.rs")
        self.assertEqual(p.lint_packages(), ["bookclerk-plugin-host"])
        self.assertFalse(p.packages["bookclerk-plugin-host"].compiled)
        self.assertEqual(check_argv(p, "rust_test"), [[*NEXTEST_RUN, "--no-fail-fast", "-p", "bookclerk-plugin-host"]])
        self.assertFalse(p.selected("doctest"))
        self.assertFalse(p.selected("postgres"))
        self.assertFalse(p.selected("native_gateway"))
        self.assertFalse(p.selected("e2e"))

    def test_example_only_file_builds_examples(self) -> None:
        p = plan("crates/bookclerk-mp4/examples/bench_remux.rs")
        self.assertEqual(p.params("rust_test")["packages"], [])
        self.assertEqual(check_argv(p, "rust_test"), [["cargo", "build", "-p", "bookclerk-mp4", "--examples"]])

    def test_bench_only_file_builds_benches(self) -> None:
        meta = copy.deepcopy(META)
        pkg = next(x for x in meta["packages"] if x["name"] == "bookclerk-naming")
        root = os.path.dirname(pkg["manifest_path"])
        pkg["targets"].append({"kind": ["bench"], "name": "b", "src_path": f"{root}/benches/b.rs"})
        idx = package_index_from_metadata(meta)
        p = build_plan(["crates/bookclerk-naming/benches/b.rs"], idx, RELATIONS, guests=GUESTS)
        self.assertEqual(p.params("rust_test")["packages"], [])
        self.assertEqual(
            check_argv(p, "rust_test"),
            [["cargo", "bench", "-p", "bookclerk-naming", "--benches", "--no-run"]],
        )

    def test_shared_fixture_selects_declared_consumers_only(self) -> None:
        p = plan("crates/bookclerk-plugin-abi/fixtures/tools/valid-workerd/plugin.toml")
        self.assertEqual(p.lint_packages(), ["bookclerk-plugin-tools"])
        self.assertNotIn("bookclerk-plugin-abi", p.packages)
        self.assertTrue(p.selected("plugin_sdk_abi"))
        self.assertTrue(p.selected("python_sdk"))
        self.assertFalse(p.selected("e2e"))

    def test_license_notices_follow_what_packages_contain(self) -> None:
        # A linked crate, the generator, a hand-kept text and a pinned
        # download each change what the notices must cover.
        for path in (
            "crates/bookclerk-library/src/lib.rs",
            "crates/bookclerk-desktop/Cargo.toml",
            "crates/bookclerk-media-worker/Cargo.toml",
            "crates/bookclerk-demo-seed/Cargo.toml",
            "crates/bookclerk-dev/src/notices.rs",
            "ui/package-lock.json",
            "packaging/notices/components.toml",
            "ui/public/fonts/OFL-literata.txt",
            "crates/bookclerk-sentencepiece/LICENSE",
            "crates/bookclerk-plugins/optional/notifier-email/package-lock.json",
            "crates/bookclerk-plugins/optional/notifier-email/third-party-licenses.json",
        ):
            with self.subTest(path=path):
                self.assertTrue(plan(path).selected("license_notices"))
        self.assertFalse(plan("docs/contributing/licensing.md").selected("license_notices"))

    def test_check_input_selects_its_checks_on_top_of_the_owner(self) -> None:
        # The SDK test wrappers spawn the kit executable: a change to the kit
        # re-runs both wrapper checks and the kit's own tests.
        p = plan("crates/bookclerk-db-testkit/src/binding.rs")
        self.assertTrue(p.selected("plugin_sdk_abi"))
        self.assertTrue(p.selected("python_sdk"))
        self.assertTrue(p.packages["bookclerk-db-testkit"].compiled)
        self.assertIn("bookclerk-db-testkit", p.packages)

    def test_sdk_checks_build_the_kit_before_running_the_wrappers(self) -> None:
        for check, label in (("plugin_sdk_abi", "npm run test:testkit"), ("python_sdk", "pytest")):
            with self.subTest(check=check):
                cmds = [c for _, c in planned_commands(artifact(plan("crates/bookclerk-db-testkit/src/binding.rs")), check, CTX)]
                labels = [c.label for c in cmds]
                build = labels.index("cargo build -p bookclerk-db-testkit")
                run = labels.index(label)
                self.assertLess(build, run)
                self.assertTrue(cmds[run].env["BOOKCLERK_DB_TESTKIT"].endswith("bookclerk-db-testkit"))

    def test_all_features_doctests_leave_out_the_desktop_window(self) -> None:
        # `--all-features` would turn on its `window` feature, which needs
        # WebKitGTK development files the runners don't install.
        full = plan("rust-toolchain.toml")
        self.assertTrue(full.full_suite)
        self.assertEqual(
            check_argv(full, "doctest"),
            [["cargo", "test", "--workspace", "--exclude", "bookclerk-desktop", "--doc", "--all-features"]],
        )
        host = plan("crates/bookclerkd/src/embedded.rs")
        self.assertEqual(check_argv(host, "doctest"), [["cargo", "test", "-p", "bookclerkd", "--doc", "--all-features"]])

    def test_dev_edge_selects_consumer_tests_and_doctests_not_its_consumers(self) -> None:
        p = plan("crates/bookclerk-plugins/platform/database-sqlite/src/plugin.rs")
        lib = p.packages["bookclerk-library"]
        self.assertFalse(lib.compiled)
        self.assertTrue(lib.tests and lib.doctest)
        self.assertIn("bookclerk-library", p.doctest_packages())
        self.assertNotIn("bookclerk-library", p.doc_packages())
        # Production consumers of library that have no dev edge to sqlite of
        # their own must not be selected through library's dev edge.
        sqlite = "bookclerk-plugin-database-sqlite"
        # Tests that open a store through the store-side test kit reach
        # sqlite through that dev edge.
        kit = "bookclerk-db-testkit-store"
        production_only = (
            INDEX.compile_consumers["bookclerk-library"]
            - INDEX.dev_consumers[sqlite]
            - INDEX.dev_consumers.get(kit, set())
            - INDEX.compile_consumers.get(sqlite, set())
            - {sqlite, kit}
        )
        self.assertIn("bookclerk-node-client", production_only)
        # CLI tests launch the sqlite guest, so that package is selected for
        # its own tests. It is not pulled in through library's dev edge.
        launchers = {
            pkg
            for pkg, spec in RELATIONS.test_guests.items()
            if sqlite in spec.get("build", [])
        }
        self.assertIn("bookclerk-cli", launchers)
        self.assertEqual((production_only - launchers) & set(p.packages), set())
        cli = p.packages["bookclerk-cli"]
        self.assertFalse(cli.compiled)
        self.assertTrue(cli.tests)

    def test_database_changes_select_postgres_steps(self) -> None:
        guest = plan("crates/bookclerk-db-guest/src/session.rs")
        self.assertIn("db_guest", guest.params("postgres")["steps"])
        self.assertIn("binding_schema", guest.params("postgres")["steps"])
        lib = plan("crates/bookclerk-library/src/store.rs")
        self.assertTrue(
            {"library_queue", "control_plane_queue", "library_totp", "library_vectors"}
            <= set(lib.params("postgres")["steps"])
        )
        control_plane = plan("crates/bookclerk-control-plane/src/identity.rs")
        self.assertIn("control_plane_queue", control_plane.params("postgres")["steps"])
        schema = plan("crates/bookclerk-library-schema/src/sql_plan/mod.rs")
        self.assertIn("library_schema_queue", schema.params("postgres")["steps"])
        self.assertNotIn("library_totp", control_plane.params("postgres")["steps"])
        self.assertNotIn("binding_schema", lib.params("postgres")["steps"])
        pg = plan("crates/bookclerk-plugins/optional/database-postgres/src/main.rs")
        self.assertEqual(
            sorted(pg.params("postgres")["steps"]), ["adapter_conformance", "binding_schema", "rpc_like"]
        )

    def test_e2e_full_takes_precedence_over_subsets(self) -> None:
        p = plan(
            "crates/bookclerk-plugins/optional/source-audible/src/catalog.rs",
            "crates/bookclerk-workerd/src/config.rs",
        )
        self.assertEqual(p.params("e2e")["scope"], "full")

    def test_e2e_subsets_union(self) -> None:
        p = plan(
            "crates/bookclerk-plugins/optional/source-libro/src/client.ts",
            "crates/bookclerk-plugins/optional/source-chirp/src/index.ts",
        )
        self.assertEqual(p.params("e2e")["scope"], ["chirp", "libro"])

    def test_platform_only_e2e_scope_stages_nothing(self) -> None:
        p = plan("crates/bookclerk-plugins/platform/destination-local/src/plugin.rs")
        self.assertEqual(p.params("e2e")["scope"], ["local"])
        cmds = [c.argv for key, c in planned_commands(artifact(p), "e2e", CTX) if key.startswith("stage_plugins")]
        self.assertEqual(cmds, [["<mkdir>", "/tmp/x/art"]])

    def test_prerequisites_do_not_select_suites(self) -> None:
        # Host tests build the sqlite/postgres guests; that must not select
        # their own tests or E2E ids.
        p = plan("crates/bookclerk-plugin-host/tests/guest_jail.rs")
        self.assertNotIn("bookclerk-plugin-database-sqlite", p.packages)
        self.assertNotIn("bookclerk-plugin-database-postgres", p.packages)

    def test_tests_that_launch_a_changed_guest_rerun(self) -> None:
        p = plan("crates/bookclerk-plugins/optional/database-postgres/src/main.rs")
        host = p.packages["bookclerk-plugin-host"]
        self.assertIn("tests launch bookclerk-plugin-database-postgres", host.why)
        self.assertTrue(host.tests and not host.compiled)
        # No propagation to host's production consumers.
        self.assertNotIn("bookclerk-cli", p.packages)
        local = plan("crates/bookclerk-plugins/platform/destination-local/src/plugin.rs")
        self.assertIn("bookclerk-workerd", local.test_packages())
        self.assertFalse(local.packages["bookclerk-workerd"].compiled)

    def test_non_cargo_example_guest(self) -> None:
        p = plan("examples/plugins-echo-workerd-ts/src/index.ts")
        self.assertEqual(p.params("e2e")["scope"], ["echo_workerd_ts"])
        self.assertEqual(p.lint_packages(), [])

    def test_first_party_workerd_guest(self) -> None:
        p = plan("crates/bookclerk-plugins/optional/metadata-openlibrary/src/client.ts")
        self.assertFalse(p.full_suite)
        self.assertEqual(p.params("e2e")["scope"], ["openlibrary"])
        self.assertTrue(p.selected("workerd_guests"))
        self.assertEqual(p.lint_packages(), [])

    def test_example_workerd_guest_skips_guest_check(self) -> None:
        self.assertFalse(plan("examples/plugins-echo-workerd-ts/src/index.ts").selected("workerd_guests"))

    def test_typescript_sdk_change_checks_workerd_guests(self) -> None:
        p = plan("packages/plugin-sdk/src/workerd.ts")
        self.assertIn("path packages/plugin-sdk/src/workerd.ts", p.checks["workerd_guests"]["why"])

    def test_database_example_selects_plugin_examples(self) -> None:
        p = plan("examples/plugins-echo-workerd-ts/src/notes.ts")
        self.assertEqual(GUESTS["echo_workerd_ts"].plugin_tests, "npm")
        self.assertIn("path examples/plugins-echo-workerd-ts/src/notes.ts", p.checks["plugin_examples"]["why"])
        self.assertEqual(p.params("e2e")["scope"], ["echo_workerd_ts"])
        self.assertEqual(p.params("plugin_examples")["runners"], ["cargo", "npm", "pytest"])

    def test_python_database_example_selects_plugin_examples(self) -> None:
        p = plan("examples/plugins-echo-workerd-python/modules/notes.py")
        self.assertEqual(GUESTS["echo_workerd_python"].plugin_tests, "pytest")
        self.assertIn(
            "path examples/plugins-echo-workerd-python/modules/notes.py", p.checks["plugin_examples"]["why"]
        )
        outputs = job_outputs(artifact(p))
        self.assertEqual(outputs["check_needs_uv"], "true")
        self.assertEqual(outputs["check_needs_node"], "true")

    def test_rust_database_example_selects_plugin_examples_when_its_tests_are_affected(self) -> None:
        self.assertEqual(GUESTS["echo_native_rust"].plugin_tests, "cargo")
        for path in (
            "examples/plugins-echo-native-rust/src/notes.rs",
            "examples/plugins-echo-native-rust/tests/support/mod.rs",
            "crates/bookclerk-plugin-sdk/src/db_binding.rs",
        ):
            p = plan(path)
            self.assertIn(
                "database example affected bookclerk-plugin-echo-native-rust",
                p.checks["plugin_examples"]["why"],
                path,
            )

    def test_example_without_a_database_suite_skips_plugin_examples(self) -> None:
        self.assertIsNone(GUESTS["echo_workerd_fetch"].plugin_tests)
        self.assertFalse(plan("examples/plugins-echo-workerd-fetch/README.md").selected("plugin_examples"))
        self.assertFalse(
            plan("crates/bookclerk-plugins/optional/metadata-openlibrary/src/client.ts").selected("plugin_examples")
        )

    def test_typescript_sdk_test_kit_and_runner_select_plugin_examples(self) -> None:
        self.assertIn(
            "path packages/plugin-sdk/src/testkit.ts",
            plan("packages/plugin-sdk/src/testkit.ts").checks["plugin_examples"]["why"],
        )
        self.assertIn(
            "path packages/plugin-sdk-python/src/bookclerk_plugin_sdk/testkit.py",
            plan("packages/plugin-sdk-python/src/bookclerk_plugin_sdk/testkit.py").checks["plugin_examples"]["why"],
        )
        for path in ("crates/bookclerk-db-testkit/src/binding.rs", "crates/bookclerk-plugin-tools/src/profiles.rs"):
            p = plan(path)
            self.assertTrue(p.selected("plugin_examples"), path)
            # Selected by the kit alone, the job still installs both runners.
            self.assertEqual(p.params("plugin_examples")["runners"], ["cargo", "npm", "pytest"], path)
            self.assertEqual(job_outputs(artifact(p))["check_needs_uv"], "true", path)

    def test_full_plan_records_the_example_runners(self) -> None:
        p = plan("Cargo.lock")
        self.assertTrue(p.full_suite)
        self.assertEqual(p.params("plugin_examples")["runners"], ["cargo", "npm", "pytest"])

    def test_example_runners_default_to_npm_for_an_older_artifact(self) -> None:
        p = plan("examples/plugins-echo-workerd-ts/src/notes.ts")
        del p.checks["plugin_examples"]["params"]["runners"]
        p.checks.pop("python_sdk", None)
        self.assertEqual(execute._example_runners(p), ["npm"])
        # The commands follow the same list, so no pytest example runs
        # without the uv the job then skips installing.
        python = (Path("/ws/examples/plugins-echo-workerd-python"), "pytest")
        with mock.patch.object(execute, "plugin_example_dirs", return_value=[python]):
            argv = [c.argv for _, c in planned_commands(artifact(p), "plugin_examples", CTX)]
        self.assertNotIn("uv", [a[0] for a in argv])
        self.assertNotIn([str(CTX.bin_dir / "bookclerk-plugin"), "test", "examples/plugins-echo-workerd-python"], argv)

    def test_plugin_test_runner_needs_a_binding_and_a_suite(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            db = {"databases": [{"binding": "DB"}]}
            self.assertIsNone(plugin_test_runner(d, db))
            (d / "package.json").write_text('{"scripts": {"build": "tsc"}}', encoding="utf-8")
            self.assertIsNone(plugin_test_runner(d, db))
            # Without a `test` script, `bookclerk-plugin test` falls through to pytest.
            (d / "pyproject.toml").write_text("[project]\n", encoding="utf-8")
            self.assertEqual(plugin_test_runner(d, db), "pytest")
            (d / "package.json").write_text('{"scripts": {"test": "node --test"}}', encoding="utf-8")
            self.assertEqual(plugin_test_runner(d, db), "npm")
            (d / "package.json").unlink()
            (d / "pyproject.toml").unlink()
            (d / "Cargo.toml").write_text("[package]\n", encoding="utf-8")
            self.assertEqual(plugin_test_runner(d, db), "cargo")
            # A `test` script still wins over a Cargo suite.
            (d / "package.json").write_text('{"scripts": {"test": "node --test"}}', encoding="utf-8")
            self.assertEqual(plugin_test_runner(d, db), "npm")
            self.assertIsNone(plugin_test_runner(d, {}))
            (d / "package.json").write_text("{", encoding="utf-8")
            with self.assertRaises(PlanError):
                plugin_test_runner(d, db)

    def test_manifest_change_compiles_package(self) -> None:
        p = plan("crates/bookclerk-naming/Cargo.toml")
        self.assertTrue(p.packages["bookclerk-naming"].compiled)

    def test_plugin_manifest_is_inventory(self) -> None:
        p = plan("crates/bookclerk-plugins/optional/source-libro/plugin.toml")
        self.assertEqual(p.params("e2e")["scope"], "full")
        self.assertIn("bookclerk-plugin-host", p.test_packages())

    def test_packaging_change_uses_full_release(self) -> None:
        p = plan("crates/bookclerk-dev/src/plugins.rs")
        self.assertEqual(p.params("release"), {"mode": "full"})
        self.assertEqual(p.params("e2e")["scope"], "full")

    def test_embedded_asset(self) -> None:
        p = plan("assets/brand/svg/bookclerk-logo.svg")
        self.assertTrue(p.packages["bookclerkd"].compiled)
        self.assertTrue(p.selected("ui"))

    def test_e2e_crate_owns_its_suite(self) -> None:
        p = plan("crates/bookclerk-plugin-e2e/src/lib.rs")
        self.assertEqual(p.params("e2e")["scope"], "full")
        self.assertFalse(p.selected("rust_test"))
        self.assertIn(E2E_PACKAGE, p.params("clippy")["packages"])

    def test_confinement_and_tray_jobs(self) -> None:
        self.assertTrue(plan("crates/bookclerk-sandbox/src/lib.rs").selected("confinement"))
        self.assertTrue(plan("crates/bookclerk-tray/src/lib.rs").selected("tray"))
        self.assertFalse(plan("crates/bookclerk-tray/src/lib.rs").selected("confinement"))

    def test_rename_and_deletion_report_both_paths(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            def git(*a: str) -> str:
                return subprocess.check_output(["git", *a], cwd=tmp, text=True).strip()

            git("init", "-q")
            git("config", "user.email", "t@example.com")
            git("config", "user.name", "t")
            os.makedirs(os.path.join(tmp, "crates/x/src"))
            for name in ("a.rs", "gone.rs"):
                Path(tmp, "crates/x/src", name).write_text("fn a() {}\n" * 20)
            git("add", "-A")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            git("mv", "crates/x/src/a.rs", "crates/x/src/b.rs")
            git("rm", "-q", "crates/x/src/gone.rs")
            git("commit", "-qm", "rename")
            head = git("rev-parse", "HEAD")
            self.assertEqual(
                list_changed_paths(base, head, tmp),
                ["crates/x/src/a.rs", "crates/x/src/b.rs", "crates/x/src/gone.rs"],
            )

    def test_deleted_package_file_fails_closed(self) -> None:
        p = plan("crates/bookclerk-removed/src/lib.rs")
        self.assertTrue(p.full_suite)


class FullSuiteTests(unittest.TestCase):
    def assert_full(self, p) -> None:
        self.assertTrue(p.full_suite)
        self.assertEqual(set(p.checks), set(ALL_CHECKS))
        self.assertTrue(all(p.jobs.values()))
        self.assertEqual(p.params("e2e"), {"scope": "full"})
        self.assertEqual(p.params("release"), {"mode": "full"})
        self.assertEqual(p.params("postgres")["steps"], list(RELATIONS.postgres_steps))

    def test_global_paths(self) -> None:
        for path in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".github/workflows/ci.yml", "scripts/ci-plan.py", "scripts/ci-exec.py", "scripts/ci_plan/relations.toml", "fuzz/Cargo.toml", "fuzz/Cargo.lock"):
            with self.subTest(path=path):
                self.assert_full(plan(path))

    def test_cla_files_select_nothing(self) -> None:
        # The checker runs from the default branch in its own workflow; the
        # plan job's test_cla_check.py covers it, so no check is selected.
        for path in ("scripts/cla_check.py", "scripts/cla_branch/README.md", "scripts/cla_branch/setup-rulesets.sh", "CLA.md", "TRADEMARK.md"):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertEqual(p.test_packages(), [])
                self.assertFalse(p.selected("rust_test"))

    def test_model_pack_builder_files_select_nothing(self) -> None:
        # Only model-packs.yml runs the builder, and it triggers on these
        # paths itself; the plan job's test_model_packs.py covers the script.
        for path in (
            "scripts/model_packs.py",
            "scripts/model-packs/check-texts.json",
            "scripts/model-packs/requirements.in",
            "scripts/model-packs/requirements.txt",
            "scripts/model-packs/build-spm-to-fb.sh",
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                # Prettier formats the JSON files; nothing else reads them.
                self.assertEqual(sorted(p.checks), ["lint"] if path.endswith(".json") else [])

    def test_embedding_training_scripts_select_nothing(self) -> None:
        # Only a maintainer runs them; the plan job's
        # test_embedding_training.py covers them on every pull request.
        for path in (
            "tools/embedding-training/recipe.toml",
            "tools/embedding-training/requirements.txt",
            "tools/embedding-training/embedding_training/train.py",
            "tools/embedding-training/test-sets/genre-test.jsonl",
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertEqual(sorted(p.checks), [])

    def test_model_pack_pins_select_the_tests_that_hold_the_plugin_to_them(self) -> None:
        # The embedder package's model list must pin what the builder
        # publishes: bookclerk-plugin-catalog's replay test compares them,
        # and bookclerk-plugin-host's delivery tests read the package.
        p = plan("scripts/model-packs/models.json")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertIn("bookclerk-plugin-catalog", p.test_packages())
        for package in ("platform/ai-embedder", "optional/ai-transcriber"):
            with self.subTest(package=package):
                p = plan(f"crates/bookclerk-plugins/{package}/models.json")
                self.assertFalse(p.full_suite, p.reasons)
                self.assertIn("bookclerk-plugin-catalog", p.test_packages())
                self.assertIn("bookclerk-plugin-host", p.test_packages())

    def test_mutation_testing_files_select_nothing(self) -> None:
        # Only the mutation testing workflow reads them; the plan job's
        # test_mutation_report.py, test_stryker_report.py and
        # test_mutmut_report.py, test_mutation_base.py and
        # test_mutation_plan.py cover them, even under the .cargo/ prefix
        # (and test_fuzz_crash_triage.py the split of the fuzz targets,
        # test_fuzz_affected.py the choice of a pull request's).
        for path in (".cargo/mutants.toml", "scripts/mutation_report.py", "scripts/stryker_report.py", "scripts/stryker.config.json", "scripts/mutmut_report.py", "scripts/mutation_base.py", "scripts/mutation_plan.py", "scripts/mutation_security.toml", "scripts/fuzz_shard.py", "scripts/fuzz_affected.py"):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertEqual(p.test_packages(), [])
                self.assertFalse(p.selected("rust_test"))
        self.assert_full(plan(".cargo/config.toml"))

    def test_fuzz_targets_and_dictionaries_select_nothing(self) -> None:
        for path in ("fuzz/fuzz_targets/sql_parse.rs", "fuzz/dictionaries/sql_parse.dict", "fuzz/fuzz_targets/granted_http.options"):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertEqual(p.test_packages(), [])
                self.assertFalse(p.selected("rust_test"))

    def test_fuzz_corpus_replays_in_the_owning_crate_only(self) -> None:
        for path, package in (
            ("fuzz/corpus/mp4_parse/regression_x.m4b", "bookclerk-mp4"),
            ("fuzz/corpus/sql_lower/regression_x.sql", "bookclerk-db-exec"),
            ("fuzz/corpus/sql_parse/x.sql", "bookclerk-plugin-abi-sql"),
            ("fuzz/corpus/granted_http/x.http", "bookclerk-workerd"),
            ("fuzz/corpus/egress_policy/x.bin", "bookclerk-plugin-manifest"),
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertEqual(p.test_packages(), [package])
        # A corpus nobody replays is unclassified.
        self.assert_full(plan("fuzz/corpus/brand_new_target/x.bin"))

    def test_shared_fuzz_oracle_tests_in_the_owning_crate_only(self) -> None:
        for path, package in (
            ("fuzz/oracles/guest_sql_authz.rs", "bookclerk-library"),
            ("fuzz/oracles/mux_peer.rs", "bookclerk-plugin-sdk"),
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertEqual(p.test_packages(), [package])
        # An oracle no replay test includes is unclassified.
        self.assert_full(plan("fuzz/oracles/brand_new_target.rs"))

    def test_unknown_and_unclassified(self) -> None:
        for path in ("brand-new-tooling/foo.sh", "third_party/audible-rs/src/lib.rs", "packages/brand-new-sdk/src/index.ts", ".github/actions/x/action.yml", "scripts/ad-hoc-helper.sh", "crates/does-not-exist-yet/Cargo.toml", "assets/other.png"):
            with self.subTest(path=path):
                self.assert_full(plan(path))

    def test_full_suite_commands(self) -> None:
        p = plan("Cargo.lock")
        self.assertEqual(
            check_argv(p, "rust_test")[0],
            [
                *NEXTEST_RUN,
                "--no-fail-fast",
                "--workspace",
                "--exclude",
                E2E_PACKAGE,
                "-E",
                "not (binary_id(bookclerk-plugin-catalog::plugin_mutation_lock))",
            ],
        )
        # The custom-harness target nextest cannot list still runs.
        self.assertIn(
            ["cargo", "test", "-p", "bookclerk-plugin-catalog", "--test", "plugin_mutation_lock"],
            check_argv(p, "rust_test"),
        )
        self.assertIn(
            ["cargo", "build", "-p", "bookclerk-mp4", "-p", "bookclerk-plugin-ai-embedder", "-p", "bookclerk-plugin-ai-transcriber", "-p", "bookclerk-search-words", "--examples"],
            check_argv(p, "rust_test"),
        )
        self.assertIn(
            [*NEXTEST_RUN, "--no-fail-fast", "-p", "bookclerk-plugin-database-sqlite", "--features", "host-helpers"],
            check_argv(p, "rust_test"),
        )
        self.assertEqual(check_argv(p, "release")[0], ["cargo", "build-app", "--release", "--platform"])

    def test_planner_error_escalates_to_full(self) -> None:
        p = plan_from_event(base=None, head=None, metadata=META, paths=None, workspace_root=REPO)
        self.assert_full(p)
        self.assertTrue(any("planner error" in r for r in p.reasons))
        self.assertTrue(p.prereqs("e2e"))
        self.assertEqual(p.params("postgres")["steps"], list(RELATIONS.postgres_steps))

    def test_persistent_metadata_failure_is_not_executable(self) -> None:
        with mock.patch("ci_plan.plan.load_metadata", side_effect=PlanError("cargo metadata failed: boom")):
            with self.assertRaises(PlanError) as ctx:
                plan_from_event(
                    base="a", head="b", metadata=None, paths=["docs/a.md"], workspace_root=REPO
                )
        message = str(ctx.exception)
        self.assertIn("cargo metadata failed", message)
        self.assertIn("prerequisite-complete", message)

    def test_persistent_guest_discovery_failure_is_not_executable(self) -> None:
        with mock.patch("ci_plan.plan.discover_guests", side_effect=PlanError("cannot parse plugin.toml")):
            with self.assertRaises(PlanError) as ctx:
                plan_from_event(
                    base="a",
                    head="b",
                    metadata=META,
                    paths=["docs/a.md"],
                    workspace_root=REPO,
                )
        message = str(ctx.exception)
        self.assertIn("cannot parse plugin.toml", message)
        self.assertIn("prerequisite-complete", message)

    def test_unavailable_diff_still_builds_the_normal_full_plan(self) -> None:
        with mock.patch("ci_plan.plan.list_changed_paths", side_effect=PlanError("git diff failed: boom")):
            p = plan_from_event(base="a", head="b", metadata=META, paths=None, workspace_root=REPO)
        self.assert_full(p)
        self.assertTrue(any("git diff failed" in r for r in p.reasons))
        kinds = [item["kind"] for item in p.prereqs("e2e")]
        self.assertEqual(kinds, ["build", "ensure_workerd", "install_platform", "stage_plugins"])
        self.assertTrue(next(item for item in p.prereqs("e2e") if item["kind"] == "stage_plugins")["all"])
        self.assertEqual(p.params("postgres")["steps"], list(RELATIONS.postgres_steps))

    def test_resolve_failure_publishes_no_artifact_or_success_outputs(self) -> None:
        spec = importlib.util.spec_from_file_location("ci_exec_cli", SCRIPTS / "ci-exec.py")
        assert spec is not None and spec.loader is not None
        cli = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cli)
        with tempfile.TemporaryDirectory(prefix="bc-resolve-") as tmp:
            root = Path(tmp)
            plan_path = root / "ci-plan" / "ci-plan.json"
            output = root / "github_output"
            summary = root / "summary"
            output.write_text("before\n", encoding="utf-8")
            summary.write_text("before\n", encoding="utf-8")
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output), "GITHUB_STEP_SUMMARY": str(summary)}):
                with mock.patch("ci_plan.plan.load_metadata", side_effect=PlanError("cargo metadata failed: boom")):
                    code = cli.main(["--plan", str(plan_path), "resolve", "--paths", "docs/a.md", "--run-id", "local"])
            self.assertEqual(code, 1)
            self.assertFalse(plan_path.exists())
            self.assertFalse(plan_path.parent.exists())
            self.assertEqual(output.read_text(encoding="utf-8"), "before\n")
            self.assertEqual(summary.read_text(encoding="utf-8"), "before\n")

    def test_force_full(self) -> None:
        self.assert_full(build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS))


def _ctx(os_name: str) -> Context:
    return Context(
        workspace=Path("/ws"),
        os_name=os_name,
        tmp=Path("/tmp/x"),
        files_dir=Path("/tmp/x/files"),
        artifacts=Path("/tmp/x/art"),
    )


class CoverageCommandTests(unittest.TestCase):
    """With CI_COVERAGE_DIR set, measured checks write `<dir>/<area>/lcov.info`."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name)
        self.addCleanup(self._tmp.cleanup)

    def env(self, **extra: str) -> mock._patch:
        return mock.patch.dict(os.environ, {"CI_COVERAGE_DIR": str(self.dir), **extra})

    def test_unset_runs_plain_tests(self) -> None:
        with mock.patch.dict(os.environ):
            os.environ.pop("CI_COVERAGE_DIR", None)
            self.assertIn(["npm", "test"], commands(plan("tools/demo/src/app.ts"), "demo_test"))

    def test_workers_run_coverage_into_their_area(self) -> None:
        for path, check, area in (
            ("tools/site/build.ts", "site_test", "site"),
            ("tools/demo/src/app.ts", "demo_test", "demo"),
            ("tools/diagnostics-collector/index.ts", "collector_test", "collector"),
            ("tools/catalog/worker.ts", "catalog_test", "catalog"),
            ("tools/link/worker.ts", "link_test", "link"),
            ("tools/discord/worker.ts", "discord_test", "discord"),
            ("tools/search-words/worker.ts", "search_words_test", "search-words"),
        ):
            with self.subTest(check=check), self.env():
                cmds = commands(plan(path), check)
                self.assertNotIn(["npm", "test"], cmds)
                run = next(c for c in cmds if c[:3] == ["npm", "run", "coverage"])
                self.assertIn("--coverage.reporter=lcovonly", run)
                self.assertIn(f"--coverage.reportsDirectory={self.dir / area}", run)
                self.assertIn(f"--outputFile.junit={self.dir / area / 'junit.xml'}", run)
                self.assertIn("--reporter=junit", run)
                self.assertTrue((self.dir / area).is_dir())

    def test_python_sdk_writes_lcov(self) -> None:
        with self.env():
            cmds = commands(plan("packages/plugin-sdk-python/src/bookclerk_plugin_sdk/tools.py"), "python_sdk")
        pytest = next(c for c in cmds if "pytest" in c)
        self.assertIn(f"--cov-report=lcov:{self.dir / 'python-sdk' / 'lcov.info'}", pytest)
        self.assertIn(f"--junitxml={self.dir / 'python-sdk' / 'junit.xml'}", pytest)

    def test_workerd_guests_build_check_and_report(self) -> None:
        guest = Path("/ws/crates/bookclerk-plugins/optional/metadata-openlibrary")
        with (
            self.env(),
            mock.patch.object(execute, "workerd_guest_dirs", return_value=[guest]),
            mock.patch.object(execute, "_declares_database", return_value=True),
        ):
            cmds = commands(plan("crates/bookclerk-plugins/optional/metadata-openlibrary/src/client.ts"), "workerd_guests")
        self.assertEqual(cmds[:2], [["npm", "ci"], ["npm", "run", "build"]])
        self.assertIn(["npm", "run", "typecheck"], cmds)
        self.assertIn([sys.executable, "-c", execute._CLEAR_MODULES], cmds)
        self.assertIn([sys.executable, "-c", execute._MODULES_DRIFT], cmds)
        clear = cmds.index([sys.executable, "-c", execute._CLEAR_MODULES])
        self.assertEqual(cmds[clear + 1], ["npm", "run", "build"])
        with (
            self.env(),
            mock.patch.object(execute, "workerd_guest_dirs", return_value=[guest]),
            mock.patch.object(execute, "_declares_database", return_value=True),
        ):
            p = plan("crates/bookclerk-plugins/optional/metadata-openlibrary/src/client.ts")
            planned = [c for _, c in planned_commands(artifact(p), "workerd_guests", CTX)]
        drift = [c for c in planned if c.argv == [sys.executable, "-c", execute._MODULES_DRIFT]]
        self.assertEqual([c.cwd for c in drift], [str(guest)])
        # Guests with a plugin database test it through the kit.
        self.assertIn(["cargo", "build", "-p", "bookclerk-db-testkit", "--bin", "bookclerk-db-testkit"], cmds)
        self.assertIn("BOOKCLERK_DB_TESTKIT", planned[-1].env)
        node = cmds[-1]
        self.assertEqual(node[:2], ["node", "--test"])
        self.assertIn(f"--test-reporter-destination={self.dir / 'workerd-guests' / 'lcov.info'}", node)
        self.assertIn(f"--test-reporter-destination={self.dir / 'workerd-guests' / 'junit.xml'}", node)
        self.assertEqual(node[-1], "crates/bookclerk-plugins/optional/metadata-openlibrary/test/**/*.test.ts")

    def test_workerd_guests_without_coverage_or_guests(self) -> None:
        guest = Path("/ws/crates/bookclerk-plugins/optional/metadata-audnexus")
        p = plan("crates/bookclerk-plugins/optional/metadata-audnexus/src/client.ts")
        with mock.patch.dict(os.environ), mock.patch.object(execute, "workerd_guest_dirs", return_value=[guest]):
            os.environ.pop("CI_COVERAGE_DIR", None)
            node = commands(p, "workerd_guests")[-1]
        self.assertNotIn("--test-reporter=lcov", node)
        # No guest declares a database here, so the kit is not built.
        with mock.patch.object(execute, "workerd_guest_dirs", return_value=[guest]):
            self.assertNotIn("cargo", [c[0] for c in commands(p, "workerd_guests")])
        with mock.patch.object(execute, "workerd_guest_dirs", return_value=[]):
            self.assertEqual(len(commands(p, "workerd_guests")), 2)

    def test_plugin_examples_build_check_and_run_every_profile(self) -> None:
        example = Path("/ws/examples/plugins-echo-workerd-ts")
        p = plan("examples/plugins-echo-workerd-ts/src/notes.ts")
        with mock.patch.object(execute, "plugin_example_dirs", return_value=[(example, "npm")]):
            planned = [c for _, c in planned_commands(artifact(p), "plugin_examples", CTX)]
        argv = [c.argv for c in planned]
        self.assertEqual(argv[:2], [["npm", "ci"], ["npm", "run", "build"]])
        self.assertNotIn("uv", [a[0] for a in argv])
        self.assertIn(["cargo", "build", "-p", "bookclerk-db-testkit", "--bin", "bookclerk-db-testkit"], argv)
        self.assertIn(["cargo", "build", "-p", "bookclerk-plugin-tools", "--bin", "bookclerk-plugin"], argv)
        clear = argv.index([sys.executable, "-c", execute._CLEAR_MODULES])
        self.assertEqual(argv[clear + 1], ["npm", "run", "build"])
        self.assertEqual(argv[clear + 2], [sys.executable, "-c", execute._MODULES_DRIFT])
        run = planned[-1]
        self.assertEqual(run.argv, [str(CTX.bin_dir / "bookclerk-plugin"), "test", "examples/plugins-echo-workerd-ts"])
        self.assertEqual(run.env["BOOKCLERK_DB_TESTKIT"], str(CTX.bin_dir / "bookclerk-db-testkit"))
        with mock.patch.object(execute, "plugin_example_dirs", return_value=[]):
            self.assertEqual(len(commands(p, "plugin_examples")), 2)

    def test_python_plugin_examples_lint_and_run_in_the_sdk_environment(self) -> None:
        example = Path("/ws/examples/plugins-echo-workerd-python")
        rel = "examples/plugins-echo-workerd-python"
        p = plan("examples/plugins-echo-workerd-python/modules/notes.py")
        with mock.patch.object(execute, "plugin_example_dirs", return_value=[(example, "pytest")]):
            planned = [c for _, c in planned_commands(artifact(p), "plugin_examples", CTX)]
        argv = [c.argv for c in planned]
        self.assertNotIn(["npm", "ci"], argv)
        sync = planned[0]
        self.assertEqual(sync.argv[:2], ["uv", "sync"])
        self.assertIn("--locked", sync.argv)
        venv = Path(sync.env["UV_PROJECT_ENVIRONMENT"])
        py = str(venv / "bin" / "python")
        self.assertEqual(argv[-3], [py, "-m", "ruff", "check", rel])
        self.assertEqual(argv[-2], [py, "-m", "ruff", "format", "--check", rel])
        run = planned[-1]
        self.assertEqual(run.argv, [str(CTX.bin_dir / "bookclerk-plugin"), "test", rel])
        self.assertTrue(run.env["PATH"].startswith(str(venv / "bin") + os.pathsep))
        self.assertEqual(run.env["PYTHONPATH"], str(CTX.workspace / "packages" / "plugin-sdk-python" / "src"))
        self.assertEqual(run.env["BOOKCLERK_DB_TESTKIT"], str(CTX.bin_dir / "bookclerk-db-testkit"))

    def test_rust_plugin_examples_only_run(self) -> None:
        example = Path("/ws/examples/plugins-echo-native-rust")
        rel = "examples/plugins-echo-native-rust"
        p = plan("examples/plugins-echo-native-rust/src/notes.rs")
        with mock.patch.object(execute, "plugin_example_dirs", return_value=[(example, "cargo")]):
            planned = [c for _, c in planned_commands(artifact(p), "plugin_examples", CTX)]
        argv = [c.argv for c in planned]
        self.assertNotIn(["npm", "ci"], argv)
        self.assertNotIn("uv", [a[0] for a in argv])
        run = planned[-1]
        self.assertEqual(run.argv, [str(CTX.bin_dir / "bookclerk-plugin"), "test", rel])
        self.assertEqual(run.env["BOOKCLERK_DB_TESTKIT"], str(CTX.bin_dir / "bookclerk-db-testkit"))

    def test_plugin_example_dirs_finds_the_database_examples(self) -> None:
        found = [(d.relative_to(REPO).as_posix(), r) for d, r in execute.plugin_example_dirs(REPO)]
        self.assertEqual(
            found,
            [
                ("examples/plugins-echo-native-rust", "cargo"),
                ("examples/plugins-echo-workerd-python", "pytest"),
                ("examples/plugins-echo-workerd-ts", "npm"),
            ],
        )

    def test_workerd_guest_dirs_finds_the_typescript_guests(self) -> None:
        dirs = [d.relative_to(REPO).as_posix() for d in execute.workerd_guest_dirs(REPO)]
        self.assertIn("crates/bookclerk-plugins/optional/metadata-openlibrary", dirs)
        self.assertIn("crates/bookclerk-plugins/optional/metadata-audnexus", dirs)
        self.assertIn("crates/bookclerk-plugins/optional/integration-audiobookshelf", dirs)
        self.assertTrue(execute._declares_database(REPO / "crates/bookclerk-plugins/optional/integration-audiobookshelf"))
        self.assertFalse(execute._declares_database(REPO / "crates/bookclerk-plugins/platform/media-download"))
        self.assertIn("crates/bookclerk-plugins/platform/metadata-files", dirs)
        self.assertIn("crates/bookclerk-plugins/optional/source-libro", dirs)
        self.assertTrue(execute._declares_database(REPO / "crates/bookclerk-plugins/optional/source-libro"))
        self.assertNotIn("crates/bookclerk-plugins/optional/source-audible", dirs)

    def test_rust_report_needs_instrumentation(self) -> None:
        p = plan("crates/bookclerk-config/src/lib.rs")
        with self.env(CARGO_LLVM_COV="1"):
            cmds = commands(p, "rust_test")
        self.assertEqual(
            cmds[-1], [
                "cargo",
                "llvm-cov",
                "report",
                "--lcov",
                "--failure-mode",
                "all",
                "--output-path",
                str(self.dir / "rust" / "lcov.info"),
            ]
        )
        with self.env():
            os.environ.pop("CARGO_LLVM_COV", None)
            with self.assertRaises(ExecError):
                commands(p, "rust_test")

    def test_rust_main_run_writes_junit(self) -> None:
        p = plan("crates/bookclerk-config/src/lib.rs")
        with self.env(CARGO_LLVM_COV="1"):
            cmds = commands(p, "rust_test")
        clear = next(i for i, c in enumerate(cmds) if c[0] == "<mkdir>")
        self.assertTrue(cmds[clear][1].endswith("target/nextest/ci"))
        runs = [c for c in cmds if c[:3] == ["cargo", "nextest", "run"]]
        self.assertLess(clear, cmds.index(runs[0]))
        self.assertIn(["--profile", "ci"], [r[i : i + 2] for r in runs[:1] for i in range(len(r))])
        # Only the main run writes the report; feature runs would overwrite it.
        for run in runs[1:]:
            self.assertNotIn("--profile", run)
        with mock.patch.dict(os.environ):
            os.environ.pop("CI_COVERAGE_DIR", None)
            self.assertFalse(any("--profile" in c for c in commands(p, "rust_test")))


    def test_each_test_part_writes_its_own_report(self) -> None:
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        with self.env(CARGO_LLVM_COV="1", CI_TEST_PART="2/3"):
            cmds = commands(full, "rust_test")
        self.assertEqual(cmds[-1][-1], str(self.dir / "rust" / "part-2" / "lcov.info"))

class BundleCommandTests(unittest.TestCase):
    """With CI_BUNDLE_DIR set, the UI and Worker checks keep `<dir>/<bundle>/`."""

    def test_checks_keep_their_bundles(self) -> None:
        with mock.patch.dict(os.environ, {"CI_BUNDLE_DIR": "/b"}):
            for path, check, bundle in (
                ("tools/site/build.ts", "site_audit", "site"),
                ("tools/demo/src/app.ts", "demo_test", "demo"),
                ("tools/diagnostics-collector/index.ts", "collector_test", "collector"),
                ("tools/catalog/worker.ts", "catalog_test", "catalog"),
                ("tools/link/worker.ts", "link_test", "link"),
                ("tools/discord/worker.ts", "discord_test", "discord"),
                ("tools/search-words/worker.ts", "search_words_test", "search-words"),
            ):
                with self.subTest(check=check):
                    cmds = commands(plan(path), check)
                    dry = next(c for c in cmds if "--dry-run" in c)
                    self.assertEqual(dry[:5], ["npx", "--no-install", "wrangler", "deploy", "--dry-run"])
                    self.assertEqual(dry[-2:], ["--outdir", f"/b/{bundle}"])
                    # Bundled after the checks, never instead of them.
                    self.assertEqual(cmds[-1], dry)
            ui = commands(plan("ui/src/main.tsx"), "ui")
            self.assertEqual(ui[-1], ["<copytree>", "/ws/ui/dist", "/b/ui"])
        with mock.patch.dict(os.environ):
            os.environ.pop("CI_BUNDLE_DIR", None)
            self.assertFalse(any("--dry-run" in c for c in commands(plan("tools/demo/src/app.ts"), "demo_test")))
            self.assertNotIn("<copytree>", [c[0] for c in commands(plan("ui/src/main.tsx"), "ui")])


class NativeGatewayTests(unittest.TestCase):
    SMOKE = [
        "cargo",
        "test",
        "-p",
        E2E_PACKAGE,
        "--test",
        "native_gateway",
        "--test",
        "native_gateway_isolation",
        "--test",
        "native_gateway_lifecycle",
        "--test",
        "native_gateway_authenticated_endpoint",
        "--",
        "--nocapture",
    ]

    def test_launch_path_changes_select_the_smoke(self) -> None:
        for path in (
            "crates/bookclerk-plugin-host/src/spawn_stdio.rs",
            "crates/bookclerk-plugin-host/src/rpc_session.rs",
            "crates/bookclerk-workerd/src/socket_proxy.rs",
            "crates/bookclerk-workerd/src/pipe_bind.rs",
            "crates/bookclerk-workerd/workerd-pin.json",
            "packages/plugin-sdk/embed/bookclerk_plugin.js",
            "crates/bookclerk-plugin-sdk/src/net.rs",
            "crates/bookclerk-sandbox/src/lib.rs",
            "crates/bookclerk-jail/src/main.rs",
            "crates/bookclerk-plugin-e2e/Cargo.toml",
            "crates/bookclerk-plugin-e2e/src/bin/native_gateway_probe.rs",
            "crates/bookclerk-plugin-e2e/tests/native_gateway.rs",
            "crates/bookclerk-plugin-e2e/tests/native_gateway/support.rs",
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertTrue(p.selected("native_gateway"), p.checks.keys())
                self.assertTrue(p.jobs["native-gateway"])

    def test_unrelated_changes_skip_the_smoke(self) -> None:
        for path in (
            "crates/bookclerk-cli/src/main.rs",
            "ui/src/App.tsx",
            "docs/plugins/README.md",
            "crates/bookclerk-plugins/optional/source-audible/src/catalog.rs",
            "crates/bookclerk-plugin-host/tests/guest_jail.rs",
            "crates/bookclerk-workerd/tests/connect_gateway.rs",
            "crates/bookclerk-plugin-e2e/tests/staged_plugins.rs",
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.selected("native_gateway"), p.checks.get("native_gateway"))
                self.assertFalse(p.jobs["native-gateway"])

    def test_prerequisites_are_complete_and_minimal(self) -> None:
        for p in (plan("crates/bookclerk-plugin-sdk/src/net.rs"), plan("Cargo.lock")):
            with self.subTest(full=p.full_suite):
                self.assertEqual(
                    p.prereqs("native_gateway"),
                    [
                        {
                            "kind": "build",
                            "why": ["the smoke spawns its guest through bookclerk-jail + bookclerk-workerd"],
                            "packages": ["bookclerk-jail", "bookclerk-workerd"],
                        },
                        {"kind": "ensure_workerd", "why": ["the front door runs pinned workerd"]},
                    ],
                )
        # Building the helpers must not select their own suites, and the
        # smoke's own inputs do not pull in the staged installation.
        for path in (
            "crates/bookclerk-plugin-e2e/tests/native_gateway.rs",
            "crates/bookclerk-plugin-e2e/src/bin/native_gateway_probe.rs",
        ):
            with self.subTest(path=path):
                p = plan(path)
                self.assertTrue(p.selected("native_gateway"))
                for check in ("e2e", "rust_test", "confinement", "release"):
                    self.assertFalse(p.selected(check), check)
                self.assertEqual(p.lint_packages(), [E2E_PACKAGE])
        self.assertEqual(plan("crates/bookclerk-plugin-e2e/src/lib.rs").params("e2e"), {"scope": "full"})

    def test_commands_per_os_on_a_fresh_runner(self) -> None:
        art = artifact(plan("crates/bookclerk-plugin-sdk/src/net.rs"))
        for os_name, extra in (
            ("Linux", []),
            ("Darwin", [["cargo", "test", "-p", "bookclerk-workerd", "--lib"]]),
            (
                "Windows",
                [
                    ["cargo", "clippy", "-p", "bookclerk-workerd", "--all-targets", "--", "-D", "warnings"],
                    ["cargo", "clippy", "-p", "bookclerk-plugin-sdk", "--features", "http", "--all-targets", "--", "-D", "warnings"],
                    ["cargo", "clippy", "-p", "bookclerk-plugin-host", "--lib", "--", "-D", "warnings"],
                    [
                        "cargo",
                        "test",
                        "-p",
                        "bookclerk-plugin-host",
                        "--lib",
                        "--",
                        "spawn_stdio::tests",
                        "acl_journal_",
                        "--test-threads=1",
                        "--nocapture",
                    ],
                    ["cargo", "test", "-p", "bookclerk-workerd", "--lib"],
                    [
                        "cargo",
                        "test",
                        "-p",
                        "bookclerk-storage",
                        "--lib",
                        "--",
                        "transfer::tests::writable_stage_journal_completes_a_transfer",
                        "--exact",
                        "--nocapture",
                        "--test-threads=1",
                    ],
                    [
                        "cargo",
                        "test",
                        "-p",
                        E2E_PACKAGE,
                        "--test",
                        "native_gateway_lifecycle",
                        "--",
                        "sequential_and_concurrent_spawn_cycles_do_not_leak",
                        "--exact",
                        "--nocapture",
                        "--test-threads=1",
                    ],
                ],
            ),
        ):
            with self.subTest(os=os_name):
                cmds = planned_commands(art, "native_gateway", _ctx(os_name))
                self.assertEqual(
                    [c.argv for key, c in cmds if key],
                    [["cargo", "build", "-p", "bookclerk-jail", "-p", "bookclerk-workerd"], ["cargo", "ensure-workerd"]],
                )
                checks = [c for key, c in cmds if not key]
                self.assertEqual([c.argv for c in checks], extra + [self.SMOKE])
                exe = "workerd.exe" if os_name == "Windows" else "workerd"
                self.assertEqual(
                    checks[-1].env["BOOKCLERK_WORKERD_BIN"], str(Path("/ws/target/debug") / exe)
                )

    def test_clippy_denies_cargo_warnings(self) -> None:
        # RUSTFLAGS="-D warnings" leaves Cargo's own lints (unused
        # dependencies, unused workspace entries) as warnings; build.warnings
        # fails the lint check on them, for both the full and selective scope.
        for p in (plan("Cargo.lock"), plan("crates/bookclerk-tls/src/lib.rs")):
            cmds = [c for key, c in planned_commands(artifact(p), "clippy", CTX) if not key]
            with self.subTest(argv=cmds[0].argv):
                self.assertEqual(len(cmds), 1)
                self.assertEqual(cmds[0].argv[:2], ["cargo", "clippy"])
                self.assertEqual(cmds[0].env.get("CARGO_BUILD_WARNINGS"), "deny")

    def test_smoke_runs_only_in_its_own_check(self) -> None:
        full = artifact(plan("Cargo.lock"))
        for check in ALL_CHECKS:
            if check == "native_gateway":
                continue
            for _, cmd in planned_commands(full, check, CTX):
                with self.subTest(check=check, argv=cmd.argv):
                    self.assertNotIn("native_gateway", cmd.argv)
                    if cmd.argv[:2] == ["cargo", "test"] and ["-p", E2E_PACKAGE] == cmd.argv[2:4]:
                        self.assertNotIn("--tests", cmd.argv)
                        self.assertNotIn("--all-targets", cmd.argv)
        workspace = check_argv(plan("Cargo.lock"), "rust_test")[0]
        self.assertEqual(workspace[workspace.index("--exclude") + 1], E2E_PACKAGE)

    def test_staged_e2e_runs_every_other_e2e_target(self) -> None:
        tests_dir = REPO / "crates" / "bookclerk-plugin-e2e" / "tests"
        targets = sorted(
            f.stem for f in tests_dir.glob("*.rs") if not f.stem.startswith("native_gateway")
        )
        argv = check_argv(plan("crates/bookclerk-plugins/optional/source-audible/src/catalog.rs"), "e2e")[0]
        named = sorted(argv[i + 1] for i, a in enumerate(argv) if a == "--test")
        self.assertEqual(named, targets)
        self.assertIn("--lib", argv)

    def test_full_and_shadow_run_the_gateway(self) -> None:
        self.assertTrue(plan("Cargo.lock").selected("native_gateway"))
        art = resolve(
            base=None,
            head=None,
            selective_ci="0",
            run_id="9",
            checkout_sha="abc",
            event="pull_request",
            paths=["docs/a.md"],
            metadata=META,
            workspace=REPO,
        )
        self.assertEqual(art["mode"], "shadow")
        self.assertFalse(plan_from_dict(art["predicted"]).selected("native_gateway"))
        self.assertTrue(plan_from_dict(art["execution"]).selected("native_gateway"))
        self.assertEqual(job_outputs(art)["job_native_gateway"], "true")

    def test_gate_covers_the_matrix_job(self) -> None:
        for path, want in (("crates/bookclerk-plugin-sdk/src/net.rs", True), ("docs/a.md", False)):
            p = plan(path)
            art = artifact(p)
            ok = {"plan": {"result": "success"}}
            for job, on in expected_jobs(art).items():
                ok[job] = {"result": "success" if on else "skipped"}
            self.assertEqual(ok["native-gateway"]["result"], "success" if want else "skipped")
            self.assertEqual(ok["macos"]["result"], "success" if want else "skipped")
            self.assertEqual(gate(art, ok), [])
            for result in ("failure", "cancelled", "skipped" if want else "success"):
                with self.subTest(path=path, result=result):
                    bad = copy.deepcopy(ok)
                    bad["native-gateway"]["result"] = result
                    self.assertTrue(any(x.startswith("native-gateway:") for x in gate(art, bad)))


class DesktopTests(unittest.TestCase):
    """Clippy on the desktop window's `window` feature, Linux only."""

    def test_window_paths_select_the_job_without_full_suite(self) -> None:
        for path in (
            "crates/bookclerk-desktop/src/main.rs",
            "crates/bookclerk-window-policy/src/lib.rs",
            "crates/bookclerkd/src/embedded.rs",
        ):
            with self.subTest(path=path):
                self.assertTrue((REPO / path).is_file(), path)
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertTrue(p.selected("desktop"), p.checks.keys())
                self.assertTrue(p.jobs["desktop"])
                self.assertEqual(p.prereqs("desktop"), [])

    def test_other_host_code_does_not_select_it(self) -> None:
        for path in ("crates/bookclerkd/src/jobs.rs", "docs/plugins/README.md"):
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.selected("desktop"))
                self.assertFalse(p.jobs["desktop"])

    def test_every_listed_path_names_something_in_the_repository(self) -> None:
        for pattern in RELATIONS.desktop_paths:
            with self.subTest(pattern=pattern):
                self.assertTrue(list(REPO.glob(pattern)), pattern)

    def test_runs_clippy_with_the_window_feature(self) -> None:
        argv = check_argv(plan("crates/bookclerk-desktop/src/main.rs"), "desktop")
        self.assertEqual(
            argv,
            [
                [
                    "cargo",
                    "clippy",
                    "-p",
                    "bookclerk-desktop",
                    "--features",
                    "window",
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ]
            ],
        )


class WindowsClusterTests(unittest.TestCase):
    """windows-latest run of library_secret_startup and the identity library tests."""

    def test_paths_select_the_job_and_keep_guest_prerequisites(self) -> None:
        for path in RELATIONS.windows_cluster_paths:
            self.assertTrue((REPO / path).is_file(), path)
            with self.subTest(path=path):
                p = plan(path)
                self.assertTrue(p.selected("windows_cluster"), p.checks.keys())
                self.assertTrue(p.jobs["windows-cluster"])
                self.assertEqual(
                    p.prereqs("windows_cluster"),
                    [
                        {
                            "kind": "build",
                            "why": [
                                "library_secret_startup stages the sqlite guest and spawns it through jail + bookclerk-workerd"
                            ],
                            "packages": [
                                "bookclerk-plugin-database-sqlite",
                                "bookclerk-jail",
                                "bookclerk-workerd",
                            ],
                        },
                        {
                            "kind": "ensure_workerd",
                            "why": ["library_secret_startup spawns through pinned workerd"],
                        },
                    ],
                )

    def test_cli_main_selects_windows_cluster_without_full_suite(self) -> None:
        path = "crates/bookclerk-cli/src/main.rs"
        self.assertIn(path, RELATIONS.windows_cluster_paths)
        p = plan(path)
        self.assertFalse(p.full_suite, p.reasons)
        self.assertTrue(p.selected("windows_cluster"), p.checks.keys())
        self.assertTrue(p.jobs["windows-cluster"])
        self.assertEqual(
            p.prereqs("windows_cluster"),
            [
                {
                    "kind": "build",
                    "why": [
                        "library_secret_startup stages the sqlite guest and spawns it through jail + bookclerk-workerd"
                    ],
                    "packages": [
                        "bookclerk-plugin-database-sqlite",
                        "bookclerk-jail",
                        "bookclerk-workerd",
                    ],
                },
                {
                    "kind": "ensure_workerd",
                    "why": ["library_secret_startup spawns through pinned workerd"],
                },
            ],
        )

    def test_unrelated_docs_do_not_select_it(self) -> None:
        p = plan("docs/plugins/README.md")
        self.assertFalse(p.selected("windows_cluster"))
        self.assertFalse(p.jobs["windows-cluster"])

    def test_commands_preserve_the_cli_target_and_identity_filters(self) -> None:
        p = plan("crates/bookclerk-cli/tests/library_secret_startup.rs")
        art = artifact(p)
        for os_name, exe in (("Linux", "workerd"), ("Windows", "workerd.exe")):
            with self.subTest(os=os_name):
                cmds = planned_commands(art, "windows_cluster", _ctx(os_name))
                prereqs = [c.argv for key, c in cmds if key]
                self.assertEqual(
                    prereqs,
                    [
                        [
                            "cargo",
                            "build",
                            "-p",
                            "bookclerk-plugin-database-sqlite",
                            "-p",
                            "bookclerk-jail",
                            "-p",
                            "bookclerk-workerd",
                        ],
                        ["cargo", "ensure-workerd"],
                    ],
                )
                checks = [c for key, c in cmds if not key]
                self.assertEqual(
                    [c.argv for c in checks],
                    [
                        [
                            "cargo",
                            "test",
                            "-p",
                            "bookclerk-control-plane",
                            "--lib",
                            "node_identity_is_stable_and_distinct",
                            "--",
                            "--nocapture",
                        ],
                        [
                            "cargo",
                            "test",
                            "-p",
                            "bookclerk-control-plane",
                            "--lib",
                            "restart_keeps_node_id_and_distinct_nodes_stay_distinct",
                            "--",
                            "--nocapture",
                        ],
                        [
                            "cargo",
                            "test",
                            "-p",
                            "bookclerk-control-plane",
                            "--lib",
                            "copied_identity_rejects_a_different_library",
                            "--",
                            "--nocapture",
                        ],
                        [
                            "cargo",
                            "test",
                            "-p",
                            "bookclerk-cli",
                            "--test",
                            "library_secret_startup",
                            "--",
                            "--nocapture",
                        ],
                    ],
                )
                self.assertEqual(checks[-1].env["BOOKCLERK_REQUIRE_TEST_GUESTS"], "1")
                self.assertEqual(
                    checks[-1].env["BOOKCLERK_WORKERD_BIN"],
                    str(Path("/ws/target/debug") / exe),
                )
                for earlier in checks[:-1]:
                    self.assertNotIn("BOOKCLERK_WORKERD_BIN", earlier.env)

    def test_full_suite_includes_the_job(self) -> None:
        p = plan("Cargo.lock")
        self.assertTrue(p.full_suite)
        self.assertTrue(p.selected("windows_cluster"))
        self.assertTrue(p.jobs["windows-cluster"])


class ExecutionTests(unittest.TestCase):
    def test_modes(self) -> None:
        self.assertEqual(execution_mode(plan("Cargo.lock"), "1"), "full")
        self.assertEqual(execution_mode(plan("docs/a.md"), "0"), "shadow")
        self.assertEqual(execution_mode(plan("docs/a.md"), "1"), "selective")

    def test_shadow_executes_full_scope_and_records_prediction(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="0",
            run_id="9",
            checkout_sha="abc",
            event="pull_request",
            paths=["crates/bookclerk-cli/src/main.rs"],
            metadata=META,
            workspace=REPO,
        )
        self.assertEqual(art["mode"], "shadow")
        execution = plan_from_dict(art["execution"])
        self.assertTrue(all(execution.jobs.values()))
        self.assertEqual(execution.params("e2e"), {"scope": "full"})
        predicted = plan_from_dict(art["predicted"])
        self.assertFalse(predicted.full_suite)
        self.assertFalse(predicted.selected("e2e"))
        outputs = job_outputs(art)
        self.assertEqual(outputs["job_tray"], "true")
        self.assertEqual(outputs["release_mode"], "full")

    def test_selective_outputs_follow_prediction(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="pull_request",
            paths=["crates/bookclerk-cli/src/main.rs"],
            metadata=META,
            workspace=REPO,
        )
        out = job_outputs(art)
        self.assertEqual(out["mode"], "selective")
        self.assertEqual(out["job_check"], "true")
        # The CLI owns the PostgreSQL export step.
        self.assertEqual(out["job_postgres"], "true")
        self.assertEqual(out["job_test"], "true")
        self.assertEqual(out["job_e2e"], "false")
        self.assertEqual(out["release_mode"], "affected")
        self.assertEqual(out["check_needs_node"], "false")
        self.assertEqual(out["check_needs_uv"], "false")
        self.assertEqual(
            set(out),
            {"mode", "check_needs_cargo", "check_needs_node", "check_needs_uv", "release_mode", "os_matrix", "os_legs", "test_parts", "os_test_matrix"}
            | {"os_archive_runners", "os_archive_matrix"}
            | {f"job_{j.replace('-', '_')}" for j in JOB_CHECKS}
            | {f"check_{c}" for j in STEP_GATED_JOBS for c in JOB_CHECKS[j]}
            | {f"check_{c}" for c in BUILD_ONLY_HOSTED_CHECKS},
        )

    def test_validate(self) -> None:
        art = artifact(plan("crates/bookclerk-cli/src/main.rs"))
        validate(art, run_id="1", checkout_sha="c")
        with self.assertRaisesRegex(ExecError, "run_id"):
            validate(art, run_id="2", checkout_sha="c")
        with self.assertRaisesRegex(ExecError, "computed for"):
            validate(art, run_id="1", checkout_sha="other")
        bad = dict(art, schema_version=1)
        with self.assertRaisesRegex(ExecError, "schema_version"):
            validate(bad, run_id="1", checkout_sha="c")
        broken = dict(art)
        del broken["execution"]
        with self.assertRaisesRegex(ExecError, "missing `execution`"):
            validate(broken, run_id="1", checkout_sha="c")
        missing_id = dict(art)
        del missing_id["execution_id"]
        with self.assertRaisesRegex(ExecError, "missing `execution_id`"):
            validate(missing_id, run_id="1", checkout_sha="c")
        for unsafe in ("", ".", "..", "../escape", "a/b", "has space", "id\x00", 1, "x" * 65):
            with self.subTest(execution_id=unsafe):
                bad_id = dict(art, execution_id=unsafe)
                with self.assertRaisesRegex(ExecError, "safe path segment"):
                    validate(bad_id, run_id="1", checkout_sha="c")

    def test_unselected_check_is_rejected(self) -> None:
        with self.assertRaisesRegex(ExecError, "not in this run's execution plan"):
            planned_commands(artifact(plan("docs/a.md")), "rust_test", CTX)

    def test_prerequisites_run_before_the_check_in_declared_order(self) -> None:
        p = plan("crates/bookclerk-plugins/optional/source-audible/src/catalog.rs")
        kinds = [key.split("-")[0] for key, _ in planned_commands(artifact(p), "e2e", CTX)]
        self.assertEqual(kinds, ["build", "ensure_workerd", "install_platform", "stage_plugins", ""])

    def test_gate(self) -> None:
        p = plan("crates/bookclerk-cli/src/main.rs")
        art = artifact(p)
        ok = {"plan": {"result": "success"}}
        for job, on in expected_jobs(art).items():
            ok[job] = {"result": "success" if on else "skipped"}
        self.assertEqual(gate(art, ok), [])
        for job, result, needle in (
            ("check", "skipped", "expected to run"),
            ("check", "failure", "expected to run"),
            ("check", "cancelled", "expected to run"),
            ("tray", "success", "expected to skip"),
            ("plan", "failure", "plan: failure"),
        ):
            with self.subTest(job=job, result=result):
                bad = copy.deepcopy(ok)
                bad[job]["result"] = result
                self.assertTrue(any(needle in x for x in gate(art, bad)), gate(art, bad))
        missing = copy.deepcopy(ok)
        del missing["postgres"]
        self.assertTrue(any("not reported" in x for x in gate(art, missing)))

    def test_gate_passes_only_a_stranded_os_leg_job(self) -> None:
        p = plan("crates/bookclerk-tray/src/lib.rs")
        art = artifact(p)
        ok = {"plan": {"result": "success"}}
        for job, on in expected_jobs(art).items():
            ok[job] = {"result": "success" if on else "skipped"}
        self.assertEqual(ok["macos"]["result"], "success")
        stranded = copy.deepcopy(ok)
        stranded["macos"]["result"] = "cancelled"
        # Cancelled fails unless the stranded-job step vouched for it.
        self.assertTrue(any(x.startswith("macos: expected to run") for x in gate(art, stranded)))
        self.assertEqual(gate(art, stranded, frozenset({"macos"})), [])
        # `needs` reports a job no runner took as `abandoned`.
        stranded["macos"]["result"] = "abandoned"
        self.assertTrue(any(x.startswith("macos: expected to run") for x in gate(art, stranded)))
        self.assertEqual(gate(art, stranded, frozenset({"macos"})), [])
        # Only `cancelled` passes, and only for an OS leg job.
        for result in ("failure", "timed_out", "skipped"):
            with self.subTest(result=result):
                bad = copy.deepcopy(ok)
                bad["macos"]["result"] = result
                self.assertTrue(gate(art, bad, frozenset({"macos"})))
        tray = copy.deepcopy(ok)
        tray["tray"]["result"] = "cancelled"
        problems = gate(art, tray, frozenset({"tray"}))
        self.assertIn("tray: only an OS leg job may pass without a runner", problems)
        self.assertIn("tray: expected to run, result cancelled", problems)

    def test_os_leg_job_is_expected_with_any_owner(self) -> None:
        for path, want in (
            ("crates/bookclerk-tray/src/lib.rs", True),
            ("crates/bookclerk-sandbox/src/lib.rs", True),
            ("docs/a.md", False),
        ):
            with self.subTest(path=path):
                expected = expected_jobs(artifact(plan(path)))
                owners = ("confinement", "native-gateway", "tray")
                self.assertEqual(expected["macos"], any(expected[o] for o in owners))
                self.assertEqual(expected["macos"], want)

    def _exec_ctx(self, root: Path) -> Context:
        tmp = root / "tmp"
        return Context(
            workspace=root,
            os_name="Linux",
            tmp=tmp,
            files_dir=tmp / "files",
            artifacts=tmp / "plugins",
        )

    def _resolve_same_selection(self) -> dict:
        return resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="local",
            checkout_sha="abc",
            event="pull_request",
            paths=["crates/bookclerk-plugins/optional/source-audible/src/catalog.rs"],
            metadata=META,
            workspace=REPO,
        )

    def test_separate_resolves_rerun_prerequisites_in_the_same_temp_dir(self) -> None:
        calls: list[list[str]] = []

        def fake_run(argv, cwd=None, env=None):
            calls.append(list(argv))
            return subprocess.CompletedProcess(argv, 0)

        with tempfile.TemporaryDirectory(prefix="bc-exec-") as tmp:
            ctx = self._exec_ctx(Path(tmp))
            with mock.patch("ci_plan.execute.subprocess.run", side_effect=fake_run):
                first = self._resolve_same_selection()
                second = self._resolve_same_selection()
                self.assertNotEqual(first["execution_id"], second["execution_id"])
                self.assertEqual(first["run_id"], second["run_id"])
                self.assertEqual(first["checkout_sha"], second["checkout_sha"])
                self.assertEqual(first["execution"], second["execution"])
                run_check(first, "e2e", ctx)
                run_check(second, "e2e", ctx)
            marker_root = ctx.tmp / "ci-exec-prereqs"
            self.assertTrue((marker_root / first["execution_id"]).is_dir())
            self.assertTrue((marker_root / second["execution_id"]).is_dir())
            self.assertEqual(len(list((marker_root / first["execution_id"]).iterdir())), 4)
            self.assertEqual(len(list((marker_root / second["execution_id"]).iterdir())), 4)
        for argv in (
            ["cargo", "build"],
            ["cargo", "ensure-workerd"],
            ["cargo", "install-platform", "--skip-build"],
            ["cargo", "stage-plugins", "--skip-build"],
        ):
            hits = [c for c in calls if c[: len(argv)] == argv]
            self.assertEqual(len(hits), 2, calls)

    def test_checks_in_one_execution_share_prerequisite_markers(self) -> None:
        p = plan("crates/bookclerk-plugin-host/src/rpc.rs")
        art = artifact(p)
        calls: list[list[str]] = []

        def fake_run(argv, cwd=None, env=None):
            calls.append(list(argv))
            return subprocess.CompletedProcess(argv, 0)

        with tempfile.TemporaryDirectory(prefix="bc-exec-") as tmp:
            ctx = self._exec_ctx(Path(tmp))
            with mock.patch("ci_plan.execute.subprocess.run", side_effect=fake_run):
                run_check(art, "rust_test", ctx)
                run_check(art, "e2e", ctx)
                run_check(art, "e2e", ctx)
        workerd = [c for c in calls if c[:2] == ["cargo", "ensure-workerd"]]
        staged = [c for c in calls if c[:2] == ["cargo", "stage-plugins"]]
        e2e = [c for c in calls if c[:4] == ["cargo", "test", "-p", E2E_PACKAGE]]
        self.assertEqual(len(workerd), 1, calls)
        self.assertEqual(len(staged), 1, calls)
        self.assertEqual(len(e2e), 2, calls)

    def test_the_report_suite_runs_every_test_command_before_failing(self) -> None:
        """Under `CI_OS_SUITE` a failing test command lets the later ones run; elsewhere it stops the check."""
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        art = artifact(full)
        nextest = ["cargo", "nextest", "run"]

        def run(env: dict[str, str], fail: list[str]) -> tuple[list[list[str]], str | None]:
            calls: list[list[str]] = []

            def fake_run(argv, cwd=None, env=None):
                calls.append(list(argv))
                return subprocess.CompletedProcess(argv, 1 if argv[: len(fail)] == fail else 0)

            with tempfile.TemporaryDirectory(prefix="bc-exec-") as tmp, mock.patch.dict(os.environ, env):
                ctx = self._exec_ctx(Path(tmp))
                with mock.patch("ci_plan.execute.subprocess.run", side_effect=fake_run):
                    try:
                        run_check(art, "rust_test", ctx)
                    except ExecError as err:
                        return calls, str(err)
            return calls, None

        suite = {execute.OS_SUITE_ENV: "1", "CI_TEST_PART": "1/2"}
        checks = check_argv(full, "rust_test")
        self.assertGreater(len(checks), 1, "part 1 runs more than the main nextest command")
        calls, err = run(suite, nextest)
        self.assertIsNotNone(err)
        # Every command after the failing one still ran, up to the last.
        first = next(i for i, c in enumerate(calls) if c[:3] == nextest)
        self.assertEqual(len(calls) - first, len(checks), calls)
        self.assertEqual(calls[-1], checks[-1], calls)
        self.assertRegex(err or "", r"rust_test: \d+ command\(s\) failed")
        # Ordinary runs stop at the first failure.
        calls, err = run({"CI_TEST_PART": "1/2"}, nextest)
        self.assertIsNotNone(err)
        self.assertEqual(calls[-1][:3], nextest, calls)
        # A prerequisite failure stops the report suite too.
        calls, err = run(suite, ["cargo", "build"])
        self.assertIsNotNone(err)
        self.assertFalse(any(c[:3] == nextest for c in calls), calls)

    def test_prereqs_only_runs_the_prerequisites(self) -> None:
        art = artifact(plan("crates/bookclerk-plugin-host/src/rpc.rs"))
        calls: list[list[str]] = []

        def fake_run(argv, cwd=None, env=None):
            calls.append(list(argv))
            return subprocess.CompletedProcess(argv, 0)

        with tempfile.TemporaryDirectory(prefix="bc-exec-") as tmp:
            ctx = self._exec_ctx(Path(tmp))
            with mock.patch("ci_plan.execute.subprocess.run", side_effect=fake_run):
                run_check(art, "rust_test", ctx, prereqs_only=True)
            env = execute.check_runtime_env(execute.execution_plan(art), "rust_test", ctx)
        self.assertTrue(any(c[:2] == ["cargo", "build"] for c in calls), calls)
        self.assertTrue(any(c[:2] == ["cargo", "ensure-workerd"] for c in calls), calls)
        self.assertFalse(any(c[:3] == ["cargo", "nextest", "run"] for c in calls), calls)
        self.assertTrue(env["PATH"].startswith(str(ctx.bin_dir)))
        self.assertTrue(env["BOOKCLERK_WORKERD_BIN"].startswith(str(ctx.bin_dir)))

    def test_github_env_refuses_values_that_start_another_variable(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-env-") as tmp:
            path = Path(tmp) / "env"
            path.write_text("", encoding="utf-8")
            with mock.patch.dict(os.environ, {"GITHUB_ENV": str(path), "RUNNER_TEMP": tmp}):
                execute.write_github_env({"A": "1", "B": "two words"})
                for bad in ({"C": "x\nD=y"}, {"E": "x\ry"}, {"F=G": "x"}):
                    with self.assertRaises(execute.ExecError):
                        execute.write_github_env(bad)
            self.assertEqual(path.read_text(encoding="utf-8"), "A=1\nB=two words\n")
        with mock.patch.dict(os.environ, {}, clear=True), self.assertRaises(execute.ExecError):
            execute.write_github_env({"A": "1"})

    def test_failed_prerequisite_is_not_marked_complete(self) -> None:
        art = artifact(plan("crates/bookclerk-plugins/optional/source-audible/src/catalog.rs"))
        calls: list[list[str]] = []
        fail_workerd = True

        def fake_run(argv, cwd=None, env=None):
            calls.append(list(argv))
            if fail_workerd and list(argv)[:2] == ["cargo", "ensure-workerd"]:
                return subprocess.CompletedProcess(argv, 1)
            return subprocess.CompletedProcess(argv, 0)

        with tempfile.TemporaryDirectory(prefix="bc-exec-") as tmp:
            ctx = self._exec_ctx(Path(tmp))
            markers = ctx.tmp / "ci-exec-prereqs" / art["execution_id"]
            with mock.patch("ci_plan.execute.subprocess.run", side_effect=fake_run):
                with self.assertRaisesRegex(ExecError, "ensure-workerd"):
                    run_check(art, "e2e", ctx)
                names = sorted(p.name for p in markers.iterdir())
                self.assertEqual(len(names), 1)
                self.assertTrue(names[0].startswith("build-"))
                self.assertFalse(any(n.startswith("ensure_workerd-") for n in names))
                fail_workerd = False
                before = len(calls)
                run_check(art, "e2e", ctx)
            retried = calls[before:]
            self.assertFalse(any(c[:2] == ["cargo", "build"] for c in retried), retried)
            self.assertTrue(any(c[:2] == ["cargo", "ensure-workerd"] for c in retried), retried)
            names = sorted(p.name for p in markers.iterdir())
            self.assertEqual(len(names), 4)
            self.assertTrue(any(n.startswith("ensure_workerd-") for n in names))

    def test_dry_run_does_not_create_completion_markers(self) -> None:
        art = artifact(plan("crates/bookclerk-plugins/optional/source-audible/src/catalog.rs"))
        with tempfile.TemporaryDirectory(prefix="bc-exec-") as tmp:
            ctx = self._exec_ctx(Path(tmp))
            with mock.patch("ci_plan.execute.subprocess.run") as run:
                run_check(art, "e2e", ctx, dry_run=True)
            run.assert_not_called()
            self.assertFalse((ctx.tmp / "ci-exec-prereqs").exists())

    def test_json_roundtrip(self) -> None:
        p = plan("crates/bookclerk-plugin-host/src/rpc.rs")
        again = plan_from_dict(json.loads(plan_to_json(p)))
        self.assertEqual(plan_to_dict(again), plan_to_dict(p))
        self.assertIn("### Checks", plan_to_summary(p))


class GithubActionsFilePathTests(unittest.TestCase):
    def test_accepts_path_under_runner_temp(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-runner-") as tmp:
            root = os.path.realpath(tmp)
            target_dir = os.path.join(root, "_runner_file_commands")
            os.makedirs(target_dir, exist_ok=True)
            # Spaces / Unicode must survive (no ASCII regex allowlist).
            target = os.path.join(target_dir, "set output café")
            with open(target, "w", encoding="utf-8") as fh:
                fh.write("")
            with mock.patch.dict(os.environ, {"RUNNER_TEMP": root}, clear=True):
                got = github_actions_file_path(target, label="GITHUB_OUTPUT")
            self.assertEqual(got, os.path.realpath(target))

    def test_rejects_escape_outside_runner_roots(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-runner-") as tmp:
            root = os.path.realpath(tmp)
            outside_dir = tempfile.mkdtemp(prefix="bc-outside-")
            outside = os.path.join(os.path.realpath(outside_dir), "leak")
            with open(outside, "w", encoding="utf-8") as fh:
                fh.write("x")
            try:
                with mock.patch.dict(os.environ, {"RUNNER_TEMP": root}, clear=True):
                    with self.assertRaises(SystemExit) as ctx:
                        github_actions_file_path(outside, label="GITHUB_OUTPUT")
                self.assertIn("outside RUNNER_TEMP", str(ctx.exception))
            finally:
                os.unlink(outside)
                os.rmdir(outside_dir)

    def test_rejects_symlink_escape(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-runner-") as tmp:
            root = os.path.realpath(tmp)
            outside_dir = tempfile.mkdtemp(prefix="bc-outside-")
            outside = os.path.join(os.path.realpath(outside_dir), "secret")
            with open(outside, "w", encoding="utf-8") as fh:
                fh.write("x")
            link = os.path.join(root, "leak")
            try:
                os.symlink(outside, link)
                with mock.patch.dict(os.environ, {"RUNNER_TEMP": root}, clear=True):
                    with self.assertRaises(SystemExit) as ctx:
                        github_actions_file_path(link, label="GITHUB_OUTPUT")
                self.assertIn("outside RUNNER_TEMP", str(ctx.exception))
            finally:
                if os.path.lexists(link):
                    os.unlink(link)
                os.unlink(outside)
                os.rmdir(outside_dir)

    def test_rejects_resolved_escape_via_dotdot(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-runner-") as tmp:
            root = os.path.realpath(tmp)
            escape = os.path.join(root, "..", "not-under-root")
            with mock.patch.dict(os.environ, {"RUNNER_TEMP": root}, clear=True):
                with self.assertRaises(SystemExit) as ctx:
                    github_actions_file_path(escape, label="GITHUB_OUTPUT")
            self.assertIn("outside RUNNER_TEMP", str(ctx.exception))

    def test_requires_runner_roots(self) -> None:
        with mock.patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(SystemExit) as ctx:
                github_actions_file_path("/tmp/x", label="GITHUB_STEP_SUMMARY")
            self.assertIn("neither RUNNER_TEMP nor GITHUB_WORKSPACE", str(ctx.exception))

    def test_open_append_roundtrip(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-runner-") as tmp:
            root = os.path.realpath(tmp)
            target_dir = os.path.join(root, "_runner_file_commands")
            os.makedirs(target_dir, exist_ok=True)
            target = os.path.join(target_dir, "set_output_x")
            with mock.patch.dict(os.environ, {"RUNNER_TEMP": root}, clear=True):
                with open_github_actions_append(target, label="GITHUB_OUTPUT") as fh:
                    fh.write("full_suite=false\n")
            with open(target, encoding="utf-8") as fh:
                self.assertEqual(fh.read(), "full_suite=false\n")

    def test_open_append_accepts_non_hosted_runner_root(self) -> None:
        # Self-hosted RUNNER_TEMP is often /var/tmp or /srv/actions, not a
        # GitHub-hosted prefix. Containment is the runner root itself.
        if not (os.path.isdir("/var/tmp") and os.access("/var/tmp", os.W_OK)):
            self.skipTest("/var/tmp is not writable")
        with tempfile.TemporaryDirectory(prefix="bc-runner-", dir="/var/tmp") as tmp:
            root = os.path.realpath(tmp)
            self.assertTrue(root.startswith("/var/tmp") or root.startswith("/private/var/tmp"))
            target = os.path.join(root, "edition..2")
            with mock.patch.dict(os.environ, {"RUNNER_TEMP": root}, clear=True):
                got = github_actions_file_path(target, label="GITHUB_OUTPUT")
                self.assertEqual(got, os.path.realpath(target))
                with open_github_actions_append(target, label="GITHUB_OUTPUT") as fh:
                    fh.write("ok=1\n")
            with open(target, encoding="utf-8") as fh:
                self.assertEqual(fh.read(), "ok=1\n")


class EnvelopeTests(unittest.TestCase):
    """1 GiB / one-core measurement on ubuntu-latest."""

    def test_harness_paths_select_the_job_without_a_full_suite(self) -> None:
        for path in RELATIONS.envelope_paths:
            self.assertTrue((REPO / path).is_file(), path)
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertTrue(p.selected("envelope"), p.checks.keys())
                self.assertTrue(p.jobs["release"])

    def test_script_only_does_not_select_rust_tests(self) -> None:
        p = plan("scripts/bench/small-vps.sh")
        self.assertFalse(p.selected("rust_test"))
        self.assertEqual(p.prereqs("envelope"), [])
        argv = check_argv(p, "envelope")
        self.assertEqual(argv[0][:3], ["cargo", "install-platform", "--release"])
        self.assertIn("envelope_seed", argv[1])
        self.assertIn("--no-run", argv[1])
        self.assertNotIn("--ignored", argv[1])
        self.assertEqual(argv[2][:2], ["bash", "scripts/bench/envelope-container.sh"])
        env = [c.env for _, c in planned_commands(artifact(p), "envelope", CTX) if not _]
        self.assertNotIn("CARGO_BUILD_JOBS", env[0])
        self.assertEqual(env[2]["ENVELOPE_LABEL"], "ci")
        self.assertTrue(env[2]["BOOKCLERK_FILES_DIR"].endswith("/envelope"))

    def test_search_rebuild_selects_envelope_and_library_tests(self) -> None:
        p = plan("crates/bookclerk-search/src/engine.rs")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertTrue(p.selected("envelope"))
        self.assertTrue(p.selected("rust_test"))

    def test_compiled_envelope_packages_select_the_job_without_a_full_suite(self) -> None:
        sources = [
            "crates/bookclerk-db-exec/src/lower.rs",
            "crates/bookclerk-plugin-abi-sql/src/sql_types.rs",
            "crates/bookclerk-library/src/store.rs",
            "crates/bookclerk-library/src/store/lock_retry.rs",
            "crates/bookclerk-plugins/platform/database-sqlite/src/sqlite.rs",
        ]
        for path in sources:
            self.assertTrue((REPO / path).is_file(), path)
            with self.subTest(path=path):
                p = plan(path)
                self.assertFalse(p.full_suite, p.reasons)
                self.assertTrue(p.selected("envelope"), p.checks.keys())

    def test_db_exec_integration_test_does_not_select_envelope(self) -> None:
        p = plan("crates/bookclerk-db-exec/tests/fuzz_corpus.rs")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertFalse(p.selected("envelope"))

    def test_docs_do_not_select_it(self) -> None:
        p = plan("docs/plugins/README.md")
        self.assertFalse(p.selected("envelope"))
        self.assertFalse(p.jobs["release"])

    def test_workflow_edit_is_a_full_suite_including_envelope(self) -> None:
        p = plan(".github/workflows/ci.yml")
        self.assertTrue(p.full_suite)
        self.assertTrue(p.selected("envelope"))
        self.assertTrue(p.jobs["release"])

    def test_envelope_shares_the_release_job_and_its_step_gates(self) -> None:
        p = plan("scripts/bench/small-vps.sh")
        self.assertTrue(p.selected("envelope"))
        self.assertFalse(p.selected("release"))
        out = job_outputs(artifact(p))
        self.assertEqual(out["job_release"], "true")
        self.assertEqual(out["check_envelope"], "true")
        self.assertEqual(out["check_release"], "false")
        self.assertEqual(out["release_mode"], "none")

    def test_release_and_envelope_build_the_same_packages_once(self) -> None:
        # Another package set resolves other features, so the hosts would be
        # compiled again for the envelope.
        p = plan("crates/bookclerkd/src/api.rs")
        self.assertTrue(p.selected("envelope"))
        self.assertEqual(p.params("release")["mode"], "affected")
        release = [c for key, c in planned_commands(artifact(p), "release", CTX) if not key]
        envelope = [c for key, c in planned_commands(artifact(p), "envelope", CTX) if not key]
        self.assertEqual(release, envelope[:1])
        self.assertEqual(release[0].argv, ["cargo", "install-platform", "--release"])

    def test_every_shipped_package_is_in_the_envelope_platform_build(self) -> None:
        # `install-platform` builds the default members and the native
        # platform guests, so it covers whatever an affected build would.
        manifest = tomllib.loads((REPO / "Cargo.toml").read_text(encoding="utf-8"))
        roots = [REPO / member for member in manifest["workspace"]["default-members"]]
        roots += [path.parent for path in REPO.glob("crates/bookclerk-plugins/platform/*/Cargo.toml")]
        built = {tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["package"]["name"] for root in roots}
        self.assertLessEqual(set(RELATIONS.release_shipped), built)

    def test_build_only_main_push_builds_release_and_the_envelope_seed(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="push",
            force_full=True,
            build_only=True,
            paths=["Cargo.lock"],
            metadata=META,
            workspace=REPO,
        )
        self.assertTrue(plan_from_dict(art["predicted"]).selected("envelope"))
        out = job_outputs(art)
        self.assertEqual(out["job_release"], "true")
        self.assertEqual(out["check_release"], "true")
        # Kept so the seed's own dependency artifacts land in the release caches.
        self.assertEqual(out["check_envelope"], "true")

    def test_build_only_push_of_an_envelope_input_builds_only_the_envelope(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="push",
            build_only=True,
            paths=["scripts/bench/small-vps.sh"],
            metadata=META,
            workspace=REPO,
        )
        self.assertTrue(plan_from_dict(art["predicted"]).selected("envelope"))
        out = job_outputs(art)
        self.assertEqual(out["job_release"], "true")
        self.assertEqual(out["check_release"], "false")
        self.assertEqual(out["check_envelope"], "true")

    def test_build_only_push_compiles_windows_cluster_in_the_gateway_job(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="push",
            force_full=True,
            build_only=True,
            paths=["Cargo.lock"],
            metadata=META,
            workspace=REPO,
        )
        out = job_outputs(art)
        self.assertEqual(out["job_windows_cluster"], "false")
        self.assertEqual(out["job_native_gateway"], "true")
        self.assertEqual(out["check_windows_cluster"], "true")
        cmds = [build_only_command(c) for _, c in planned_commands(art, "windows_cluster", CTX) if not _]
        kept = [c.argv for c in cmds if c is not None]
        self.assertTrue(kept)
        self.assertTrue(all(argv[:2] == ["cargo", "test"] and argv[-1] == "--no-run" for argv in kept), kept)

    def test_hosted_check_needs_its_host_job_in_a_build_only_push(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="push",
            build_only=True,
            paths=["scripts/bench/small-vps.sh"],
            metadata=META,
            workspace=REPO,
        )
        self.assertEqual(job_outputs(art)["check_windows_cluster"], "false")

    def test_build_only_envelope_compiles_the_platform_and_seed_only(self) -> None:
        p = plan("crates/bookclerk-library/tests/envelope_seed.rs")
        cmds = [build_only_command(c) for _, c in planned_commands(artifact(p), "envelope", CTX) if not _]
        kept = [c for c in cmds if c is not None]
        self.assertEqual([c.argv[:2] for c in kept], [["cargo", "install-platform"], ["cargo", "test"]])
        self.assertIn("envelope_seed", kept[1].argv)

    def test_build_plan_digest_rekeys_only_the_cache_whose_builds_changed(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="push",
            force_full=True,
            build_only=True,
            paths=["Cargo.lock"],
            metadata=META,
            workspace=REPO,
        )
        before = execute.build_plan_digests(art, REPO)
        self.assertEqual(before, execute.build_plan_digests(art, REPO))
        with mock.patch.dict(execute.ENVELOPE_SEED_PROFILE, {"CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8"}):
            after = execute.build_plan_digests(art, REPO)
        self.assertNotEqual(before["release"], after["release"])
        self.assertEqual(before["lint"], after["lint"])
        self.assertEqual(before["debug"], after["debug"])
        # A hosted check counts toward its host job's cache.
        with mock.patch.dict(execute.BUILD_ONLY_HOSTED_CHECKS, {"windows_cluster": "release"}):
            moved = execute.build_plan_digests(art, REPO)
        self.assertNotEqual(before["debug"], moved["debug"])

    def test_envelope_seed_compiles_without_lto(self) -> None:
        p = plan("crates/bookclerk-library/tests/envelope_seed.rs")
        seed = [c for _, c in planned_commands(artifact(p), "envelope", CTX) if not _][1]
        self.assertEqual(seed.env["CARGO_PROFILE_RELEASE_LTO"], "off")
        self.assertEqual(seed.env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"], "16")


class RunnerLayoutTests(unittest.TestCase):
    """Test runner, retries, build-only main pushes and docs-only paths."""

    def test_merge_group_retries_once_and_fails_fast(self) -> None:
        p = plan("crates/bookclerk-cli/src/main.rs")
        for event, merge_group in (("merge_group", True), ("pull_request", False), ("push", False)):
            with self.subTest(event=event):
                art = dict(artifact(p), event=event)
                argv = [c.argv for key, c in planned_commands(art, "rust_test", CTX) if not key][0]
                self.assertEqual(argv[:3], ["cargo", "nextest", "run"])
                self.assertEqual("--retries" in argv, merge_group)
                self.assertEqual("--fail-fast" in argv, merge_group)
                self.assertEqual("--no-fail-fast" in argv, not merge_group)
                if merge_group:
                    self.assertEqual(argv[argv.index("--retries") + 1], "1")

    def test_windows_and_macos_use_the_report_profile(self) -> None:
        """The `test-os` job's `rust_test` runs every test under the `ci-os` profile, whatever the event."""
        p = plan("crates/bookclerk-cli/src/main.rs")
        for os_name in ("Windows", "Darwin"):
            ctx = dataclasses.replace(CTX, os_name=os_name)
            for event in ("merge_group", "pull_request", "push"):
                with self.subTest(os=os_name, event=event):
                    art = dict(artifact(p), event=event)
                    # Only the job's own signal picks the profile, not the OS.
                    plain = [c.argv for key, c in planned_commands(art, "rust_test", ctx) if not key][0]
                    self.assertNotIn(execute.NEXTEST_OS_PROFILE, plain)
                    with mock.patch.dict(os.environ, {execute.OS_SUITE_ENV: "1"}):
                        argv = [c.argv for key, c in planned_commands(art, "rust_test", ctx) if not key][0]
                    self.assertEqual(argv[argv.index("--profile") + 1], execute.NEXTEST_OS_PROFILE)
                    self.assertFalse({"--retries", "--fail-fast", "--no-fail-fast"} & set(argv))
        art = artifact(p)
        with mock.patch.dict(os.environ, {execute.OS_SUITE_ENV: "yes"}), self.assertRaises(ExecError):
            planned_commands(art, "rust_test", CTX)
        with tempfile.TemporaryDirectory() as cov, mock.patch.dict(
            os.environ, {execute.OS_SUITE_ENV: "1", execute.COVERAGE_DIR_ENV: cov}
        ), self.assertRaises(ExecError):
            planned_commands(art, "rust_test", CTX)
        with (REPO / ".config" / "nextest.toml").open("rb") as f:
            profile = tomllib.load(f)["profile"][execute.NEXTEST_OS_PROFILE]
        self.assertIs(profile["fail-fast"], False)
        self.assertEqual(profile["slow-timeout"], {"period": "60s", "terminate-after": 10})

    def test_whole_workspace_tests_split_into_parts(self) -> None:
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        self.assertEqual(json.loads(job_outputs(artifact(full))["test_parts"]), list(range(1, TEST_PARTS + 1)))
        # A selective run of a few packages and a build-only main push stay whole.
        self.assertEqual(job_outputs(artifact(plan("crates/bookclerk-config/src/lib.rs")))["test_parts"], "[1]")
        self.assertEqual(job_outputs(dict(artifact(full), build_only=True))["test_parts"], "[1]")

    def test_large_selective_tests_split_by_their_estimated_count(self) -> None:
        """A change most of the workspace depends on tests thousands of tests: it splits like the full suite."""
        wide = plan("crates/bookclerk-library/src/lib.rs", index=SOURCE_INDEX)
        params = wide.params("rust_test")
        self.assertNotIn("workspace", params)
        self.assertGreater(estimated_tests(SOURCE_INDEX, params["packages"]), (TEST_PARTS - 1) * TESTS_PER_PART)
        self.assertEqual(params["parts"], TEST_PARTS)
        self.assertEqual(json.loads(job_outputs(artifact(wide))["test_parts"]), list(range(1, TEST_PARTS + 1)))
        self.assertEqual(job_outputs(dict(artifact(wide), build_only=True))["test_parts"], "[1]")
        # Each part runs its share of the same packages; only the first the rest.
        whole = check_argv(wide, "rust_test")
        for k in range(1, TEST_PARTS + 1):
            with self.subTest(part=k), mock.patch.dict(os.environ, {"CI_TEST_PART": f"{k}/{TEST_PARTS}"}):
                argv = check_argv(wide, "rust_test")
                main = argv[0]
                self.assertEqual(main[main.index("--partition") + 1], f"count:{k}/{TEST_PARTS}")
                self.assertEqual([a for a in main if a not in ("--partition", f"count:{k}/{TEST_PARTS}")], whole[0])
                self.assertEqual(argv[1:], whole[1:] if k == 1 else [])

    def test_large_selective_tests_split_on_every_os(self) -> None:
        """The Windows and macOS legs split a large selective run too, up to each runner's own parts."""
        art = artifact(plan("crates/bookclerk-library/src/lib.rs", index=SOURCE_INDEX))
        outputs = (("os_test_matrix", execute.OS_TEST_PARTS), ("os_archive_matrix", execute.OS_ARCHIVE_PARTS))
        for estimated in range(1, TEST_PARTS + 1):
            art["execution"]["checks"]["rust_test"]["params"]["parts"] = estimated
            out = job_outputs(dict(art, linux_only=False))
            for key, runners in outputs:
                with self.subTest(output=key, estimated=estimated):
                    want = [
                        {"os": runner, "part": n, "parts": min(most, estimated)}
                        for runner, most in runners
                        for n in range(1, min(most, estimated) + 1)
                    ]
                    self.assertEqual(json.loads(out[key]), want)
                    # Every planned leg's job accepts its part and runs that share.
                    for leg in want:
                        split = f"{leg['part']}/{leg['parts']}"
                        env = {execute.OS_SUITE_ENV: "1", "CI_TEST_PART": split}
                        if key == "os_archive_matrix":
                            env[execute.TEST_ARCHIVE_ENV] = "run"
                        with mock.patch.dict(os.environ, env):
                            main = next(c.argv for k, c in planned_commands(art, "rust_test", CTX) if "nextest" in c.argv)
                        self.assertEqual(f"count:{split}" in main, leg["parts"] > 1)
        # A split no leg plans is refused: it would leave tests nobody runs.
        for env in (
            {execute.OS_SUITE_ENV: "1", "CI_TEST_PART": "1/2"},
            {execute.OS_SUITE_ENV: "1", "CI_TEST_PART": "1/3", execute.TEST_ARCHIVE_ENV: "run"},
            {"CI_TEST_PART": "1/2"},
        ):
            with self.subTest(env=env), mock.patch.dict(os.environ, env), self.assertRaisesRegex(ExecError, "part"):
                planned_commands(art, "rust_test", CTX)
        # A build-only main push only compiles, so it keeps one Windows leg.
        out = job_outputs(dict(art, linux_only=False, build_only=True))
        self.assertEqual([leg["parts"] for leg in json.loads(out["os_test_matrix"])], [1])
        self.assertEqual(json.loads(out["os_archive_matrix"]), [])

    def test_selective_parts_follow_the_estimate(self) -> None:
        self.assertEqual(selective_test_parts(0), 1)
        self.assertEqual(selective_test_parts(TESTS_PER_PART), 1)
        self.assertEqual(selective_test_parts(TESTS_PER_PART + 1), 2)
        self.assertEqual(selective_test_parts(100 * TESTS_PER_PART), TEST_PARTS)
        # A plan written before the planner estimated parts runs whole; a bad value fails.
        old = artifact(plan("crates/bookclerk-library/src/lib.rs", index=SOURCE_INDEX))
        del old["execution"]["checks"]["rust_test"]["params"]["parts"]
        self.assertEqual(job_outputs(old)["test_parts"], "[1]")
        for bad in (0, TEST_PARTS + 1, "2", True):
            with self.subTest(parts=bad):
                art = artifact(plan("crates/bookclerk-config/src/lib.rs"))
                art["execution"]["checks"]["rust_test"]["params"]["parts"] = bad
                with self.assertRaisesRegex(ExecError, "rust_test parts"):
                    job_outputs(art)

    def test_the_estimate_counts_test_attributes_of_each_package_once(self) -> None:
        with tempfile.TemporaryDirectory(prefix="bc-est-") as tmp:
            root = Path(tmp)
            files = {
                "outer/src/lib.rs": "#[test]\nfn a() {}\n    #[tokio::test(flavor = \"multi_thread\")]\nasync fn b() {}\n// #[test]\n",
                "outer/tests/it.rs": "#[test]\nfn c() {}\n#[cfg(test)]\nmod t {}\n",
                "outer/inner/src/lib.rs": "#[test]\nfn d() {}\n",
                "outer/target/debug/build/x.rs": "#[test]\nfn e() {}\n",
            }
            for rel, text in files.items():
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_text(text, encoding="utf-8")
            index = PackageIndex(
                by_name={"outer": PackageInfo("outer", "outer"), "inner": PackageInfo("inner", "outer/inner")},
                dirs=[("outer/inner", "inner"), ("outer", "outer")],
                compile_consumers={},
                dev_consumers={},
                workspace_root=str(root),
            )
            self.assertEqual(estimated_tests(index, ["outer"]), 3)
            self.assertEqual(estimated_tests(index, ["inner"]), 1)
            self.assertEqual(estimated_tests(index, ["outer", "inner", "inner", "missing"]), 4)

    def test_each_part_runs_its_share_and_only_the_first_the_rest(self) -> None:
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        whole = check_argv(full, "rust_test")
        for k in range(1, TEST_PARTS + 1):
            with self.subTest(part=k), mock.patch.dict(os.environ, {"CI_TEST_PART": f"{k}/{TEST_PARTS}"}):
                argv = check_argv(full, "rust_test")
                main = argv[0]
                self.assertEqual(main[main.index("--partition") + 1], f"count:{k}/{TEST_PARTS}")
                self.assertEqual([a for a in main if a not in ("--partition", f"count:{k}/{TEST_PARTS}")], whole[0])
                # Custom harnesses, feature runs and bench/example builds run once.
                if k == 1:
                    self.assertEqual(argv[1:], whole[1:])
                else:
                    self.assertEqual(argv, [main])
        with mock.patch.dict(os.environ, {"CI_TEST_PART": "1/1"}):
            self.assertEqual(check_argv(full, "rust_test"), whole)

    def test_a_bad_part_fails(self) -> None:
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        for bad in ("0/3", "4/3", "1", "1/3/3", "a/b", "10/10", " 1/3"):
            with self.subTest(value=bad), mock.patch.dict(os.environ, {"CI_TEST_PART": bad}):
                with self.assertRaisesRegex(ExecError, "CI_TEST_PART"):
                    check_argv(full, "rust_test")
        # A selective run splits only into the parts its plan asks for.
        small = plan("crates/bookclerk-config/src/lib.rs")
        self.assertEqual(small.params("rust_test")["parts"], 1)
        with mock.patch.dict(os.environ, {"CI_TEST_PART": "2/3"}):
            with self.assertRaisesRegex(ExecError, "selective rust_test in 1 part"):
                check_argv(small, "rust_test")
        with mock.patch.dict(os.environ, {"CI_TEST_PART": "1/2"}):
            with self.assertRaisesRegex(ExecError, "in 3 part"):
                check_argv(plan("crates/bookclerk-library/src/lib.rs", index=SOURCE_INDEX), "rust_test")

    def test_a_shared_test_build_archives_once_and_parts_only_run(self) -> None:
        """`build` archives after the prerequisites, `extras` runs the rest, `run` tests one part from the archive."""
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        art = artifact(full)
        archive_file = str(CTX.tmp / execute.NEXTEST_ARCHIVE_FILE)
        suite = {execute.OS_SUITE_ENV: "1"}
        with mock.patch.dict(os.environ, suite):
            whole = planned_commands(art, "rust_test", CTX)
        prereqs = [(key, c.argv) for key, c in whole if key]
        self.assertTrue(prereqs)
        rest = [c.argv for key, c in whole if not key][1:]
        self.assertTrue(rest)

        with mock.patch.dict(os.environ, {**suite, execute.TEST_ARCHIVE_ENV: "build"}):
            build = planned_commands(art, "rust_test", CTX)
        self.assertEqual([(key, c.argv) for key, c in build if key], prereqs)
        mkdir, archive = [c.argv for key, c in build if not key]
        self.assertEqual(mkdir, ["<mkdir>", str(Path(archive_file).parent)])
        self.assertEqual(archive[:4], ["cargo", "nextest", "archive", "--tests"])
        self.assertEqual(archive[archive.index("--profile") + 1], execute.NEXTEST_OS_PROFILE)
        self.assertEqual(archive[archive.index("--archive-file") + 1], archive_file)
        self.assertIn("--workspace", archive)
        self.assertNotIn("--partition", archive)

        with mock.patch.dict(os.environ, {**suite, execute.TEST_ARCHIVE_ENV: "extras"}):
            extras = planned_commands(art, "rust_test", CTX)
        # The prerequisites again (each runs once per job), then the rest.
        self.assertEqual([(key, c.argv) for key, c in extras if key], prereqs)
        self.assertEqual([c.argv for key, c in extras if not key], rest)

        for k in (1, 2):
            env = {**suite, execute.TEST_ARCHIVE_ENV: "run", "CI_TEST_PART": f"{k}/2"}
            with self.subTest(part=k), mock.patch.dict(os.environ, env):
                run = planned_commands(art, "rust_test", CTX)
                self.assertEqual([key for key, _ in run], [""], "a part compiles nothing")
                cmd = run[0][1]
                argv = cmd.argv
                self.assertEqual(argv[:3], ["cargo", "nextest", "run"])
                self.assertEqual(argv[argv.index("--archive-file") + 1], archive_file)
                self.assertEqual(argv[argv.index("--workspace-remap") + 1], str(CTX.workspace))
                self.assertEqual(argv[argv.index("--extract-to") + 1], str(CTX.workspace))
                self.assertIn("--extract-overwrite", argv)
                self.assertEqual(argv[argv.index("--partition") + 1], f"count:{k}/2")
                self.assertEqual(argv[argv.index("--profile") + 1], execute.NEXTEST_OS_PROFILE)
                self.assertIn("binary_id(bookclerk-plugin-catalog::plugin_mutation_lock)", argv[argv.index("-E") + 1])
                # The archive fixes the targets: no build arguments.
                self.assertFalse({"--tests", "--workspace", "--exclude", "-p"} & set(argv))
                self.assertEqual(cmd.env["BOOKCLERK_REQUIRE_TEST_GUESTS"], "1")
                self.assertIn("BOOKCLERK_WORKERD_BIN", cmd.env)

    def test_a_shared_test_build_refuses_what_it_cannot_do(self) -> None:
        full = build_plan(["docs/x.md"], INDEX, RELATIONS, force_full=True, guests=GUESTS)
        art = artifact(full)
        cases = [
            ({execute.OS_SUITE_ENV: "1", execute.TEST_ARCHIVE_ENV: "yes"}, "CI_TEST_ARCHIVE"),
            ({execute.TEST_ARCHIVE_ENV: "run"}, "OS suite"),
            ({execute.OS_SUITE_ENV: "1", execute.TEST_ARCHIVE_ENV: "build", "CI_TEST_PART": "1/2"}, "every part"),
            ({execute.OS_SUITE_ENV: "1", execute.TEST_ARCHIVE_ENV: "extras", "CI_TEST_PART": "1/2"}, "every part"),
        ]
        for env, message in cases:
            with self.subTest(env=env), mock.patch.dict(os.environ, env), self.assertRaisesRegex(ExecError, message):
                planned_commands(art, "rust_test", CTX)
        with mock.patch.dict(os.environ, {execute.OS_SUITE_ENV: "1", execute.TEST_ARCHIVE_ENV: "build"}):
            with self.assertRaisesRegex(ExecError, "build-only"):
                planned_commands(dict(art, build_only=True), "rust_test", CTX)

    def test_the_os_archive_carries_the_helpers(self) -> None:
        """The `ci-os` profile's archive takes the top of target/debug: helpers, guests and workerd."""
        with (REPO / ".config" / "nextest.toml").open("rb") as f:
            include = tomllib.load(f)["profile"][execute.NEXTEST_OS_PROFILE]["archive"]["include"]
        top = next(i for i in include if i["path"] == "debug")
        self.assertEqual((top["relative-to"], top["depth"], top["on-missing"]), ("target", 1, "error"))
        self.assertIn("debug/pyodide-bundles", [i["path"] for i in include])

    def test_custom_harness_target_runs_with_cargo_test(self) -> None:
        p = plan("crates/bookclerk-plugin-catalog/src/extract.rs")
        argv = check_argv(p, "rust_test")
        nextest = next(a for a in argv if a[:2] == ["cargo", "nextest"])
        self.assertIn("binary_id(bookclerk-plugin-catalog::plugin_mutation_lock)", nextest[nextest.index("-E") + 1])
        self.assertIn(["cargo", "test", "-p", "bookclerk-plugin-catalog", "--test", "plugin_mutation_lock"], argv)
        other = check_argv(plan("crates/bookclerk-cli/src/main.rs"), "rust_test")
        self.assertNotIn("-E", other[0])
        self.assertEqual(len(other), 1)

    def build_only_artifact(self) -> dict:
        return resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="push",
            force_full=True,
            build_only=True,
            paths=["Cargo.lock"],
            metadata=META,
            workspace=REPO,
        )

    def test_build_only_runs_only_cache_saving_jobs(self) -> None:
        art = self.build_only_artifact()
        self.assertTrue(art["build_only"])
        validate(art, run_id="9", checkout_sha="abc")
        on = {job for job, run in plan_from_dict(art["execution"]).jobs.items() if run}
        self.assertEqual(on, set(BUILD_ONLY_JOBS))
        out = job_outputs(art)
        self.assertEqual(out["job_e2e"], "false")
        self.assertEqual(out["job_postgres"], "false")
        needs = {"plan": {"result": "success"}}
        for job in JOB_CHECKS:
            needs[job] = {"result": "success" if job in BUILD_ONLY_JOBS else "skipped"}
        # The macOS job runs the native-gateway leg, which saves the macOS
        # cache; `test-os` saves the Windows test cache and `test-os-build`
        # the macOS one. The shared macOS parts only test, so they skip.
        needs["macos"] = {"result": "success"}
        needs["test-os"] = {"result": "success"}
        needs["test-os-build"] = {"result": "success"}
        needs["test-os-shared"] = {"result": "skipped"}
        self.assertEqual(gate(art, needs), [])
        self.assertEqual(json.loads(out["os_archive_runners"]), ["macos-latest"])
        self.assertEqual(json.loads(out["os_archive_matrix"]), [])
        self.assertTrue(gate(art, dict(needs, **{"test-os-shared": {"result": "success"}})))

    def test_build_only_compiles_and_runs_nothing(self) -> None:
        art = self.build_only_artifact()
        execution = plan_from_dict(art["execution"])
        for check in execution.checks:
            if check in ("doctest", "api_docs"):
                continue  # Run whole; see test_build_only_runs_doctests_and_api_docs.
            for key, cmd in planned_commands(art, check, CTX):
                with self.subTest(check=check, argv=cmd.argv):
                    self.assertEqual(cmd.argv[0], "cargo", cmd.argv)
                    self.assertNotIn("nextest", cmd.argv)
                    self.assertNotIn("fmt", cmd.argv[:2])
                    self.assertNotIn("--doc", cmd.argv)
                    if cmd.argv[1] == "test":
                        self.assertEqual(cmd.argv.count("--no-run"), 1)
                        self.assertNotIn("--", cmd.argv)
                    if key:
                        self.assertTrue(key.startswith(("build-", "ensure_workerd-")), key)
        tests = [c.argv for key, c in planned_commands(art, "rust_test", CTX) if not key]
        self.assertEqual(
            tests[0], ["cargo", "test", "--tests", "--workspace", "--exclude", E2E_PACKAGE, "--no-run"]
        )
        self.assertIn(["cargo", "build-app", "--release", "--platform"], [c.argv for _, c in planned_commands(art, "release", CTX)])

    def test_current_saved_cache_skips_only_build_only_commands(self) -> None:
        art = self.build_only_artifact()
        for check in plan_from_dict(art["execution"]).checks:
            with self.subTest(check=check):
                self.assertEqual(planned_commands(art, check, CTX, saved_cache_current=True), [])
        # Never skips anything outside a build-only run.
        pr = artifact(plan("crates/bookclerk-cli/src/main.rs"))
        for check in plan_from_dict(pr["execution"]).checks:
            with self.subTest(check=check):
                self.assertEqual(
                    planned_commands(pr, check, CTX, saved_cache_current=True), planned_commands(pr, check, CTX)
                )

    def test_build_only_keeps_bench_compiles(self) -> None:
        bench = ["cargo", "bench", "-p", "bookclerk-naming", "--benches", "--no-run"]
        kept = build_only_command(Command("bench targets build", bench))
        self.assertIsNotNone(kept)
        assert kept is not None
        self.assertEqual(kept.argv, bench)
        self.assertIsNone(build_only_command(Command("bench run", bench[:-1])))

    def test_build_only_runs_doctests_and_api_docs(self) -> None:
        # Both build `--all-features` dependencies no other command builds,
        # so the main push runs them whole to leave those in the lint cache.
        art = self.build_only_artifact()
        doctests = [c.argv for _, c in planned_commands(art, "doctest", CTX)]
        self.assertEqual(doctests, [["cargo", "test", "--workspace", "--exclude", "bookclerk-desktop", "--doc", "--all-features"]])
        api_docs = [c.argv for _, c in planned_commands(art, "api_docs", CTX)]
        self.assertEqual(api_docs, [["./scripts/generate-api-docs.sh", "--check", "--all"]])
        # Other scripts still drop out.
        self.assertIsNone(build_only_command(Command("store-free host scan", ["./scripts/check-store-free-hosts.sh"])))

    def test_a_rust_bump_renders_the_rust_reference(self) -> None:
        # The docs publish renders the Rust reference from rustdoc JSON, whose
        # format can change with Rust; a bump renders it before main does.
        render = ["python3", "scripts/docs-markdown.py", "--skip-typescript", "--skip-python"]
        for path in ("rust-toolchain.toml", "scripts/rustdoc_markdown.py", ".github/workflows/docs-publish.yml"):
            with self.subTest(path=path):
                p = plan(path)
                self.assertTrue(p.params("api_docs")["rust_markdown"])
                api_docs = [c.argv for _, c in planned_commands(artifact(p), "api_docs", CTX)]
                self.assertEqual(api_docs, [["./scripts/generate-api-docs.sh", "--check", "--all"], render])
                self.assertIsNone(build_only_command(Command("Rust reference as Markdown", render)))
        # Other full-suite causes leave it to the publish.
        for path in ("Cargo.lock", ".tool-versions"):
            with self.subTest(path=path):
                self.assertNotIn("rust_markdown", plan(path).params("api_docs"))

    def draft_artifact(self, *paths: str, force_full: bool = False) -> dict:
        return resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="pull_request",
            force_full=force_full,
            draft=True,
            paths=list(paths),
            metadata=META,
            workspace=REPO,
        )

    def test_draft_runs_only_the_fast_jobs_and_defers_the_rest(self) -> None:
        art = self.draft_artifact("Cargo.lock")
        self.assertTrue(art["draft"])
        validate(art, run_id="9", checkout_sha="abc")
        predicted = plan_from_dict(art["predicted"])
        execution = plan_from_dict(art["execution"])
        self.assertTrue(predicted.full_suite)
        on = {job for job, run in execution.jobs.items() if run}
        self.assertEqual(on, set(DRAFT_JOBS))
        self.assertEqual(set(execution.checks), {c for j in DRAFT_JOBS for c in JOB_CHECKS[j]})
        # Every check the prediction selected either runs or is deferred.
        self.assertEqual(set(execution.checks) | set(art["deferred"]), set(predicted.checks))
        self.assertTrue(set(art["deferred"]).isdisjoint(execution.checks))
        self.assertIn("e2e", art["deferred"])
        self.assertIn("site_test", art["deferred"])
        # The fast jobs keep their full-suite scope.
        self.assertIs(execution.params("rust_test").get("workspace"), True)
        out = job_outputs(art)
        for job in JOB_CHECKS:
            with self.subTest(job=job):
                self.assertEqual(out[f"job_{job.replace('-', '_')}"], "true" if job in DRAFT_JOBS else "false")
        needs = {"plan": {"result": "success"}}
        for job in [*JOB_CHECKS, *OS_LEG_JOBS]:
            needs[job] = {"result": "success" if job in DRAFT_JOBS else "skipped"}
        # Not resolved Linux-only, so `test` also runs on Windows and macOS.
        needs["test-os"] = {"result": "success"}
        needs["test-os-build"] = {"result": "success"}
        needs["test-os-shared"] = {"result": "success"}
        self.assertEqual(gate(art, needs), [])
        # A deferred job that ran anyway is a mismatch the gate reports.
        self.assertTrue(gate(art, dict(needs, e2e={"result": "success"})))
        self.assertIn("Draft pull request", execute.artifact_summary(art))

    def test_draft_of_a_worker_change_runs_only_the_lint(self) -> None:
        art = self.draft_artifact("tools/site/src/worker.ts")
        self.assertIn("site_test", plan_from_dict(art["predicted"]).checks)
        on = {job for job, run in plan_from_dict(art["execution"]).jobs.items() if run}
        self.assertEqual(on, {"check"})
        self.assertIn("site_test", art["deferred"])
        self.assertIn("| `site_test` | deferred: draft", execute.artifact_summary(art))

    def test_ready_pull_request_defers_nothing(self) -> None:
        art = resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="pull_request",
            paths=["Cargo.lock"],
            metadata=META,
            workspace=REPO,
        )
        self.assertFalse(art["draft"])
        self.assertEqual(art["deferred"], [])
        self.assertEqual(art["execution"], art["predicted"])

    def test_draft_and_build_only_are_exclusive(self) -> None:
        with self.assertRaises(ExecError):
            resolve(
                base=None,
                head=None,
                selective_ci="1",
                run_id="9",
                checkout_sha="abc",
                event="push",
                build_only=True,
                draft=True,
                paths=["Cargo.lock"],
                metadata=META,
                workspace=REPO,
            )

    def test_validate_rejects_a_malformed_draft_record(self) -> None:
        base = artifact(plan("crates/bookclerk-cli/src/main.rs"))
        for bad in (
            {"draft": "yes"},
            {"deferred": "e2e"},
            {"deferred": ["no_such_check"]},
            {"deferred": ["e2e"]},
        ):
            with self.subTest(bad=bad), self.assertRaises(ExecError):
                validate(dict(base, **bad), run_id="1", checkout_sha="c")
        for key in ("draft", "deferred"):
            broken = dict(base)
            del broken[key]
            with self.subTest(missing=key), self.assertRaises(ExecError):
                validate(broken, run_id="1", checkout_sha="c")
        validate(dict(base, draft=True, deferred=["e2e"]), run_id="1", checkout_sha="c")

    def ready_artifact(self, *paths: str, linux_only: bool = True) -> dict:
        return resolve(
            base=None,
            head=None,
            selective_ci="1",
            run_id="9",
            checkout_sha="abc",
            event="pull_request",
            linux_only=linux_only,
            paths=list(paths),
            metadata=META,
            workspace=REPO,
        )

    def test_ready_pull_request_leaves_windows_and_macos_to_the_queue(self) -> None:
        art = self.ready_artifact("Cargo.lock")
        validate(art, run_id="9", checkout_sha="abc")
        predicted = plan_from_dict(art["predicted"])
        execution = plan_from_dict(art["execution"])
        self.assertEqual(art["deferred"], sorted(QUEUE_ONLY_CHECKS))
        self.assertEqual(set(execution.checks), set(predicted.checks) - QUEUE_ONLY_CHECKS)
        out = job_outputs(art)
        self.assertEqual(json.loads(out["os_matrix"]), ["ubuntu-latest"])
        self.assertEqual(out["os_legs"], "false")
        self.assertEqual(out["job_windows_cluster"], "false")
        self.assertEqual(json.loads(out["os_test_matrix"]), [])
        self.assertEqual(json.loads(out["os_archive_runners"]), [])
        self.assertEqual(json.loads(out["os_archive_matrix"]), [])
        for job in ("check", "test", "e2e", "release", "confinement", "native_gateway", "tray", "postgres", "site"):
            with self.subTest(job=job):
                self.assertEqual(out[f"job_{job}"], "true")
        expected = expected_jobs(art)
        self.assertFalse(expected["macos"])
        self.assertFalse(expected["windows-cluster"])
        needs = {"plan": {"result": "success"}}
        for job, want in expected.items():
            needs[job] = {"result": "success" if want else "skipped"}
        self.assertEqual(gate(art, needs), [])
        self.assertTrue(gate(art, dict(needs, macos={"result": "success"})))
        summary = execute.artifact_summary(art)
        self.assertIn("**Linux only**", summary)
        self.assertIn("| `windows_cluster` | deferred: Windows, runs in the merge queue", summary)

    def test_merge_group_and_main_run_every_platform(self) -> None:
        for build_only in (False, True):
            with self.subTest(build_only=build_only):
                art = resolve(
                    base=None,
                    head=None,
                    selective_ci="1",
                    run_id="9",
                    checkout_sha="abc",
                    event="push" if build_only else "merge_group",
                    force_full=True,
                    build_only=build_only,
                    paths=["Cargo.lock"],
                    metadata=META,
                    workspace=REPO,
                )
                self.assertFalse(art["linux_only"])
                self.assertEqual(art["deferred"], [])
                out = job_outputs(art)
                self.assertEqual(json.loads(out["os_matrix"]), ["ubuntu-latest", "windows-latest"])
                self.assertEqual(out["os_legs"], "true")
                self.assertTrue(expected_jobs(art)["macos"])
                # The full suite on Windows and macOS: every part in the
                # queue, one compile-only leg per OS on the main push.
                legs = json.loads(out["os_test_matrix"])
                want = [
                    {"os": runner, "part": n, "parts": 1 if build_only else parts}
                    for runner, parts in execute.OS_TEST_PARTS
                    for n in range(1, (1 if build_only else parts) + 1)
                ]
                self.assertEqual(legs, want)
                # macOS builds once and shares it: one build leg, and in the
                # queue one leg per part that runs from it.
                self.assertEqual(json.loads(out["os_archive_runners"]), [r for r, _ in execute.OS_ARCHIVE_PARTS])
                shared = [
                    {"os": runner, "part": n, "parts": parts}
                    for runner, parts in execute.OS_ARCHIVE_PARTS
                    for n in range(1, parts + 1)
                ]
                self.assertEqual(json.loads(out["os_archive_matrix"]), [] if build_only else shared)
                # CI Gate needs them wherever they run.
                self.assertTrue(expected_jobs(art)["test-os"])
                self.assertTrue(expected_jobs(art)["test-os-build"])
                self.assertEqual(expected_jobs(art)["test-os-shared"], not build_only)
        self.assertEqual(job_outputs(self.ready_artifact("Cargo.lock", linux_only=False))["job_windows_cluster"], "true")

    def test_a_small_selective_shared_test_build_runs_one_part(self) -> None:
        """A run testing few packages archives them and runs them in one part, as `test-os` does."""
        art = self.ready_artifact("crates/bookclerk-cli/src/main.rs", linux_only=False)
        self.assertFalse(execute.plan_from_dict(art["execution"]).params("rust_test").get("workspace"))
        out = job_outputs(art)
        self.assertEqual(json.loads(out["os_archive_matrix"]), [{"os": r, "part": 1, "parts": 1} for r, _ in execute.OS_ARCHIVE_PARTS])
        env = {execute.OS_SUITE_ENV: "1", execute.TEST_ARCHIVE_ENV: "run", "CI_TEST_PART": "1/1"}
        with mock.patch.dict(os.environ, env):
            argv = [c.argv for _, c in planned_commands(art, "rust_test", CTX)]
        self.assertEqual(len(argv), 1)
        self.assertIn("--archive-file", argv[0])
        self.assertNotIn("--partition", argv[0])

    def test_a_shared_test_build_needs_packages_to_archive(self) -> None:
        """With no package to test, no part runs from an archive and the archive steps refuse."""
        art = self.ready_artifact("crates/bookclerk-cli/src/main.rs", linux_only=False)
        params = art["execution"]["checks"]["rust_test"]["params"]
        for key in ("packages", "workspace"):
            params.pop(key, None)
        self.assertEqual(json.loads(job_outputs(art)["os_archive_matrix"]), [])
        for mode in ("build", "run"):
            env = {execute.OS_SUITE_ENV: "1", execute.TEST_ARCHIVE_ENV: mode}
            with self.subTest(mode=mode), mock.patch.dict(os.environ, env), self.assertRaisesRegex(ExecError, "needs packages"):
                planned_commands(art, "rust_test", CTX)

    def test_linux_only_and_build_only_are_exclusive(self) -> None:
        with self.assertRaises(ExecError):
            resolve(
                base=None,
                head=None,
                selective_ci="1",
                run_id="9",
                checkout_sha="abc",
                event="push",
                build_only=True,
                linux_only=True,
                paths=["Cargo.lock"],
                metadata=META,
                workspace=REPO,
            )
        base = artifact(plan("crates/bookclerk-cli/src/main.rs"))
        for bad in (
            {"linux_only": 1},
            {"build_only": True, "linux_only": True},
            {"deferred": ["windows_cluster"]},
            {"linux_only": True, "deferred": ["e2e"]},
        ):
            with self.subTest(bad=bad), self.assertRaises(ExecError):
                validate(dict(base, **bad), run_id="1", checkout_sha="c")
        validate(dict(base, linux_only=True, deferred=["windows_cluster"]), run_id="1", checkout_sha="c")

    def test_pull_request_and_merge_group_are_never_build_only(self) -> None:
        art = artifact(plan("crates/bookclerk-cli/src/main.rs"))
        self.assertFalse(art["build_only"])
        argv = check_argv(plan("crates/bookclerk-cli/src/main.rs"), "rust_test")[0]
        self.assertNotIn("--no-run", argv)

    def test_prose_and_plan_job_tests_select_nothing(self) -> None:
        p = plan(
            "README.md",
            "AGENTS.md",
            "config/config.example.toml",
            "scripts/tests/test_ci_plan.py",
            "scripts/tests/ci_plan_fixtures/workspace_metadata.json",
        )
        self.assertFalse(p.full_suite, p.reasons)
        # Only markdownlint and Prettier read them.
        self.assertEqual(sorted(p.checks), ["lint"])
        self.assertEqual(
            p.checks["lint"]["why"],
            ["path AGENTS.md", "path README.md", "path scripts/tests/ci_plan_fixtures/workspace_metadata.json"],
        )

    def test_lint_configuration_runs_only_lint(self) -> None:
        p = plan(".prettierrc.json", ".prettierignore", ".markdownlint-cli2.jsonc", "tools/lint/package.json")
        self.assertFalse(p.full_suite, p.reasons)
        self.assertEqual(sorted(p.checks), ["lint"])
        self.assertEqual({j for j, on in p.jobs.items() if on}, {"check"})

    def test_lint_follows_the_files_the_tools_read(self) -> None:
        self.assertIn("lint", plan("ui/public/site.webmanifest").checks)
        for path in ("tools/demo/src/pages/index.html", "tools/site/package-lock.json"):
            with self.subTest(path=path):
                self.assertNotIn("lint", plan(path).checks)

    def test_lint_runs_prettier_and_markdownlint_without_cargo(self) -> None:
        art = artifact(plan("tools/lint/package.json"))
        labels = [c.label for _, c in planned_commands(art, "lint", CTX)]
        self.assertEqual(labels, ["npm ci (tools/lint)", "prettier --check", "markdownlint"])
        self.assertEqual(job_outputs(art)["check_needs_cargo"], "false")
        self.assertEqual(job_outputs(art)["check_needs_node"], "true")


LOCK_BASE = """version = 4

[[package]]
name = "bookclerkd"
version = "0.1.0"
dependencies = [
 "bookclerk-config",
 "serde",
]

[[package]]
name = "bookclerk-config"
version = "0.1.0"
dependencies = [
 "serde",
]

[[package]]
name = "serde"
version = "1.0.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aa"
"""

ROOT_BASE = """[workspace]
resolver = "2"
members = ["crates/bookclerkd", "crates/bookclerk-config"]

[workspace.dependencies]
bookclerk-config = { path = "crates/bookclerk-config" }
serde = "1"

[profile.dev]
debug = 1
"""


class WorkspaceManifestScopeTests(unittest.TestCase):
    """Root manifest changes confined to members select those members only."""

    def scope(self, path: str, old: str, new: str) -> list[str] | None:
        return workspace_manifest_scope(path, old, new, INDEX)

    def test_member_edge_in_the_lockfile_selects_that_member(self) -> None:
        new = LOCK_BASE.replace(' "bookclerk-config",\n "serde",\n]\n\n[[package]]\nname = "bookclerk-config"',
                                ' "bookclerk-config",\n "bookclerkd",\n "serde",\n]\n\n[[package]]\nname = "bookclerk-config"')
        self.assertNotEqual(new, LOCK_BASE)
        self.assertEqual(self.scope("Cargo.lock", LOCK_BASE, new), ["bookclerkd"])

    def test_registry_package_change_stays_full(self) -> None:
        bumped = LOCK_BASE.replace('version = "1.0.1"', 'version = "1.0.2"')
        self.assertIsNone(self.scope("Cargo.lock", LOCK_BASE, bumped))
        added = LOCK_BASE + '\n[[package]]\nname = "itoa"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "bb"\n'
        self.assertIsNone(self.scope("Cargo.lock", LOCK_BASE, added))

    def test_lockfile_format_change_stays_full(self) -> None:
        self.assertIsNone(self.scope("Cargo.lock", LOCK_BASE, LOCK_BASE.replace("version = 4", "version = 3")))

    def test_new_member_in_the_lockfile_is_selected(self) -> None:
        new = LOCK_BASE + '\n[[package]]\nname = "bookclerk-naming"\nversion = "0.1.0"\n'
        self.assertEqual(self.scope("Cargo.lock", LOCK_BASE, new), ["bookclerk-naming"])

    def test_unknown_path_package_stays_full(self) -> None:
        new = LOCK_BASE + '\n[[package]]\nname = "not-a-member"\nversion = "0.1.0"\n'
        self.assertIsNone(self.scope("Cargo.lock", LOCK_BASE, new))

    def test_unparsable_or_missing_file_stays_full(self) -> None:
        self.assertIsNone(self.scope("Cargo.lock", LOCK_BASE, "[[package"))
        self.assertIsNone(self.scope("Cargo.lock", None, LOCK_BASE))
        self.assertIsNone(self.scope("Cargo.lock", LOCK_BASE, None))

    def test_added_member_and_path_dependency_select_the_new_member(self) -> None:
        new = ROOT_BASE.replace(
            'members = ["crates/bookclerkd", "crates/bookclerk-config"]',
            'members = ["crates/bookclerkd", "crates/bookclerk-config", "crates/bookclerk-naming"]',
        ).replace("serde = \"1\"", "bookclerk-naming = { path = \"crates/bookclerk-naming\" }\nserde = \"1\"")
        self.assertEqual(self.scope("Cargo.toml", ROOT_BASE, new), ["bookclerk-naming"])

    def test_path_dependency_features_select_that_member(self) -> None:
        new = ROOT_BASE.replace(
            'bookclerk-config = { path = "crates/bookclerk-config" }',
            'bookclerk-config = { path = "crates/bookclerk-config", features = ["x"] }',
        )
        self.assertEqual(self.scope("Cargo.toml", ROOT_BASE, new), ["bookclerk-config"])

    def test_root_manifest_changes_past_members_stay_full(self) -> None:
        for new in (
            ROOT_BASE.replace('serde = "1"', 'serde = "1.0.200"'),
            ROOT_BASE.replace("debug = 1", "debug = 0"),
            ROOT_BASE.replace('resolver = "2"', 'resolver = "3"'),
            ROOT_BASE.replace(', "crates/bookclerk-config"]', "]"),
            ROOT_BASE + "\n[patch.crates-io]\nserde = { path = \"../serde\" }\n",
            ROOT_BASE.replace(
                'members = ["crates/bookclerkd", "crates/bookclerk-config"]',
                'members = ["crates/bookclerkd", "crates/bookclerk-config", "crates/not-a-member"]',
            ),
        ):
            with self.subTest(new=new):
                self.assertIsNone(self.scope("Cargo.toml", ROOT_BASE, new))

    def test_scoped_manifest_selects_members_not_the_full_suite(self) -> None:
        p = build_plan(["Cargo.lock"], INDEX, RELATIONS, guests=GUESTS, scoped_manifests={"Cargo.lock": ["bookclerkd"]})
        self.assertFalse(p.full_suite)
        self.assertIn("bookclerkd", p.changed_packages)
        self.assertTrue(p.selected("rust_test"))
        self.assertTrue(plan("Cargo.lock").full_suite)

    def test_scoped_members_select_what_their_own_manifests_select(self) -> None:
        for member in ("bookclerk-workerd", "bookclerkd", "bookclerk-dev"):
            with self.subTest(member=member):
                manifest = f"{INDEX.by_name[member].manifest_dir}/Cargo.toml"
                own = build_plan([manifest], INDEX, RELATIONS, guests=GUESTS)
                scoped = build_plan(
                    ["Cargo.lock"], INDEX, RELATIONS, guests=GUESTS, scoped_manifests={"Cargo.lock": [member]}
                )
                self.assertFalse(scoped.full_suite)
                self.assertEqual(
                    sorted(c for c in ALL_CHECKS if scoped.selected(c)),
                    sorted(c for c in ALL_CHECKS if own.selected(c)),
                )
                self.assertEqual(scoped.changed_packages, own.changed_packages)

    def test_git_range_scopes_a_member_only_lockfile_change(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def git(*args: str) -> str:
                return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
            git("init", "-q")
            git("config", "user.email", "ci@example.invalid")
            git("config", "user.name", "ci")
            git("config", "commit.gpgsign", "false")
            (root / "Cargo.lock").write_text(LOCK_BASE, encoding="utf-8")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            new = LOCK_BASE + '\n[[package]]\nname = "bookclerk-naming"\nversion = "0.1.0"\n'
            (root / "Cargo.lock").write_text(new, encoding="utf-8")
            git("commit", "-qam", "head")
            head = git("rev-parse", "HEAD")
            p = plan_from_event(base=base, head=head, workspace_root=root, metadata=META, relations=RELATIONS)
            self.assertFalse(p.full_suite)
            self.assertIn("bookclerk-naming", p.changed_packages)
            forced = plan_from_event(base=base, head=head, workspace_root=root, metadata=META, relations=RELATIONS, paths=["Cargo.lock"])
            self.assertTrue(forced.full_suite)


MANIFEST_CORPUS = Path(__file__).resolve().parent / "manifest_scope_corpus"


def _oracle_norm(path: str) -> str:
    out = path.replace("\\", "/")
    while out[:2] == "./":
        out = out[2:]
    return out


def _canon(value: object) -> str:
    return json.dumps(value, sort_keys=True, default=repr)


def oracle_lock_scope(old: dict, new: dict) -> list[str] | None:
    """Independent model: only source-less entries differ, all of them members."""
    if _canon({k: v for k, v in old.items() if k != "package"}) != _canon(
        {k: v for k, v in new.items() if k != "package"}
    ):
        return None
    tables = []
    for doc in (old, new):
        pk = doc.get("package", [])
        if type(pk) is not list or any(type(x) is not dict for x in pk):
            return None
        tables.append(pk)
    if [_canon(x) for x in tables[0] if "source" in x] != [_canon(x) for x in tables[1] if "source" in x]:
        return None
    local: list[dict[str, str]] = []
    for pk in tables:
        names = [x.get("name") for x in pk if "source" not in x]
        if any(type(n) is not str for n in names) or len(set(names)) != len(names):
            return None
        local.append({x["name"]: _canon(x) for x in pk if "source" not in x})
    changed = sorted(n for n in set(local[0]) | set(local[1]) if local[0].get(n) != local[1].get(n))
    return None if any(n not in INDEX.by_name for n in changed) else changed


def oracle_root_scope(old: dict, new: dict) -> list[str] | None:
    """Independent model: undo the member and path-dependency edits on the head; it must equal the base."""
    old_ws, new_ws = old.get("workspace", {}), new.get("workspace", {})
    if type(old_ws) is not dict or type(new_ws) is not dict:
        return None
    om, nm = old_ws.get("members", []), new_ws.get("members", [])
    if type(om) is not list or type(nm) is not list or any(type(m) is not str for m in om + nm):
        return None
    if not set(om) <= set(nm):
        return None
    dir_to_name = {info.manifest_dir: name for name, info in INDEX.by_name.items()}
    touched: set[str] = set()
    for added in set(nm) - set(om):
        if _oracle_norm(added) not in dir_to_name:
            return None
        touched.add(dir_to_name[_oracle_norm(added)])
    od, nd = old_ws.get("dependencies", {}), new_ws.get("dependencies", {})
    if type(od) is not dict or type(nd) is not dict:
        return None
    undone_deps = dict(nd)
    for key in set(od) | set(nd):
        if _canon(od.get(key)) == _canon(nd.get(key)) and (key in od) == (key in nd):
            continue
        for spec in (od.get(key), nd.get(key)):
            if spec is None:
                continue
            if type(spec) is not dict or type(spec.get("path")) is not str or "git" in spec or "registry" in spec:
                return None
            name = dir_to_name.get(_oracle_norm(spec["path"]))
            if name is None or spec.get("package", key) != name:
                return None
            touched.add(name)
        if key in od:
            undone_deps[key] = od[key]
        else:
            undone_deps.pop(key, None)
    # Put the base's members and changed path dependencies back into the head.
    undone = copy.deepcopy(new)
    ws = dict(new_ws)
    for key, base_value in (("members", om), ("dependencies", undone_deps)):
        if key in old_ws:
            ws[key] = base_value if key == "members" else {**base_value}
        elif base_value:
            ws[key] = base_value
        else:
            ws.pop(key, None)
    undone["workspace"] = ws
    base = copy.deepcopy(old)
    base["workspace"] = dict(old_ws)
    for doc in (undone, base):
        if not doc["workspace"]:
            del doc["workspace"]
    return sorted(touched) if _canon(undone) == _canon(base) else None


def oracle_manifest_scope(path: str, base: str | None, head: str | None) -> list[str] | None:
    if base is None or head is None:
        return None
    try:
        old, new = tomllib.loads(base), tomllib.loads(head)
    except tomllib.TOMLDecodeError:
        return None
    return oracle_lock_scope(old, new) if path == "Cargo.lock" else oracle_root_scope(old, new)


class ManifestScopeFuzzTests(unittest.TestCase):
    """Corpus replay and seeded mutation fuzzing of ``workspace_manifest_scope`` against an independent oracle."""

    def seeds(self) -> list[dict[str, str]]:
        return [json.loads(p.read_text(encoding="utf-8")) for p in sorted(MANIFEST_CORPUS.iterdir())]

    def check(self, path: str, base: str | None, head: str | None, label: str) -> None:
        self.assertEqual(
            workspace_manifest_scope(path, base, head, INDEX), oracle_manifest_scope(path, base, head), label
        )

    def test_corpus_matches_the_oracle(self) -> None:
        seeds = sorted(MANIFEST_CORPUS.iterdir())
        self.assertGreaterEqual(len(seeds), 15)
        for seed in seeds:
            with self.subTest(seed=seed.name):
                self.assertIn(seed.name.split("__")[0], ("lock", "root"))
                case = json.loads(seed.read_text(encoding="utf-8"))
                self.check(case["path"], case["base"], case["head"], seed.name)

    def test_corpus_has_scoped_and_full_cases(self) -> None:
        got = {
            p.stem: workspace_manifest_scope(c["path"], c["base"], c["head"], INDEX)
            for p in MANIFEST_CORPUS.iterdir()
            for c in [json.loads(p.read_text(encoding="utf-8"))]
        }
        self.assertEqual(got["lock__member_edge"], ["bookclerkd"])
        self.assertEqual(got["lock__unchanged"], [])
        self.assertEqual(got["root__new_member"], ["bookclerk-naming"])
        self.assertEqual(got["root__path_features"], ["bookclerk-config"])
        for name in (
            "lock__registry_bump", "lock__registry_added", "lock__format", "lock__unknown_path_package",
            "lock__duplicate_member", "lock__package_not_a_list", "root__registry_dependency", "root__profile",
            "root__removed_member", "root__patch", "root__renamed_path_dependency", "root__git_dependency",
        ):  # fmt: skip
            self.assertIsNone(got[name], name)

    LINES = [
        "", "[workspace]", "[[package]]", 'name = "bookclerkd"', 'name = "bookclerk-naming"', 'name = "serde"',
        'source = "registry+x"', 'version = "9"', "version = 4", 'members = ["crates/bookclerkd"]',
        'members = ["crates/bookclerk-naming", 3]', 'bookclerk-naming = { path = "crates/bookclerk-naming" }',
        'serde = { path = "crates/bookclerkd", package = "bookclerkd" }', "package = 3", "[profile.dev]",
        "[workspace.dependencies]", 'dependencies = [ "bookclerkd" ]', "x = { git = 'g', path = 'crates/bookclerkd' }",
    ]  # fmt: skip

    def mutate_lines(self, rng: random.Random, text: str) -> str:
        lines = text.split("\n")
        for _ in range(rng.randint(1, 3)):
            i = rng.randrange(len(lines) + 1)
            op = rng.random()
            if op < 0.4:
                lines.insert(i, rng.choice(self.LINES))
            elif op < 0.7 and lines:
                del lines[min(i, len(lines) - 1)]
            elif lines:
                j = rng.randrange(len(lines))
                lines.insert(i, lines[j])
        return "\n".join(lines)

    def mutate_bytes(self, rng: random.Random, text: str) -> str:
        data = bytearray(text.encode("utf-8"))
        for _ in range(rng.randint(1, 4)):
            pos = rng.randint(0, len(data))
            op = rng.random()
            if op < 0.4:
                data[pos:pos] = bytes([rng.choice(b'[]{}"=,.\n 0aA\xff')])
            elif op < 0.7 and data:
                del data[min(pos, len(data) - 1)]
            elif data:
                data[min(pos, len(data) - 1)] = rng.randrange(256)
        return data.decode("utf-8", errors="replace")

    def run_mutations(self, rng: random.Random, mutate) -> None:
        seeds = self.seeds()
        for i in range(2000):
            case = rng.choice(seeds)
            path, base, head = case["path"], case["base"], case["head"]
            if rng.random() < 0.15:
                path = "Cargo.toml" if path == "Cargo.lock" else "Cargo.lock"
            if rng.random() < 0.3:
                base = mutate(rng, base)
            else:
                head = mutate(rng, head)
            self.check(path, base, head, f"iteration {i}: {path} {base!r} -> {head!r}")

    def test_line_mutations(self) -> None:
        self.run_mutations(random.Random(20261216), self.mutate_lines)

    def test_byte_mutations(self) -> None:
        self.run_mutations(random.Random(1920), self.mutate_bytes)


if __name__ == "__main__":
    unittest.main()
