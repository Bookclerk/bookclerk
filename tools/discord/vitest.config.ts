// Test runner configuration (`npm test`): every test runs inside the Workers
// runtime through the Workers Vitest integration, with the Worker's
// compatibility date and wrangler.toml's bindings.

import { readdirSync, readFileSync } from "node:fs";
import { URL } from "node:url";

import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

/** wrangler.toml's compatibility_date, so tests run on the deployed runtime's behavior. */
const COMPATIBILITY_DATE = /^compatibility_date = "([0-9-]+)"$/m.exec(
  readFileSync(new URL("wrangler.toml", import.meta.url), "utf8"),
)?.[1];
if (COMPATIBILITY_DATE === undefined) throw new Error("wrangler.toml has no compatibility_date");

/** The routing database's migrations, which the tests apply to a fresh database. */
const MIGRATIONS = new URL("migrations/", import.meta.url);

/** The migrations in order, as one text. */
const ROUTING_SCHEMA = readdirSync(MIGRATIONS)
  .toSorted()
  .map((name) => readFileSync(new URL(name, MIGRATIONS), "utf8"))
  .join("\n");

export default defineConfig({
  test: {
    // The fuzz tests and coverage runs take longer than Vitest's 5 s default.
    testTimeout: 120_000,
    coverage: {
      provider: "v8",
      include: ["*.ts", "scripts/*.ts"],
      exclude: ["*.test.ts", "vitest.config.ts"],
      reporter: ["text-summary", "lcov"],
    },
    projects: [
      {
        plugins: [
          cloudflareTest({
            wrangler: { configPath: "./wrangler.toml" },
            miniflare: {
              compatibilityDate: COMPATIBILITY_DATE,
              // Test files use node:assert; the Worker itself does not.
              compatibilityFlags: ["nodejs_compat"],
              bindings: {
                ROUTING_SCHEMA,
                DISCORD_BOT_ID: "123456789012345678",
                DISCORD_BOT_TOKEN: "test-bot-token",
              },
            },
          }),
        ],
        test: { name: "workers", include: ["*.test.ts"] },
      },
    ],
  },
});
