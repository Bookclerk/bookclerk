#!/usr/bin/env python3
"""Tests for scripts/check-db-plugin-isolation.py."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check-db-plugin-isolation.py"


def _load_isolation_module():
    spec = importlib.util.spec_from_file_location("check_db_plugin_isolation", SCRIPT)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class DbPluginIsolationTests(unittest.TestCase):
    def test_script_passes_on_tree(self) -> None:
        proc = subprocess.run(
            [sys.executable, str(SCRIPT)],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr or proc.stdout)

    def test_store_free_packages_take_no_store_side_dependency(self) -> None:
        mod = _load_isolation_module()
        packages = [
            {
                "name": "bookclerk-db-guest",
                "dependencies": [
                    {"name": "bookclerk-library-schema", "kind": "dev"},
                    {"name": "bookclerk-library", "kind": "dev"},
                ],
            },
            {
                "name": "bookclerk-db-testkit-store",
                "dependencies": [{"name": "bookclerk-library", "kind": None}],
            },
        ]
        hits = mod.store_side_hits(packages)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("bookclerk-db-guest: dev dependency on bookclerk-library", hits[0])

    def test_shipped_roots_never_reach_a_test_database_crate(self) -> None:
        mod = _load_isolation_module()
        tree = (
            "bookclerkd v0.1.0 (/w/crates/bookclerkd)\n"
            "bookclerk-config v0.1.0 (/w/crates/bookclerk-config)\n"
            "bookclerk-plugin-database-sqlite v0.1.0 (/w/crates/sqlite)\n"
            "bookclerk-db-testkit-store-extra v0.1.0 (/w/x)\n"
        )
        self.assertEqual(
            mod.shipped_tree_hits("bookclerkd", tree),
            ["bookclerkd: normal/build graph reaches bookclerk-plugin-database-sqlite"],
        )
        self.assertEqual(mod.shipped_tree_hits("bookclerk-jail", "bookclerk-jail v0.1.0\n"), [])

    def test_library_production_forbids_physical_engine_and_host_sql(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("LIBRARY_PHYSICAL_ENGINE", text)
        self.assertIn("LIBRARY_BACKEND_IDENT", text)
        self.assertNotIn("LIBRARY_BACKEND_ALLOW", text)
        self.assertNotIn("host_sql.rs", text)
        src = ROOT / "crates" / "bookclerk-library" / "src"
        self.assertFalse(
            (src / "host_sql.rs").exists(),
            "canonical SeaORM transport must not live in bookclerk-library",
        )

    def test_unprefixed_bookkeeping_matches_case_variants(self) -> None:
        mod = _load_isolation_module()
        patterns = mod.FORBIDDEN_UNPREFIXED_BOOKKEEPING
        self.assertTrue(
            any(rx.search('CREATE TABLE SCHEMA_MIGRATIONS (id INT)') for rx in patterns),
            "uppercase SCHEMA_MIGRATIONS must match",
        )
        self.assertTrue(
            any(rx.search('let t = "Plugin_Migrations";') for rx in patterns),
            "mixed-case plugin_migrations must match",
        )
        self.assertIsNone(
            patterns[0].search("caps.schema_migrations = true"),
            "DbCapabilities field assign must stay excluded",
        )
        self.assertIsNone(
            patterns[0].search("bookclerk_schema_migrations"),
            "prefixed bookkeeping must not match",
        )

    def test_store_transactions_stay_in_store_modules(self) -> None:
        mod = _load_isolation_module()
        call = "store.run_store_transaction(&op, |txn| Box::pin(async move { Ok(()) }))"
        self.assertEqual(
            mod.check_store_transactions("crates/bookclerk-library/src/store/jobs.rs", call), []
        )
        hits = mod.check_store_transactions("crates/bookclerkd/src/routes.rs", call)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("store modules", hits[0])
        definition = "pub async fn run_store_transaction<T>(&self) {}"
        self.assertEqual(
            mod.check_store_transactions("crates/bookclerk-library/src/store_txn.rs", definition),
            [],
        )
        # A non-generic definition is not a call either, wherever it sits.
        plain = "fn run_store_transaction(&self) {}"
        self.assertEqual(mod.check_store_transactions("crates/bookclerkd/src/x.rs", plain), [])
        # A turbofish call is still a call.
        turbofish = (
            "store.run_store_transaction::<Vec<u8>, _>(&op, |txn| Box::pin(async move "
            "{ let t = Utc::now(); Ok(()) }))"
        )
        hits = mod.check_store_transactions("crates/bookclerkd/src/routes.rs", turbofish)
        self.assertEqual(len(hits), 2, hits)
        self.assertIn("store modules", hits[0])
        self.assertIn("clock", hits[1])
        # The name inside a string is not a call.
        quoted = 'let example = "run_store_transaction(&op, body)";'
        self.assertEqual(mod.check_store_transactions("crates/bookclerkd/src/x.rs", quoted), [])

    def test_out_of_line_test_modules_keep_the_next_item(self) -> None:
        mod = _load_isolation_module()
        src = "#[cfg(test)]\nmod tests;\nfn live() { run_store_transaction(&op, b) }\n"
        stripped = mod.strip_cfg_test_regions(src)
        self.assertIn("fn live()", stripped)
        self.assertNotIn("mod tests", stripped)
        inline = "#[cfg(test)]\nmod tests { fn t() {} }\nfn live() {}\n"
        stripped = mod.strip_cfg_test_regions(inline)
        self.assertNotIn("fn t()", stripped)
        self.assertIn("fn live()", stripped)

    def test_test_helper_modules_are_not_production(self) -> None:
        mod = _load_isolation_module()
        for helper in (
            "crates/bookclerk-library/src/test_support.rs",
            "crates/bookclerk-library/src/test_support/postgres.rs",
            "crates/bookclerk-control-plane/src/test_support.rs",
        ):
            self.assertTrue(mod.is_test_helper(Path(helper)), helper)
        for production in (
            "crates/bookclerk-library/src/store_support/live.rs",
            "crates/bookclerk-control-plane/src/support.rs",
            # Named like a helper, but no crate root gates such a module.
            "crates/bookclerk-db-exec/src/test_support.rs",
        ):
            self.assertFalse(mod.is_test_helper(Path(production)), production)
        scanned = {p.relative_to(ROOT).as_posix() for p in mod.iter_library_sources()}
        self.assertIn("crates/bookclerk-control-plane/src/identity.rs", scanned)
        self.assertNotIn("crates/bookclerk-library/src/test_support/postgres.rs", scanned)
        gate = mod.TEST_HELPER_GATE
        self.assertTrue(gate.search('#[cfg(test)]\nmod test_support;'))
        self.assertTrue(gate.search('#[cfg(any(test, feature = "test-support"))]\npub mod test_support;'))
        self.assertFalse(gate.search("pub mod test_support;"))
        self.assertFalse(gate.search('#[cfg(feature = "other")]\npub mod test_support;'))

    def test_store_transaction_bodies_run_sql_only(self) -> None:
        mod = _load_isolation_module()
        rel = "crates/bookclerk-library/src/store/jobs.rs"
        for body, why in [
            ("let t = Utc::now();", "clock"),
            ("let id = Uuid::new_v4();", "random id"),
            ("tokio::time::sleep(d).await;", "waits"),
            ("client.fetch(req).await;", "network"),
            ("tokio::spawn(work);", "task"),
        ]:
            src = f"store.run_store_transaction(&op, |txn| Box::pin(async move {{ {body} Ok(()) }}))"
            hits = mod.check_store_transactions(rel, src)
            self.assertEqual(len(hits), 1, (body, hits))
            self.assertIn(why, hits[0])
        # The same call after the transaction returns is fine.
        after = (
            "store.run_store_transaction(&op, |txn| Box::pin(async move { Ok(()) }))"
            ".await?; let t = Utc::now();"
        )
        self.assertEqual(mod.check_store_transactions(rel, after), [])
        # A body passed by name cannot be checked, so it is refused.
        named = "store.run_store_transaction(&op, body).await?;"
        hits = mod.check_store_transactions(rel, named)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("inline", hits[0])
        # A typed inline closure's return-type comma does not split it.
        typed = (
            "store.run_store_transaction(&op, move |tx: &StoreTransaction| -> "
            "StoreTxnFuture<'_, ()> { Box::pin(async move { Ok(()) }) }).await?;"
        )
        self.assertEqual(mod.check_store_transactions(rel, typed), [])
        typed_clock = typed.replace("Ok(())", "let t = Utc::now(); Ok(())")
        hits = mod.check_store_transactions(rel, typed_clock)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("clock", hits[0])
        # Delimiters inside literals do not end the body early.
        literal = (
            'store.run_store_transaction(&op, |txn| Box::pin(async move { let l = ")))"; '
            "let c = ')'; let r = r#\")\"#; let t = Utc::now(); Ok(()) }))"
        )
        hits = mod.check_store_transactions(rel, literal)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("clock", hits[0])
        # Setup in another argument runs once, before the wrapper: only the
        # closure is scanned.
        setup = (
            "store.run_store_transaction(&StoreOperation::new(\"x\", &Uuid::new_v4().to_string())?, "
            "|txn| Box::pin(async move { Ok(()) })).await?;"
        )
        self.assertEqual(mod.check_store_transactions(rel, setup), [])
        # A pattern inside a literal is not an effect; the real call beside
        # it still is.
        marker = (
            'store.run_store_transaction(&op, |txn| Box::pin(async move { let m = "rand::"; '
            "Ok(()) }))"
        )
        self.assertEqual(mod.check_store_transactions(rel, marker), [])
        real = marker.replace("Ok(())", "let n = rand::random::<u64>(); Ok(())")
        hits = mod.check_store_transactions(rel, real)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("random", hits[0])
        # Through the full preprocessing: a `//` inside a literal starts no
        # comment, so the clock read after it is still seen, while a real
        # comment is still blanked.
        url = (
            'store.run_store_transaction(&op, |txn| Box::pin(async move {\n'
            '    let url = "https://example.invalid"; // Utc::now() in a comment\n'
            "    let now = Utc::now();\n"
            "    Ok(())\n"
            "}))"
        )
        stripped = mod.strip_comments(url)
        self.assertIn('"https://example.invalid"', stripped)
        hits = mod.check_store_transactions(rel, stripped)
        self.assertEqual(len(hits), 1, hits)
        self.assertIn("clock", hits[0])
        self.assertIn(":3:", hits[0])
        self.assertEqual(
            mod.check_store_transactions(rel, mod.strip_comments(marker)), []
        )


if __name__ == "__main__":
    unittest.main()
