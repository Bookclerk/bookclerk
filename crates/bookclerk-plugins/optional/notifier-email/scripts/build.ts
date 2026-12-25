/**
 * Bundles the guest into `modules/index.js` with esbuild: the plugin's
 * sources, the `@bookclerk/email` library and React Email with React, so
 * nothing loads at run time but the SDK (which the host provides).
 *
 * The output is minified (about 460 KB, most of it React DOM's server
 * renderer) and deterministic, so CI can rebuild it and compare with the
 * committed file; bundled licences stay at its end. The shared options are
 * in `bundle-options.ts`. The packages in the bundle and their licences go
 * to `third-party-licenses.json`, for the notices in the plugin's archive.
 *
 * @module
 */

import { writeFileSync } from "node:fs";
import { join } from "node:path";

import { build } from "esbuild";

import { BUNDLE_OPTIONS } from "./bundle-options.ts";
import { bundledPackages } from "./licenses.ts";

const { metafile } = await build({
  ...BUNDLE_OPTIONS,
  entryPoints: ["src/index.ts"],
  outfile: "modules/index.js",
  minify: true,
  legalComments: "eof",
  metafile: true,
});

const root = BUNDLE_OPTIONS.absWorkingDir;
writeFileSync(
  join(root, "third-party-licenses.json"),
  `${JSON.stringify(bundledPackages(metafile, root), null, 2)}\n`,
);
