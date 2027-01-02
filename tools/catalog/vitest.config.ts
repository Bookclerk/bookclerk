// Test runner configuration (`npm test`). Two projects:
//
// - `workers` runs the Worker's tests inside the Workers runtime through the
//   Workers Vitest integration, with the Worker's compatibility date.
// - `node` runs the tests that need the host: the inflate fuzz test checks
//   every stream against node:zlib, the hub notices run on node:sqlite, and
//   the Wikidata pack and podcast job tests run scripts.

import { readFileSync } from "node:fs";
import { URL } from "node:url";

import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

/** wrangler.toml's compatibility_date, so tests run on the deployed runtime's behavior. */
const COMPATIBILITY_DATE = /^compatibility_date = "([0-9-]+)"$/m.exec(
  readFileSync(new URL("wrangler.toml", import.meta.url), "utf8"),
)?.[1];
if (COMPATIBILITY_DATE === undefined) throw new Error("wrangler.toml has no compatibility_date");

/** The intake database's schema, which the tests apply to a fresh database. */
const INTAKE_SCHEMA = [
  "0001_intake.sql",
  "0002_fold.sql",
  "0003_marks.sql",
  "0004_claims.sql",
  "0005_apple.sql",
  "0006_capacity.sql",
]
  .map((name) => readFileSync(new URL(`migrations/${name}`, import.meta.url), "utf8"))
  .join("\n");

/** wrangler.toml's `crons` line, so a test can hold the Worker's cron names to it. */
const CRONS = /^crons = (\[.*\])$/m.exec(
  readFileSync(new URL("wrangler.toml", import.meta.url), "utf8"),
)?.[1];
if (CRONS === undefined) throw new Error("wrangler.toml has no crons");

/** Tests that run outside the Workers runtime. */
const NODE_TESTS = [
  "field-pack.test.ts",
  "cover-pack.test.ts",
  "edition-order.test.ts",
  "plot-pack.test.ts",
  "genre-data.test.ts",
  "unified-search.test.ts",
  "routed-pack.test.ts",
  "title-pack.test.ts",
  "episode-search.test.ts",
  "inflate.fuzz.test.ts",
  "podcast-job.test.ts",
  "podcast-notices.test.ts",
  "wikidata-pack.test.ts",
];

export default defineConfig({
  test: {
    // The fuzz tests and coverage runs take longer than Vitest's 5 s default.
    testTimeout: 120_000,
    coverage: {
      provider: "v8",
      include: ["*.ts"],
      exclude: ["*.test.ts", "vitest.config.ts"],
      reporter: ["text-summary", "lcov"],
    },
    projects: [
      {
        plugins: [
          cloudflareTest({
            miniflare: {
              compatibilityDate: COMPATIBILITY_DATE,
              // Test files use node:assert; the Worker itself does not.
              compatibilityFlags: ["nodejs_compat"],
              d1Databases: ["INTAKE"],
              bindings: { INTAKE_SCHEMA, CRONS },
            },
          }),
        ],
        test: { name: "workers", include: ["*.test.ts"], exclude: NODE_TESTS },
      },
      {
        test: { name: "node", include: NODE_TESTS, environment: "node" },
      },
    ],
  },
});
