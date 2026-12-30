// The steps of the weekly Podcast Index job, apart from the server that runs
// them (podcast-job.ts), so a test can run them against servers of its own.

import { spawn } from "node:child_process";
import { createWriteStream, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { Readable, Transform } from "node:stream";
import { pipeline } from "node:stream/promises";
import type { ReadableStream } from "node:stream/web";
import { setTimeout as sleep } from "node:timers/promises";

import { exportDay } from "../podcast-job.ts";
import { APPLE_NUMBERS_KEY } from "../catalog-outbound.ts";
import { parsePodcastManifest, PODCAST_MANIFEST_KEY } from "../podcast-files.ts";
import type { RunScript } from "./wikidata-steps.ts";

/** A step that ended the job. */
export type FailedPodcastStep = "published list" | "download" | "import";

/** Times a download is tried. */
const ATTEMPTS = 4;

/** Largest export kept, in bytes: 5.2 GB in December 2026, on a disk of 12 GB. */
const MAX_EXPORT = 9_000_000_000;

/** The export's name in its archive. */
const MEMBER = "./podcastindex_feeds.db";

/** What the job tells the server it is. */
const USER_AGENT = "Bookclerk-catalog/1.0 (+https://github.com/Bookclerk/bookclerk)";

/**
 * Tries something until it works.
 *
 * @param wait - Milliseconds before the second try; it doubles each time.
 * @param run - What to try.
 * @returns What it returned.
 * @throws What the last try threw.
 */
export async function retried<T>(wait: number, run: () => Promise<T>): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await run();
    } catch (error) {
      if (attempt === ATTEMPTS) throw error;
      console.error(error);
      await sleep(wait * 2 ** (attempt - 1));
    }
  }
}

/**
 * Copies the live manifest, the state it names and the vested Apple numbers to a folder.
 *
 * @param origin - Where the catalog's files are read (catalog-outbound.ts).
 * @param folder - The folder.
 * @throws Error when either cannot be read or the manifest is malformed.
 */
async function fetchPublished(origin: string, folder: string): Promise<void> {
  const copy = async (key: string): Promise<string> => {
    const response = await fetch(`${origin}/${key}`);
    if (!response.ok) throw new Error(`${key}: HTTP ${response.status}`);
    const text = await response.text();
    mkdirSync(dirname(join(folder, key)), { recursive: true });
    writeFileSync(join(folder, key), text);
    return text;
  };
  const manifest = parsePodcastManifest(JSON.parse(await copy(PODCAST_MANIFEST_KEY)));
  if (manifest === undefined) throw new Error("the live manifest is malformed");
  await copy(manifest.state);
  await copy(APPLE_NUMBERS_KEY);
}

/**
 * Downloads the export, unpacking it on the way, so the disk never holds
 * the archive. Only the one member is unpacked, to standard output, so no
 * name in the archive becomes a path here.
 *
 * @param url - The archive.
 * @param day - The day it must be from.
 * @param target - The file to write.
 * @param most - Most bytes it may unpack to.
 * @throws Error when it is from another day, cut short, malformed or too large.
 */
export async function fetchExport(
  url: string,
  day: string,
  target: string,
  most = MAX_EXPORT,
): Promise<void> {
  const response = await fetch(url, { headers: { "user-agent": USER_AGENT } });
  if (!response.ok || response.body === null) throw new Error(`export: HTTP ${response.status}`);
  if (exportDay(response.headers.get("last-modified")) !== day) {
    await response.body.cancel();
    throw new Error("the export is from another day than the run");
  }
  const tar = spawn("tar", ["-xzO", "-f", "-", MEMBER], { stdio: ["pipe", "pipe", "inherit"] });
  const ended = new Promise<number | null>((resolve, reject) => {
    tar.on("error", reject);
    tar.on("exit", resolve);
  });
  let bytes = 0;
  const capped = new Transform({
    transform(chunk: Buffer, _encoding, done) {
      bytes += chunk.length;
      if (bytes > most) done(new Error("the export is larger than any export"));
      else done(null, chunk);
    },
  });
  try {
    const [code] = await Promise.all([
      ended,
      pipeline(Readable.fromWeb(response.body as unknown as ReadableStream), tar.stdin),
      pipeline(tar.stdout, capped, createWriteStream(target)),
    ]);
    if (code !== 0 || bytes === 0) throw new Error(`the export did not unpack (tar: ${code})`);
  } finally {
    tar.kill();
  }
}

/**
 * Reads the live list, downloads the export and makes the files that
 * changed (import-podcasts.ts).
 *
 * @param run - Runs a script.
 * @param work - The job's folder; the files go to `out` in it.
 * @param day - The export's day.
 * @param url - The export's archive.
 * @param origin - Where the catalog's files are read.
 * @param wait - Milliseconds before a failed download is tried again.
 * @returns The step that failed, or undefined when the files were made.
 */
export async function podcastSteps(
  run: RunScript,
  work: string,
  day: string,
  url: string,
  origin: string,
  wait = 30_000,
): Promise<FailedPodcastStep | undefined> {
  const published = join(work, "published");
  const file = join(work, "export.db");
  let step: FailedPodcastStep = "published list";
  try {
    await retried(wait, () => fetchPublished(origin, published));
    step = "download";
    await retried(wait, () => fetchExport(url, day, file));
    step = "import";
    await run("import-podcasts.ts", [file, day, join(work, "out"), published]);
    return undefined;
  } catch (error) {
    console.error(error);
    return step;
  } finally {
    rmSync(file, { force: true });
  }
}
