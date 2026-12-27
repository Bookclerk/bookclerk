/**
 * The npm packages a bundle contains, with their licences, for the notices
 * in the plugin's archive.
 *
 * `build.ts` writes the list to `third-party-licenses.json`, in the shape
 * the web app's build writes its own, and `cargo package-plugins` reads it.
 *
 * @module
 */

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import type { Metafile } from "esbuild";

/** One npm package whose code is in the bundle. */
export interface BundledPackage {
  /** Its npm name. */
  name: string;
  /** Its version. */
  version: string;
  /** Its SPDX licence expression, or `null` when it states none. */
  identifier: string | null;
  /** Its licence and notice files, one after the other; empty when it ships none. */
  text: string;
}

/** Scope of this repository's own packages, which need no notice. */
const OWN_SCOPE = "@bookclerk/";

/** The files of a package that hold its licence and notices. */
const LICENSE_FILE = /^(licen[cs]e|copying|notice)/i;

/**
 * The folder of the npm package an input file belongs to.
 *
 * @param input - The input's path, as esbuild's metafile spells it.
 * @returns The path up to and including the package's name, or `null` for a
 *   file outside `node_modules`.
 */
export function packageFolder(input: string): string | null {
  return /^(?:.*\/)?node_modules\/(?:@[^/]+\/)?[^/]+(?=\/)/.exec(input)?.[0] ?? null;
}

/**
 * Lists the third-party packages with code in a bundle, sorted by name and
 * version.
 *
 * @param metafile - What esbuild reports about the build.
 * @param root - The folder the metafile's paths are relative to.
 * @returns One entry per package and version.
 */
export function bundledPackages(metafile: Metafile, root: string): BundledPackage[] {
  const folders = new Set<string>();
  for (const output of Object.values(metafile.outputs)) {
    for (const [input, { bytesInOutput }] of Object.entries(output.inputs)) {
      const folder = bytesInOutput > 0 ? packageFolder(input) : null;
      if (folder !== null) folders.add(folder);
    }
  }
  const packages = new Map<string, BundledPackage>();
  for (const folder of folders) {
    const path = join(root, folder);
    const { name, version, license } = JSON.parse(
      readFileSync(join(path, "package.json"), "utf8"),
    ) as { name: string; version: string; license?: unknown };
    if (name.startsWith(OWN_SCOPE)) continue;
    const texts = readdirSync(path)
      .filter((file) => LICENSE_FILE.test(file))
      .sort()
      .map((file) => readFileSync(join(path, file), "utf8").replaceAll("\r\n", "\n").trim());
    packages.set(`${name}@${version}`, {
      name,
      version,
      identifier: typeof license === "string" ? license : null,
      text: texts.join("\n\n"),
    });
  }
  return [...packages.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, entry]) => entry);
}
