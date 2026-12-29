// Test runner configuration (`npm test`). Three projects:
//
// - `workers` runs the Worker's tests inside the Workers runtime through
//   the Workers Vitest integration, with the Worker's compatibility date and
//   real D1 databases (test-support/d1.ts) carrying the demo migrations.
// - `node` runs the tests of what the browser runs: the pages' scripts and
//   static files, which need node:vm and the files themselves.
// - `browser` opens the launch page in Chrome, driven from Node.js.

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
const NODE_TESTS = ["test/pages.test.ts", "test/live-page.test.ts", "test/launch-page.test.ts"];

/** Tests that start Chrome. */
const BROWSER_TESTS = ["test/launch-browser.test.ts"];

export default defineConfig({
  test: {
    // node:test had no per-test timeout; the fuzz tests and coverage runs
    // take longer than Vitest's 5 s default.
    testTimeout: 120_000,
    // The browser tests start Chrome in a hook while every Workers test
    // starts its own runtime, which can take a busy CI runner longer than
    // Vitest's 10 s default. Playwright's own 30 s launch limit then reports
    // a Chrome that hangs, with its log.
    hookTimeout: 120_000,
    // `npm run coverage`: V8 coverage from both projects, merged.
    coverage: {
      provider: "v8",
      include: ["src/**/*.ts"],
      reporter: ["text-summary", "lcov"],
    },
    projects: [
      {
        plugins: [
          cloudflareTest(async () => ({
            miniflare: {
              compatibilityDate: COMPATIBILITY_DATE,
              // Test files use node:assert; the Worker itself does not.
              compatibilityFlags: ["nodejs_compat"],
              d1Databases: Array.from({ length: TEST_DB_POOL_SIZE }, (_, i) => `TEST_DB_${i}`),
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
          include: ["test/*.test.ts"],
          exclude: [...NODE_TESTS, ...BROWSER_TESTS],
          setupFiles: ["test-support/workers-setup.ts"],
        },
      },
      {
        test: { name: "node", include: NODE_TESTS, environment: "node" },
      },
      // Mutation runs (mutation-workers.yml) would start Chrome per mutant,
      // for page text the other tests already check.
      ...(process.env.MUTATION_TESTING === "1"
        ? []
        : [{ test: { name: "browser", include: BROWSER_TESTS, environment: "node" as const } }]),
    ],
  },
});
