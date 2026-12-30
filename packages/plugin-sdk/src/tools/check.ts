/**
 * Plugin tree checks and optional SDK embed sync for workerd guests.
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { bindingWarnings, type SourceLanguage } from "./binding-scan.js";
import { packagedTheme } from "./theme.js";
import { readManifestText } from "./toml-exact.js";
import {
  assertPathInside,
  copyFileUnder,
  ensureDirUnder,
  refuseSymlinkExistingComponents,
  refuseSymlinkPath,
} from "../sparse-workerd/ensure.js";
import {
  declaresPython,
  moduleLoadKey,
  requiresEveryScope,
  applyAuthorCompatibilityDate,
  validateAuthorCompatibilityFlags,
  validateLogo,
  validateManifest,
  workerdModuleIsEmbedded,
  type Manifest,
} from "./validate.js";

/**
 * Optional vendor filename for offline archives (host normally injects the package).
 */
export const EMBED_BOOKCLERK_PLUGIN_JS = "bookclerk_plugin.js";

/**
 * Resolves the path to the packaged workerd embed script.
 *
 * @returns Absolute path to `embed/bookclerk_plugin.js` inside this package.
 */
export function sdkEmbedSrc(): string {
  return path.resolve(
    path.dirname(fileURLToPath(import.meta.url)),
    "../../embed/bookclerk_plugin.js",
  );
}

/**
 * Exported class name the launcher binds for each `entrypoints` wire name.
 *
 * Mirrors `ENTRYPOINT_CLASSES` in `plugin.ts` (kept local so the tools bundle
 * does not import the Workers runtime module).
 */
export const ENTRYPOINT_EXPORT_CLASSES: Readonly<Record<string, string>> = Object.freeze({
  storefront: "Storefront",
  storage: "Storage",
  databaseAdapter: "DatabaseAdapter",
  remoteLibrary: "RemoteLibrary",
  cli: "Cli",
  oidc: "Oidc",
  metadata: "Metadata",
  mediaDownload: "MediaDownload",
  metadataFiles: "MetadataFiles",
  notifier: "Notifier",
  ingress: "Ingress",
  provisioning: "Provisioning",
  ai: "Ai",
  observabilityDestination: "ObservabilityDestination",
});

/**
 * Checks a workerd main module against the v3 author model.
 *
 * Requires the `@bookclerk/plugin-sdk` import and a `BookclerkEntrypoint`
 * default export; rejects the removed `BookclerkPlugin` base; and requires an
 * exported class per manifest entrypoint (`export class Storage …`). Python
 * mains apply the same rules with `class Storage(` syntax.
 *
 * @param mainName - Main module filename (for messages).
 * @param src - Main module source text.
 * @param entrypoints - Manifest `entrypoints` wire names.
 * @param language - `js` or `python`.
 * @throws {Error} When the module does not follow the author model.
 */
export function checkMainModuleSource(
  mainName: string,
  src: string,
  entrypoints: readonly string[],
  language: "js" | "python",
): void {
  const base = "BookclerkEntrypoint";
  if (src.includes("BookclerkPlugin")) {
    throw new Error(
      `${mainName}: \`BookclerkPlugin\` was removed in api_version 3; extend ` +
        `\`${base}\` (default export with event()/job() triggers) and export ` +
        `named entrypoint classes (Storefront, Storage, RemoteLibrary, DatabaseAdapter, Cli, Oidc, Metadata, MediaDownload, MetadataFiles, Notifier, Ai)`,
    );
  }
  if (language === "js") {
    const usesPackage = src.includes("@bookclerk/plugin-sdk") || src.includes(base);
    if (!usesPackage) {
      throw new Error(
        `${mainName}: import ${base} from "@bookclerk/plugin-sdk/workerd" (or "@bookclerk/plugin-sdk")`,
      );
    }
  } else {
    const usesPackage = src.includes("bookclerk_plugin_sdk") || src.includes(base);
    if (!usesPackage) {
      throw new Error(`${mainName}: import ${base} from bookclerk_plugin_sdk.workerd`);
    }
  }
  // Any other `…Entrypoint` name (the SDK base or a named entrypoint base)
  // means the module builds on the SDK rather than on the runtime's class.
  if (
    src.includes("WorkerEntrypoint") &&
    !src.replaceAll("WorkerEntrypoint", "").includes("Entrypoint")
  ) {
    throw new Error(`${mainName}: subclass ${base}, not bare WorkerEntrypoint`);
  }
  for (const wire of entrypoints) {
    const cls = ENTRYPOINT_EXPORT_CLASSES[wire];
    if (!cls) continue;
    const word = `(?<![A-Za-z0-9_$])${cls}(?![A-Za-z0-9_$])`;
    const exported =
      language === "js"
        ? new RegExp(`export\\s+class\\s+${word}`).test(src) ||
          new RegExp(`export\\s*\\{[^}]*${word}[^}]*\\}`).test(src)
        : new RegExp(`^class[ \\t]+${cls}[ \\t]*\\(`, "m").test(src);
    if (!exported) {
      const hint =
        language === "js"
          ? `export class ${cls} extends ${cls}Entrypoint`
          : `class ${cls}(${cls}Entrypoint)`;
      throw new Error(`${mainName}: entrypoints = ["${wire}"] requires \`${hint}\``);
    }
  }
}

/**
 * Validates a plugin directory's `plugin.toml` and runtime assets.
 *
 * For workerd guests, also asserts the main module follows the v3 author
 * model (see {@link checkMainModuleSource}).
 *
 * @param pluginDir - Plugin root containing `plugin.toml`.
 * @returns Human-readable success summary (`ok id=… entrypoints=… runtime=…`).
 * @throws {Error} When the manifest or required assets are invalid / missing.
 *
 * @example
 * ```ts
 * console.log(checkPlugin("./my-plugin"));
 * // ok id=echo entrypoints=storefront runtime=workerd
 * ```
 */
export function checkPlugin(pluginDir: string): string {
  const root = path.resolve(pluginDir);
  const tomlPath = assertPathInside(root, "plugin.toml");
  const text = fs.readFileSync(tomlPath, "utf8");
  const m = readManifestText(text).view;
  validateManifest(m);
  if (requiresEveryScope(m)) {
    console.warn(
      "warning: plugin.toml says the plugin cannot run without any of its [events] and " +
        "[bindings] rows, so an Administrator can only accept them all or leave the plugin off. Mark only " +
        "the ones it cannot do without as `required`.",
    );
  }
  if (m.logo != null) {
    const logo = validateLogo(String(m.logo));
    if (logo.kind === "embedded") {
      const logoPath = assertPathInside(root, logo.value);
      if (!fs.existsSync(logoPath) || !fs.statSync(logoPath).isFile()) {
        throw new Error(`embedded logo missing: ${logoPath}`);
      }
    }
  }
  const runtime = m.runtime ?? "native";
  if (runtime === "workerd") {
    const workerd = m.workerd;
    if (!workerd) throw new Error("workerd config missing");
    const applied = applyAuthorCompatibilityDate(workerd.compatibility_date);
    if (applied.warning) console.warn(applied.warning);
    const modulesDir = assertPathInside(root, m.workerd?.modules_dir ?? "modules");
    if (!fs.existsSync(modulesDir) || !fs.statSync(modulesDir).isDirectory()) {
      throw new Error(`workerd modules_dir missing: ${modulesDir}`);
    }
    const main = assertPathInside(modulesDir, m.workerd!.main_module);
    if (!fs.existsSync(main)) {
      throw new Error(`workerd main_module missing: ${main}`);
    }
    const mainLower = m.workerd!.main_module.toLowerCase();
    const entrypoints = m.entrypoints ?? [];
    if (mainLower.endsWith(".js") || mainLower.endsWith(".mjs")) {
      const src = fs.readFileSync(main, "utf8");
      checkMainModuleSource(path.basename(main), src, entrypoints, "js");
    } else if (mainLower.endsWith(".py")) {
      const src = fs.readFileSync(main, "utf8");
      checkMainModuleSource(path.basename(main), src, entrypoints, "python");
    }
    enforceWorkerdLoadSet(m, modulesDir);
    for (const warning of bindingWarnings(m, authorSources(modulesDir))) console.warn(warning);
  } else if (runtime === "native") {
    const cmd = m.command!;
    const resolved = path.isAbsolute(cmd) ? path.resolve(cmd) : assertPathInside(root, cmd);
    if (!fs.existsSync(resolved) && fs.existsSync(assertPathInside(root, ".require-binary"))) {
      throw new Error(`native command not found: ${resolved}`);
    }
  } else if (runtime === "data") {
    packagedTheme(root, m);
  }
  return `ok id=${m.id} entrypoints=${(m.entrypoints ?? []).join(",")} runtime=${runtime}`;
}

/**
 * Requires `[[modules]]` rows to be files the walk embeds. Python flags follow
 * the manifest declaration. A `.py` file the walk finds but the manifest does
 * not declare fails even when both flags are set. An explicit `path` must be
 * in the load set; `name` is the source only when `path` is omitted.
 *
 * @param m - Parsed manifest.
 * @param modulesDir - Absolute modules directory.
 * @throws {Error} When a row is missing, a symlink is present, or flags disagree.
 */
function enforceWorkerdLoadSet(m: Manifest, modulesDir: string): void {
  const loadSet = collectAuthorModuleKeys(modulesDir);
  const modulesDirName = m.workerd?.modules_dir ?? "modules";
  for (const mod of m.modules ?? []) {
    // An explicit path is the file to embed. `name` is only the source when
    // `path` was omitted, so a typoed path cannot pass because `name` exists.
    const filePath = mod.path || mod.name;
    const key = moduleLoadKey(modulesDirName, filePath);
    const loaded = Boolean(key && loadSet.has(key));
    if (!loaded) {
      if (workerdModuleIsEmbedded(filePath)) {
        throw new Error(`plugin.toml: [[modules]] \`${filePath}\` is not in the workerd load set`);
      }
      throw new Error(`plugin.toml: [[modules]] \`${filePath}\` is not implemented yet`);
    }
  }
  const diskPython = [...loadSet].some((name) => name.toLowerCase().endsWith(".py"));
  if (m.workerd) {
    validateAuthorCompatibilityFlags(m.workerd.compatibility_flags ?? [], declaresPython(m));
    if (diskPython && !declaresPython(m)) {
      throw new Error("plugin.toml: undeclared Python file in the workerd modules tree");
    }
  }
}

/**
 * Reads the plugin's own JavaScript and Python modules.
 *
 * @param modulesDir - Absolute modules directory.
 * @returns The text of each module, with its language.
 */
function authorSources(modulesDir: string): Array<{ language: SourceLanguage; source: string }> {
  return [...collectAuthorModuleKeys(modulesDir)].sort().flatMap((key) => {
    const language = /\.m?js$/i.test(key) ? "js" : /\.py$/i.test(key) ? "python" : undefined;
    return language === undefined
      ? []
      : [{ language, source: fs.readFileSync(path.join(modulesDir, key), "utf8") }];
  });
}

function collectAuthorModuleKeys(modulesDir: string): Set<string> {
  const out = new Set<string>();
  const walk = (dir: string) => {
    for (const name of fs.readdirSync(dir)) {
      const abs = path.join(dir, name);
      const stat = fs.lstatSync(abs);
      if (stat.isSymbolicLink()) {
        throw new Error(`refusing symlink in workerd modules tree: ${abs}`);
      }
      if (stat.isDirectory()) {
        walk(abs);
        continue;
      }
      if (!stat.isFile() || !workerdModuleIsEmbedded(name)) continue;
      out.add(path.relative(modulesDir, abs).split(path.sep).join("/"));
    }
  };
  walk(modulesDir);
  return out;
}

/**
 * Optionally vendors the workerd embed under the plugin modules tree.
 *
 * Prefer `import { BookclerkEntrypoint } from "@bookclerk/plugin-sdk/workerd"` —
 * `bookclerk-workerd` injects that module at runtime. This helper remains for
 * offline / air-gapped archives.
 *
 * @param pluginDir - Workerd plugin root containing `plugin.toml`.
 * @returns Human-readable sync summary including the destination path.
 * @throws {Error} When the runtime is not workerd or the embed source is missing.
 *
 * @example
 * ```ts
 * console.log(syncEmbed("./my-workerd-plugin"));
 * ```
 */
export function syncEmbed(pluginDir: string): string {
  // Operator-selected root may itself be a symlink; refuse only child leaves.
  const root = fs.realpathSync(path.resolve(pluginDir));
  const tomlPath = assertPathInside(root, "plugin.toml");
  refuseSymlinkPath(root, tomlPath);
  const m = readManifestText(fs.readFileSync(tomlPath, "utf8")).view;
  validateManifest(m);
  if ((m.runtime ?? "native") !== "workerd") {
    throw new Error('sync-embed requires runtime = "workerd"');
  }
  const main = m.workerd!.main_module.toLowerCase();
  if (!main.endsWith(".js") && !main.endsWith(".mjs")) {
    throw new Error(
      `sync-embed (TypeScript SDK): main_module must be .js/.mjs (got ${m.workerd!.main_module})`,
    );
  }
  const modulesRel = m.workerd?.modules_dir ?? "modules";
  const modulesDirLex = assertPathInside(root, modulesRel);
  // Validate existing ancestors only; create missing modules under the plugin root
  // (ensureDirUnder requires its trusted root to already exist / be realpath-able).
  refuseSymlinkExistingComponents(root, modulesDirLex);
  const modulesDir = ensureDirUnder(root, modulesRel);
  refuseSymlinkPath(root, modulesDir);
  const embedRel = path.join("@bookclerk", "plugin-sdk");
  // Full destination under the plugin root — inspect existing components before
  // ensureDirUnder's recursive mkdir can follow a `@bookclerk` symlink.
  const destDirLex = assertPathInside(modulesDir, embedRel);
  refuseSymlinkExistingComponents(root, destDirLex);
  const destDir = ensureDirUnder(modulesDir, embedRel);
  refuseSymlinkPath(root, destDir);
  const destLeaf = assertPathInside(destDir, "workerd.js");
  refuseSymlinkPath(root, destLeaf);
  const src = sdkEmbedSrc();
  if (!fs.existsSync(src)) {
    throw new Error(`SDK embed missing: ${src}`);
  }
  const dest = copyFileUnder(destDir, "workerd.js", src);
  return `synced ${dest} (optional vendor; prefer package import + bookclerk-workerd inject)`;
}
