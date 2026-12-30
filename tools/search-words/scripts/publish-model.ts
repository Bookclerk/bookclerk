// Puts the model wrangler.toml names in the Worker's bucket, unless it is
// there (`npm run publish-model`). The files come from the public registry
// the model packs are published to, and each is checked against its SHA-256
// before it is uploaded. model.json goes last, so the bucket never names a
// file it lacks. Needs CLOUDFLARE_API_TOKEN with R2 edit, and
// CLOUDFLARE_ACCOUNT_ID.
//
// With --dry-run it fetches and checks the files and touches no bucket.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { blobUrl, modelFiles, pinnedModel, tokenUrl, type ModelFile } from "../model-source.ts";

/** The Worker's folder. */
const worker = join(import.meta.dirname, "..");
const dryRun = process.argv.includes("--dry-run");
const { model, sha256, bucket } = pinnedModel(readFileSync(join(worker, "wrangler.toml"), "utf8"));

/**
 * Runs wrangler.
 *
 * @param args - Its arguments.
 * @returns Whether it succeeded, and what it printed.
 */
function wrangler(...args: readonly string[]): { ok: boolean; output: string } {
  const done = spawnSync("npx", ["wrangler", ...args], { cwd: worker, encoding: "utf8" });
  return { ok: done.status === 0, output: `${done.stdout}${done.stderr}` };
}

/**
 * Runs wrangler and stops the script when it fails.
 *
 * @param args - Its arguments.
 */
function must(...args: readonly string[]): void {
  const { ok, output } = wrangler(...args);
  if (!ok) throw new Error(`wrangler ${args.slice(0, 3).join(" ")} failed:\n${output}`);
}

/**
 * Fetches a file of the model.
 *
 * @param file - Which.
 * @param token - The registry's token.
 * @returns Its bytes, checked.
 */
async function fetched(file: ModelFile, token: string): Promise<Buffer> {
  const response = await fetch(blobUrl(model, file.sha256), {
    headers: { Authorization: `Bearer ${token}` },
    signal: AbortSignal.timeout(300_000),
  });
  if (!response.ok) throw new Error(`${file.file}: the registry answered ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  if (createHash("sha256").update(bytes).digest("hex") !== file.sha256)
    throw new Error(`${file.file} is not the file listed`);
  return bytes;
}

const scratch = mkdtempSync(join(tmpdir(), "publish-model-"));
try {
  /** The object a file of the model is stored as. */
  const object = (file: string): string => `${bucket}/${model}/${sha256}/${file}`;

  if (!dryRun) {
    const info = wrangler("r2", "bucket", "info", bucket);
    // 10006: no such bucket. Anything else is a failure to report.
    if (!info.ok && !info.output.includes("10006"))
      throw new Error(`cannot read the bucket ${bucket}:\n${info.output}`);
    if (!info.ok) {
      must("r2", "bucket", "create", bucket);
      console.log(`created the bucket ${bucket}`);
    }
    const held = join(scratch, "held.json");
    if (wrangler("r2", "object", "get", object("model.json"), "--remote", "--file", held).ok) {
      console.log(`${model} is in the bucket`);
      process.exit(0);
    }
  }

  const answer = await fetch(tokenUrl(model), { signal: AbortSignal.timeout(30_000) });
  const { token } = (await answer.json()) as { token?: unknown };
  if (typeof token !== "string") throw new Error("the registry gave no token");

  const description = { file: "model.json", sha256 };
  const json = await fetched(description, token);
  // model.json last.
  for (const file of [...modelFiles(json.toString("utf8")), description]) {
    const bytes = file === description ? json : await fetched(file, token);
    const path = join(scratch, "upload");
    writeFileSync(path, bytes);
    if (!dryRun) must("r2", "object", "put", object(file.file), "--remote", "--file", path);
    console.log(`${dryRun ? "checked" : "uploaded"} ${file.file}, ${bytes.length} bytes`);
  }
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
