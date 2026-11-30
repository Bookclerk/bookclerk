/**
 * Bundles the guest into `modules/index.js` with esbuild: the plugin's
 * sources and the shared `@bookclerk/bucket-store` library, so nothing
 * loads at run time but the SDK (which the host provides).
 *
 * The output is deterministic and not minified, so CI can rebuild it and
 * compare with the committed file, and a reviewer can read it.
 *
 * @module
 */

import { fileURLToPath } from "node:url";

import { build } from "esbuild";

await build({
  // Resolve packages from the guest's directory, wherever the build is
  // started from.
  absWorkingDir: fileURLToPath(new URL("..", import.meta.url)),
  entryPoints: ["src/index.ts"],
  outfile: "modules/index.js",
  bundle: true,
  // `@bookclerk/bucket-store` is a linked source package: resolve its
  // imports (the SDK) from this guest's `node_modules`.
  preserveSymlinks: true,
  format: "esm",
  platform: "neutral",
  target: "es2022",
  external: ["@bookclerk/plugin-sdk", "@bookclerk/plugin-sdk/*", "cloudflare:*"],
  charset: "utf8",
  legalComments: "eof",
  logLevel: "warning",
});
