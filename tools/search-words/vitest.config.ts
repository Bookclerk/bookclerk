// Test runner configuration (`npm test`): every test runs inside the Workers
// runtime through the Workers Vitest integration, with the Worker's
// compatibility date, so Web Crypto and URL parsing behave as deployed,
// and with wrangler.toml's bindings. The model is the tiny one `npm run build`
// writes, handed to the tests as TINY.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { URL } from "node:url";

import { cloudflareTest } from "@cloudflare/vitest-plugin";
import { defineConfig } from "vitest/config";

/** wrangler.toml's compatibility_date, so tests run on the deployed runtime's behavior. */
const COMPATIBILITY_DATE = /^compatibility_date = "([0-9-]+)"$/m.exec(
  readFileSync(new URL("wrangler.toml", import.meta.url), "utf8"),
)?.[1];
if (COMPATIBILITY_DATE === undefined) throw new Error("wrangler.toml has no compatibility_date");

/**
 * A file `npm run build` wrote.
 *
 * @param name - Its path in build/.
 * @returns Its bytes.
 */
const built = (name: string): Buffer => readFileSync(new URL(`build/${name}`, import.meta.url));

/** The tiny model's files, in Base64 by name. */
const TINY = Object.fromEntries(
  ["model.json", "tokenizer.spm.fb", "core.onnx", "base.rows"].map((name) => [
    name,
    built(`tiny/${name}`).toString("base64"),
  ]),
);

/** The models the embedder plugin offers, which the pinned one must be among. */
const OFFERS = JSON.parse(
  readFileSync(
    new URL("../../crates/bookclerk-plugins/platform/ai-embedder/models.json", import.meta.url),
    "utf8",
  ),
);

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
            wrangler: { configPath: "./wrangler.toml" },
            miniflare: {
              compatibilityDate: COMPATIBILITY_DATE,
              // Test files use node:assert; the Worker itself does not.
              compatibilityFlags: ["nodejs_compat"],
              bindings: {
                TINY,
                TINY_SHA256: createHash("sha256").update(built("tiny/model.json")).digest("hex"),
                EXPECTED: JSON.parse(built("expected.json").toString()),
                OFFERS,
              },
            },
          }),
        ],
        test: { name: "workers", include: ["*.test.ts"] },
      },
    ],
  },
});
