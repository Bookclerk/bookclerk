#!/usr/bin/env node
/**
 * Bundle `dist/workerd.js` into the single-file isolate embeds
 * `embed/bookclerk_plugin.js` and `embed/bookclerk_plugin.min.js`.
 *
 * `bookclerk-workerd` injects the minified one into every plugin isolate as
 * `@bookclerk/plugin-sdk/workerd`, which `@bookclerk/plugin-sdk` re-exports:
 * V8 keeps the source of every module, so its size is memory in each plugin
 * process. The readable one is for plugin authors (the sparse workerd
 * configs and the SDK mirrors). The bundle is loaded by module name,
 * so it must be one self-contained ES module: the author runtime
 * (`plugin.ts`), the generated Cap'n Proto codecs (`generated-wire.ts`) the
 * adapter decodes `/invoke` bodies with, and the typed SQL helpers. Only
 * `cloudflare:workers` and `cloudflare:sockets` stay external.
 *
 * The readable output is committed; CI rebuilds it and fails on drift. The
 * Rust SDK crate and the Python SDK ship byte-identical mirrors of it, kept in
 * step by `scripts/gen-plugin-abi.py` / `scripts/sync-workerd-pin.py`. The
 * minified one is not committed, because any two changes to the SDK would
 * conflict in it. Release builds make it, and its first line names the SHA-256
 * of the readable one, so the build script of `bookclerk-workerd` embeds it
 * only when it is current, and the readable one otherwise.
 */
import { build } from "esbuild";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const pkg = JSON.parse(readFileSync(join(root, "../package.json"), "utf8"));

const banner = `/**
 * GENERATED FILE - do not edit. Bundled from \`src/workerd.ts\` by
 * \`scripts/build-embed.mjs\` (\`npm run build\` in packages/plugin-sdk).
 *
 * Workerd runtime for \`@bookclerk/plugin-sdk\` / \`@bookclerk/plugin-sdk/workerd\`
 * (${pkg.name}@${pkg.version}). \`bookclerk-workerd\` injects this module into every
 * plugin isolate under those names; authors import the package, never a
 * relative embed path. Native guests use Rust \`serve\` / \`PluginWorker\` instead.
 */`;

/** Options both builds share. */
const common = {
  entryPoints: [join(root, "../dist/workerd.js")],
  bundle: true,
  format: "esm",
  platform: "neutral",
  target: "es2022",
  // `node:*` only appears behind runtime feature checks that never fire in
  // workerd (`crypto.subtle` is always present there).
  external: ["cloudflare:workers", "cloudflare:sockets", "node:*"],
  legalComments: "none",
  sourcemap: false,
  logLevel: "warning",
};

await build({
  ...common,
  outfile: join(root, "../embed/bookclerk_plugin.js"),
  // Keep the bundle readable and byte-stable across machines.
  minify: false,
  charset: "utf8",
  banner: { js: banner },
});

const readable = createHash("sha256")
  .update(readFileSync(join(root, "../embed/bookclerk_plugin.js")))
  .digest("hex");

await build({
  ...common,
  outfile: join(root, "../embed/bookclerk_plugin.min.js"),
  minify: true,
  // Class and function names reach error messages and plugin logs.
  keepNames: true,
  // V8 stores a source with any character past Latin-1 at two bytes each.
  charset: "ascii",
  banner: {
    js: `/* GENERATED FILE - do not edit. Minified embed/bookclerk_plugin.js, sha256 ${readable} */`,
  },
});

console.log("bundled embed/bookclerk_plugin.js and embed/bookclerk_plugin.min.js");
