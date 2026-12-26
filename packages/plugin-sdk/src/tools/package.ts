/**
 * Packages a plugin directory into a distributable `.tar.gz` archive.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { packagedTheme } from "./theme.js";
import { readManifestText } from "./toml-exact.js";
import { validateLogo, validateManifest } from "./validate.js";
import { assertPathInside, refuseSymlinkPath, writeFileUnder } from "../sparse-workerd/ensure.js";

function hostTarget(): string {
  const plat = process.platform;
  const arch = process.arch;
  if (plat === "linux" && arch === "x64") return "linux-x64-gnu";
  if (plat === "linux" && arch === "arm64") return "linux-arm64";
  if (plat === "darwin" && arch === "arm64") return "macos-arm64";
  if (plat === "darwin" && arch === "x64") return "macos-x64";
  if (plat === "win32" && arch === "x64") return "windows-x64";
  return `${plat}-${arch}`;
}

/**
 * Copy a directory tree, refusing symlinks and non-file/non-dir entries.
 *
 * @param src - Source directory (must not itself be a symlink).
 * @param dst - Destination directory to create.
 * @throws {Error} When a symlink or unsupported type is found.
 */
function copyRecursiveNoSymlinks(src: string, dst: string): void {
  const srcSt = fs.lstatSync(src);
  if (srcSt.isSymbolicLink()) {
    throw new Error(`refusing symlink package source: ${src}`);
  }
  if (!srcSt.isDirectory()) {
    throw new Error(`package source is not a directory: ${src}`);
  }
  fs.mkdirSync(dst, { recursive: true });
  for (const ent of fs.readdirSync(src, { withFileTypes: true })) {
    const from = path.join(src, ent.name);
    const to = path.join(dst, ent.name);
    if (ent.isSymbolicLink()) {
      throw new Error(`refusing symlink in package source: ${from}`);
    }
    if (ent.isDirectory()) {
      copyRecursiveNoSymlinks(from, to);
    } else if (ent.isFile()) {
      fs.copyFileSync(from, to);
    } else {
      throw new Error(`refusing unsupported package source type: ${from}`);
    }
  }
}

/**
 * The name of a license, a notice or a list of third-party notices: alone,
 * with a `-suffix` (`LICENSE-MIT`), or with a text extension.
 */
const LICENSE_NAME =
  /^(?:licen[cs]e|copying|notice|third-party-notices)(?:-[a-z0-9.-]+|\.(?:md|txt|rst))?$/i;

/**
 * Lists the license files at the top of a plugin directory, which
 * {@link packagePlugin} puts in the archive.
 *
 * @param pluginDir - Plugin root containing `plugin.toml`.
 * @returns Their names, sorted; empty when the plugin has none.
 * @throws {Error} When the directory cannot be read or one of the files is a
 *   symlink.
 */
export function licenseFiles(pluginDir: string): string[] {
  const root = fs.realpathSync(path.resolve(pluginDir));
  return fs
    .readdirSync(root, { withFileTypes: true })
    .filter((entry) => LICENSE_NAME.test(entry.name))
    .filter((entry) => {
      if (entry.isSymbolicLink()) {
        throw new Error(`refusing symlink in package source: ${path.join(root, entry.name)}`);
      }
      return entry.isFile();
    })
    .map((entry) => entry.name)
    .sort();
}

/**
 * Packages `pluginDir` into `outDir` and returns the archive path.
 *
 * Native archives include the command binary and are tagged with the host
 * target triple. Workerd archives include the modules tree (the SDK is injected
 * by `bookclerk-workerd` at serve time). A theme's archive holds its document
 * and logos and is the same for every computer. All include the plugin's own
 * {@link licenseFiles}. Updates `SHA256SUMS` beside the archive.
 *
 * Absolute native `command` paths are treated as operator-selected build
 * outputs. Relative package sources under the plugin tree refuse symlinks so
 * outside bytes cannot enter the archive.
 *
 * @param pluginDir - Plugin root containing `plugin.toml`.
 * @param outDir - Destination directory for the archive and checksums.
 * @returns Absolute path to the created `.tar.gz`.
 * @throws {Error} When validation fails, assets are missing, the native binary
 *   and a license file would have the same name in the archive, or `tar` fails.
 *
 * @example
 * ```ts
 * const archive = packagePlugin("./my-plugin", "./dist");
 * console.log(`packed ${archive}`);
 * ```
 */
export function packagePlugin(pluginDir: string, outDir: string): string {
  // Operator-selected root: resolve once so a symlinked plugin directory works.
  const root = fs.realpathSync(path.resolve(pluginDir));
  const tomlPath = assertPathInside(root, "plugin.toml");
  refuseSymlinkPath(root, tomlPath);
  const m = readManifestText(fs.readFileSync(tomlPath, "utf8")).view;
  validateManifest(m);
  const version = m.version ?? "0.0.0";
  const id = m.id;
  fs.mkdirSync(outDir, { recursive: true });
  const staging = path.join(outDir, `.staging-${id}`);
  fs.rmSync(staging, { recursive: true, force: true });
  fs.mkdirSync(staging, { recursive: true });
  fs.copyFileSync(tomlPath, path.join(staging, "plugin.toml"));

  if (m.logo != null) {
    const logo = validateLogo(String(m.logo));
    if (logo.kind === "embedded") {
      const src = assertPathInside(root, logo.value);
      refuseSymlinkPath(root, src);
      if (!fs.existsSync(src) || fs.lstatSync(src).isSymbolicLink() || !fs.statSync(src).isFile()) {
        throw new Error(`embedded logo missing for package: ${src}`);
      }
      const dest = assertPathInside(staging, logo.value);
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.copyFileSync(src, dest);
    }
  }

  const licenses = licenseFiles(root);
  for (const name of licenses) {
    fs.copyFileSync(path.join(root, name), path.join(staging, name));
  }

  const runtime = m.runtime ?? "native";
  let archiveStem: string;
  if (runtime === "native") {
    const cmd = m.command!;
    const absolute = path.isAbsolute(cmd);
    // Absolute command paths are intentional operator-selected build outputs.
    const src = absolute ? path.resolve(cmd) : assertPathInside(root, cmd);
    if (!absolute) {
      refuseSymlinkPath(root, src);
      if (fs.lstatSync(src).isSymbolicLink()) {
        throw new Error(`refusing symlink native command under plugin: ${src}`);
      }
    }
    if (!fs.existsSync(src) || !fs.statSync(src).isFile()) {
      throw new Error(`native binary not found for package: ${src}`);
    }
    const binName = path.basename(src);
    // The binary is packed at the archive's top, beside the licenses.
    if (
      licenses.includes(binName) &&
      fs.realpathSync(src) !== fs.realpathSync(path.join(root, binName))
    ) {
      throw new Error(
        `the native binary ${src} and the license file ${binName} would have the same name in the archive; rename the binary`,
      );
    }
    const dest = assertPathInside(staging, binName);
    fs.copyFileSync(src, dest);
    try {
      fs.chmodSync(dest, 0o755);
    } catch {
      /* windows */
    }
    archiveStem = `bookclerk-plugin-${id}-${version}-${hostTarget()}`;
  } else if (runtime === "data") {
    for (const file of packagedTheme(root, m)) {
      const dest = assertPathInside(staging, file);
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.copyFileSync(assertPathInside(root, file), dest);
    }
    archiveStem = `bookclerk-plugin-${id}-${version}-any`;
  } else {
    const modulesDir = m.workerd?.modules_dir ?? "modules";
    const srcModules = assertPathInside(root, modulesDir);
    refuseSymlinkPath(root, srcModules);
    const destModules = assertPathInside(staging, modulesDir);
    copyRecursiveNoSymlinks(srcModules, destModules);
    // Authors import `@bookclerk/plugin-sdk/workerd`; bookclerk-workerd injects it.
    archiveStem = `bookclerk-plugin-${id}-${version}-workerd`;
  }

  const archiveName = `${archiveStem}.tar.gz`;
  // Manifest version is free-form and may contain `/` or `..` segments — contain
  // the final name under outDir before any write/delete.
  const outRoot = fs.realpathSync(path.resolve(outDir));
  const archivePath = assertPathInside(outRoot, archiveName);
  const attemptDirName = `.packaging-attempt-${id}-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}`;
  const attemptDir = assertPathInside(outRoot, attemptDirName);
  fs.mkdirSync(attemptDir, { recursive: false });
  const tmpPath = assertPathInside(attemptDir, "archive.tar.gz");
  let ownedAttempt = true;
  try {
    const fd = fs.openSync(tmpPath, "wx");
    try {
      const tar = spawnSync("tar", ["-C", staging, "-czf", "-", "."], {
        encoding: "buffer",
        maxBuffer: 512 * 1024 * 1024,
      });
      if (tar.status !== 0) {
        throw new Error(
          `tar failed: ${tar.stderr?.toString() || tar.stdout?.toString() || "status " + tar.status}`,
        );
      }
      fs.writeFileSync(fd, tar.stdout as Buffer);
    } finally {
      fs.closeSync(fd);
    }
    fs.renameSync(tmpPath, archivePath);
    fs.rmSync(attemptDir, { recursive: true, force: true });
    ownedAttempt = false;
  } catch (err) {
    if (ownedAttempt) {
      try {
        fs.rmSync(attemptDir, { recursive: true, force: true });
      } catch {
        /* ignore */
      }
    }
    fs.rmSync(staging, { recursive: true, force: true });
    throw err;
  }
  fs.rmSync(staging, { recursive: true, force: true });

  const digest = crypto.createHash("sha256").update(fs.readFileSync(archivePath)).digest("hex");
  const sumsPath = assertPathInside(outRoot, "SHA256SUMS");
  refuseSymlinkPath(outRoot, sumsPath);
  let body = "";
  if (fs.existsSync(sumsPath)) {
    body = fs
      .readFileSync(sumsPath, "utf8")
      .split("\n")
      .filter((l) => l && !l.endsWith(archiveName))
      .join("\n");
    if (body && !body.endsWith("\n")) body += "\n";
  }
  body += `${digest}  ${archiveName}\n`;
  writeFileUnder(outRoot, "SHA256SUMS", body);
  return archivePath;
}
