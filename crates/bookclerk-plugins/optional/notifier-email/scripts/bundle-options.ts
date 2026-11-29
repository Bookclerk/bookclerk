/**
 * The esbuild options the guest is bundled with, shared by `build.ts` and
 * the render test (which bundles the renderer the same way to run it).
 *
 * The `workerd` export condition picks React Email's and React DOM's edge
 * builds. Prettier, which React Email loads only for `pretty` output, is
 * left out; the guest never asks for it.
 *
 * @module
 */

import { fileURLToPath } from "node:url";

import type { BuildOptions } from "esbuild";

/** Options for every bundle of the guest's code. */
export const BUNDLE_OPTIONS = {
  // Resolve aliases and packages from the guest's directory, wherever the
  // build is started from.
  absWorkingDir: fileURLToPath(new URL("..", import.meta.url)),
  bundle: true,
  // `@bookclerk/email` is a linked source package: resolve its imports
  // (React, React Email) from this guest's `node_modules`.
  preserveSymlinks: true,
  format: "esm",
  platform: "neutral",
  target: "es2022",
  conditions: ["workerd", "worker", "import"],
  mainFields: ["module", "main"],
  jsx: "automatic",
  define: { "process.env.NODE_ENV": '"production"' },
  alias: { "react-dom/server": "react-dom/server.edge" },
  external: [
    "@bookclerk/plugin-sdk",
    "@bookclerk/plugin-sdk/*",
    "cloudflare:*",
    "prettier",
    "prettier/*",
  ],
  charset: "utf8",
  logLevel: "warning",
} satisfies BuildOptions;
