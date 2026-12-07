// Test runner configuration (`npm test`). Two projects:
//
// - `workers` runs the Worker's tests inside the Workers runtime through
//   the Workers Vitest integration, with the Worker's compatibility date and
//   real D1 databases (test-support/d1.ts) carrying the dashboard migrations.
// - `node` runs the tests that need the host itself: the summary and
//   Triage now fuzz tests check every input against a Python oracle in a
//   subprocess.

import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";

import { cloudflareTest, readD1Migrations } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

import { TEST_DB_POOL_SIZE } from "./test-support/d1-pool.ts";

/** wrangler.toml's compatibility_date, so tests run on the deployed runtime's behavior. */
const COMPATIBILITY_DATE = /^compatibility_date = "([0-9-]+)"$/m.exec(
  readFileSync(new URL("wrangler.toml", import.meta.url), "utf8"),
)?.[1];
if (COMPATIBILITY_DATE === undefined) throw new Error("wrangler.toml has no compatibility_date");

/** Tests that run outside the Workers runtime. */
const NODE_TESTS = ["summary.fuzz.test.ts", "tar-reader.fuzz.test.ts", "triage-now.fuzz.test.ts"];

/**
 * Tests that read the Worker's source text. The nightly mutation run sets
 * MUTATION_TESTING=1 to leave them out: Stryker rewrites the sources in
 * place while it runs, so they would fail on its instrumented code, and a
 * mutant never shows in the text, because Stryker switches mutants on at run
 * time. Every other run, CI's included, keeps them.
 */
const SOURCE_TESTS = process.env.MUTATION_TESTING === "1" ? ["cache-control-source.test.ts"] : [];

export default defineConfig({
  test: {
    // node:test had no per-test timeout; the fuzz tests and coverage runs
    // take longer than Vitest's 5 s default.
    testTimeout: 120_000,
    // The Workers runtime's DecompressionStream also reports a corrupt gzip
    // stream as an unhandled rejection of its own, even when the reader's
    // rejection is caught (sealed-index.ts catches it and calls the archive
    // unreadable). sealed-index.fuzz.test.ts feeds corrupt streams on purpose,
    // so exactly those two runtime messages are not failures; anything else is.
    onUnhandledError(error) {
      const text = `${error.name}: ${error.message}`;
      return !(
        text === "TypeError: Decompression failed." ||
        text === "TypeError: Called close() on a decompression stream with incomplete data"
      );
    },
    // `npm run coverage`: V8 coverage from both projects, merged.
    coverage: {
      provider: "v8",
      include: ["*.ts", "dashboard/*.ts"],
      exclude: ["*.test.ts", "vitest.config.ts"],
      reporter: ["text-summary", "lcov"],
    },
    projects: [
      {
        plugins: [
          cloudflareTest(async () => ({
            miniflare: {
              compatibilityDate: COMPATIBILITY_DATE,
              // Test files use node:assert and node:crypto; the Worker itself does not.
              // global_fetch_strictly_public is wrangler.toml's; the OAuth
              // library refuses client metadata documents without it.
              compatibilityFlags: ["nodejs_compat", "global_fetch_strictly_public"],
              d1Databases: Array.from({ length: TEST_DB_POOL_SIZE }, (_, i) => `TEST_DB_${i}`),
              // The MCP tests' OAuth store (mcp.test.ts).
              kvNamespaces: ["TEST_OAUTH_KV"],
              bindings: {
                TEST_MIGRATIONS: await readD1Migrations(
                  fileURLToPath(new URL("migrations", import.meta.url)),
                ),
              },
            },
          })),
        ],
        test: {
          name: "workers",
          include: ["*.test.ts"],
          exclude: [...NODE_TESTS, ...SOURCE_TESTS],
          setupFiles: ["test-support/workers-setup.ts"],
          // Vitest empties CSS imports it does not process; cache-control.test.ts
          // hashes the dashboard's styles, so it must see them as they are.
          css: { include: [/\/public\/static\/assets\/[^/]*\.css(?:\?|$)/] },
        },
      },
      {
        test: { name: "node", include: NODE_TESTS, environment: "node" },
      },
    ],
  },
});
