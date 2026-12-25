#!/usr/bin/env node
/**
 * `bookclerk-plugin` — check / fmt / types / package / smoke CLI for the TypeScript SDK.
 *
 * Invoked as `npx bookclerk-plugin <command>` or via the package `bin` entry.
 * Commands mirror the Rust / Python author tools so plugin trees stay
 * cross-language consistent.
 *
 * Usage:
 * ```
 * bookclerk-plugin check [dir]
 * bookclerk-plugin fmt [--check] [plugin.toml]
 * bookclerk-plugin types [dir] [--out <file>]
 * bookclerk-plugin sync-embed [dir]
 * bookclerk-plugin package --out <dir> [plugin-dir]
 * bookclerk-plugin smoke [dir]
 * ```
 */

import fs from "node:fs";
import path from "node:path";
import { checkPlugin, syncEmbed } from "./tools/check.js";
import { formatManifest } from "./tools/format.js";
import { licenseFiles, packagePlugin } from "./tools/package.js";
import { readManifestText } from "./tools/toml-exact.js";
import { generateTypes } from "./tools/types.js";
import { validateManifest } from "./tools/validate.js";
import { runSmoke } from "./sparse-workerd/smoke.js";

function usage(): void {
  console.error(`bookclerk-plugin — Bookclerk plugin authoring helpers

Usage:
  bookclerk-plugin check [dir]
  bookclerk-plugin fmt [--check] [plugin.toml]
  bookclerk-plugin types [dir] [--out <file>]
  bookclerk-plugin sync-embed [dir]
  bookclerk-plugin package --out <dir> [plugin-dir]
  bookclerk-plugin smoke [dir]
`);
}

/**
 * Parses argv and runs the requested authoring subcommand.
 *
 * @param argv - Full process argv including node and script path.
 * @returns Process exit code (0 success, 1 failure, 2 usage).
 *
 * @example
 * ```ts
 * // Equivalent to: bookclerk-plugin check ./my-plugin
 * await main(["node", "bookclerk-plugin", "check", "./my-plugin"]);
 * ```
 */
async function main(argv: string[]): Promise<number> {
  const args = argv.slice(2);
  if (args.length === 0 || args[0] === "-h" || args[0] === "--help") {
    usage();
    return args.length === 0 ? 2 : 0;
  }
  const cmd = args[0]!;
  try {
    switch (cmd) {
      case "check": {
        const dir = path.resolve(args[1] ?? ".");
        console.log(checkPlugin(dir));
        return 0;
      }
      case "fmt": {
        let checkOnly = false;
        let file = "plugin.toml";
        for (const a of args.slice(1)) {
          if (a === "--check") checkOnly = true;
          else if (!a.startsWith("-")) file = a;
          else throw new Error(`unknown fmt flag: ${a}`);
        }
        const text = fs.readFileSync(file, "utf8");
        // The exact read keeps 64-bit integers, `1` apart from `1.0` and a
        // date-time's nanoseconds, which the host writes back as it read them.
        const { view, exact } = readManifestText(text);
        validateManifest(view);
        const formatted = formatManifest(exact, { integersAsBigInt: true });
        if (checkOnly) {
          const norm = (s: string) =>
            s.replace(/\r\n/g, "\n").endsWith("\n")
              ? s.replace(/\r\n/g, "\n")
              : s.replace(/\r\n/g, "\n") + "\n";
          if (norm(text) === norm(formatted)) {
            console.log(`ok ${file}`);
            return 0;
          }
          console.error(`would reformat ${file}`);
          return 1;
        }
        fs.writeFileSync(file, formatted);
        console.log(`wrote ${file}`);
        return 0;
      }
      case "types": {
        let out: string | undefined;
        let dir = ".";
        for (let i = 1; i < args.length; i++) {
          if (args[i] === "--out") {
            out = args[++i];
          } else if (!args[i]!.startsWith("-")) {
            dir = args[i]!;
          } else {
            throw new Error(`unknown types flag: ${args[i]}`);
          }
        }
        console.log(generateTypes(path.resolve(dir), out ? path.resolve(out) : undefined));
        return 0;
      }
      case "sync-embed": {
        const dir = path.resolve(args[1] ?? ".");
        console.log(syncEmbed(dir));
        return 0;
      }
      case "package": {
        let out: string | undefined;
        let dir = ".";
        for (let i = 1; i < args.length; i++) {
          if (args[i] === "--out") {
            out = args[++i];
          } else if (!args[i]!.startsWith("-")) {
            dir = args[i]!;
          } else {
            throw new Error(`unknown package flag: ${args[i]}`);
          }
        }
        if (!out) throw new Error("package requires --out <dir>");
        const archive = packagePlugin(path.resolve(dir), path.resolve(out));
        console.log(`packed ${archive}`);
        if (licenseFiles(path.resolve(dir)).length === 0) {
          console.error(
            "note: the plugin has no LICENSE file; add one, and THIRD-PARTY-NOTICES.txt when " +
              "it bundles other software, before you publish the archive",
          );
        }
        return 0;
      }
      case "smoke": {
        const dir = path.resolve(args[1] ?? ".");
        console.log(await runSmoke(dir));
        return 0;
      }
      default:
        console.error(`unknown command: ${cmd}`);
        usage();
        return 2;
    }
  } catch (err) {
    console.error(`${cmd} failed: ${err instanceof Error ? err.message : err}`);
    return 1;
  }
}

main(process.argv).then((code) => {
  process.exitCode = code;
});
