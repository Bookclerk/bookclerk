// The weekly Podcast Index job from end to end, in Node: its server and
// steps over an export served as Podcast Index serves it, and the object's
// steps over the job and a bucket.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterAll, beforeAll, describe, it } from "vitest";

import { CATALOG_ORIGIN, servePodcastFile } from "./catalog-outbound.ts";
import { EXPORT_COLUMNS } from "./podcast-export.ts";
import { livePaths, PODCAST_MANIFEST_KEY, podcastManifestBytes } from "./podcast-files.ts";
import {
  exportIsDue,
  isPodcastOutput,
  textsFiles,
  parsePodcastStart,
  podcastTick,
  publishedPodcasts,
  type PodcastDeps,
  type PodcastState,
} from "./podcast-job.ts";
import { jobServer, runScript } from "./scripts/job-server.ts";
import { fetchExport, podcastSteps } from "./scripts/podcast-steps.ts";
import { seed } from "./test-support/fuzz.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/** The day of the list that is live, and of the export that replaces it. */
const DAYS = ["2026-12-19", "2026-12-26"] as const;

/** The archive's Last-Modified. */
const MODIFIED = "Sat, 26 Dec 2026 23:27:01 GMT";

/** A row every check passes. */
const ROW = JSON.parse(seed("podcast_export", "plain.json")) as Record<string, string | number>;

const folder = mkdtempSync(join(tmpdir(), "podcast-job-"));
/** The bucket's objects. */
const objects = new Map<string, Uint8Array>();
const bucket = memoryBucket(objects);
/** The archive served. */
let archive = new Uint8Array();
/** A database that holds one vested Apple number, of the new show 41. */
const intake = {
  prepare: () => ({
    bind: (after: number) => ({
      all: async () => ({
        results: after === 0 ? [{ apple: 4100, feed: "feeds.example.com/41.xml" }] : [],
      }),
    }),
  }),
} as unknown as D1Database;
/** Requests for the archive still to be refused. */
let refusals = 0;
/** Serves the archive at /export and the catalog's files under /catalog/. */
let outside: Server;
/** Its address. */
let origin = "";

/**
 * Makes an export and its archive.
 *
 * @param name - The folder it is made in.
 * @param titles - Each show's title, by number.
 * @returns The database's path and the archive.
 */
function makeExport(
  name: string,
  titles: ReadonlyMap<number, string>,
): { path: string; packed: Uint8Array<ArrayBuffer> } {
  const own = join(folder, name);
  mkdirSync(own);
  const path = join(own, "podcastindex_feeds.db");
  const db = new DatabaseSync(path);
  db.exec(`CREATE TABLE podcasts (${EXPORT_COLUMNS.join(", ")})`);
  const insert = db.prepare(
    `INSERT INTO podcasts VALUES (${EXPORT_COLUMNS.map(() => "?").join(", ")})`,
  );
  for (const [id, title] of titles) {
    const url = `https://feeds.example.com/${id}.xml`;
    const row = {
      ...ROW,
      id,
      title,
      url,
      originalUrl: "",
      itunesId: id > 40 ? "" : id,
      podcastGuid: "",
    };
    insert.run(...EXPORT_COLUMNS.map((column) => (row as typeof ROW)[column] ?? ""));
  }
  db.close();
  const packed = join(own, "export.tgz");
  execFileSync("tar", ["-czf", packed, "-C", own, "./podcastindex_feeds.db"]);
  return { path, packed: new Uint8Array(readFileSync(packed)) };
}

/** Forty shows. */
const TITLES = new Map(Array.from({ length: 40 }, (_, i) => [i + 1, `Show number ${i + 1}`]));

beforeAll(async () => {
  outside = createServer((request, response) => {
    void (async () => {
      const path = request.url ?? "";
      if (path === "/export") {
        if (refusals > 0) {
          refusals--;
          response.writeHead(503).end();
          return;
        }
        response.writeHead(200, { "last-modified": MODIFIED }).end(archive);
        return;
      }
      const asked = new Request(CATALOG_ORIGIN + path.slice("/catalog".length));
      const answer = await servePodcastFile(asked, bucket, intake);
      response.writeHead(answer.status).end(new Uint8Array(await answer.arrayBuffer()));
    })();
  });
  await new Promise<void>((resolve) => outside.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${(outside.address() as AddressInfo).port}`;

  // The first list is made by hand, as the seed is.
  const first = makeExport("first", TITLES);
  const out = join(folder, "seed");
  await runScript(512, "import-podcasts.ts", [first.path, DAYS[0], out]);
  const manifest = new Uint8Array(readFileSync(join(out, PODCAST_MANIFEST_KEY)));
  objects.set(PODCAST_MANIFEST_KEY, manifest);
  for (const path of livePaths(await publishedPodcasts(bucket)))
    objects.set(path, new Uint8Array(readFileSync(join(out, path))));
});

afterAll(() => {
  outside.close();
  rmSync(folder, { recursive: true, force: true });
});

/**
 * Steps a run until it ends.
 *
 * @param state - Where it starts.
 * @param deps - The job and the bucket.
 * @returns Where it ended.
 */
async function drive(state: PodcastState, deps: PodcastDeps): Promise<PodcastState> {
  for (let i = 0; i < 2000; i++) {
    state = await podcastTick(state, deps);
    if (state.phase === "published" || state.phase === "failed") return state;
    if (state.phase === "running") await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error("no end");
}

describe("weekly Podcast Index run", () => {
  it("publishes only what changed, and deletes what was given up before", async () => {
    // One show has a new title, one has gone and one is new.
    archive = makeExport("second", new Map([...TITLES, [7, "Another name"], [41, "New"]])).packed;
    refusals = 1;
    const before = await publishedPodcasts(bucket);
    assert.ok(before !== undefined);
    const given = `podcasts/state-${"0".repeat(16)}.txt`;
    objects.set(given, new Uint8Array(1));
    objects.set(
      PODCAST_MANIFEST_KEY,
      podcastManifestBytes({ ...before, retired: [{ path: given, at: 1 }] }),
    );

    const work = join(folder, "work");
    mkdirSync(work);
    const server = jobServer({
      parse: parsePodcastStart,
      run: ({ generation }) =>
        podcastSteps(
          (script, args) => runScript(512, script, args),
          work,
          generation,
          `${origin}/export`,
          `${origin}/catalog`,
          1,
        ),
      out: join(work, "out"),
      serves: isPodcastOutput,
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const job = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    try {
      const put: string[] = [];
      const deps: PodcastDeps = {
        get: (path) => fetch(job + path),
        bucket: {
          ...bucket,
          put: async (key, bytes) => {
            put.push(key);
            await bucket.put(key, bytes);
          },
        },
      };
      const start = (body: string): Promise<Response> =>
        fetch(`${job}/start`, { method: "POST", body });
      assert.equal((await start('{"generation":"soon"}')).status, 400);
      assert.equal((await start("x".repeat(5000))).status, 400);
      assert.equal((await fetch(`${job}/out/${PODCAST_MANIFEST_KEY}`)).status, 404);
      const body = JSON.stringify({ generation: DAYS[1] });
      assert.equal((await start(body)).status, 202);
      assert.equal((await start(body)).status, 200);

      const end = await drive({ phase: "running", generation: DAYS[1] }, deps);
      assert.equal(end.phase, "published", JSON.stringify(end));
      const after = await publishedPodcasts(bucket);
      assert.ok(after !== undefined);
      assert.deepEqual([after.export, after.shows], [DAYS[1], 41]);
      const live = livePaths(after);
      for (const path of live) assert.ok(objects.has(path), path);
      const old = new Set(livePaths(before));
      assert.equal(put.at(-1), PODCAST_MANIFEST_KEY);
      assert.deepEqual(
        put.filter((key) => key.startsWith("podcasts/") && !key.includes("changes")).sort(),
        [...live.filter((path) => !old.has(path)), PODCAST_MANIFEST_KEY].sort(),
      );
      assert.ok(live.some((path) => old.has(path)));
      // Podcast Index has no Apple number for the new show; two libraries found it.
      assert.equal(
        readFileSync(join(work, "published/podcasts/apple.txt"), "utf8"),
        "4100 feeds.example.com/41.xml\n",
      );
      // What the live list gave up stays an hour; what an earlier one gave up goes.
      assert.ok(!objects.has(given));
      for (const { path } of after.retired) assert.ok(objects.has(path), path);
      const texts = objects.get(`podcasts/show-changes/${DAYS[1]}/texts-000.jsonl`);
      assert.equal(new TextDecoder().decode(texts).trim().split("\n").length, 2);
      assert.ok(
        !objects.has(`podcasts/show-changes/${DAYS[1]}/removed.txt`),
        "nothing was removed",
      );
      assert.equal((await fetch(`${job}/out/podcasts/f-00-${"0".repeat(16)}.txt`)).status, 404);

      // A step done again after the manifest was written ends the run.
      const again: PodcastState = { phase: "copying", generation: DAYS[1], next: 0 };
      put.length = 0;
      assert.equal((await podcastTick(again, deps)).phase, "published");
      assert.deepEqual(put, []);
    } finally {
      server.close();
    }
  });

  it("refuses an export from another day, cut short, too large or not an archive", async () => {
    const target = join(folder, "export.db");
    const url = `${origin}/export`;
    const whole = makeExport("third", TITLES).packed;
    archive = whole;
    await fetchExport(url, DAYS[1], target);
    await assert.rejects(fetchExport(url, "2026-12-27", target), /another day/);
    await assert.rejects(fetchExport(url, DAYS[1], target, 1000), /larger than any/);
    archive = whole.slice(0, whole.length / 2);
    await assert.rejects(fetchExport(url, DAYS[1], target));
    archive = new TextEncoder().encode("<html>");
    await assert.rejects(fetchExport(url, DAYS[1], target));
  });

  it("names the step that failed", async () => {
    const run = async (): Promise<void> => {
      throw new Error("import");
    };
    const steps = (from: string, catalog: string): Promise<string | undefined> =>
      podcastSteps(run, join(folder, "failing"), DAYS[1], from, catalog, 1);
    assert.equal(await steps(`${origin}/export`, `${origin}/none`), "published list");
    archive = new TextEncoder().encode("<html>");
    assert.equal(await steps(`${origin}/export`, `${origin}/catalog`), "download");
    archive = makeExport("fourth", TITLES).packed;
    assert.equal(await steps(`${origin}/export`, `${origin}/catalog`), "import");
  });

  it("starts for an export a week newer than the live one", () => {
    assert.ok(exportIsDue("2026-12-26", "2026-12-19"));
    assert.ok(exportIsDue("2027-01-01", "2026-12-26"));
    assert.ok(!exportIsDue("2026-12-31", "2026-12-26"));
    assert.ok(!exportIsDue("2026-12-19", "2026-12-26"));
  });
});

describe("the texts to embed", () => {
  it("are cut into files between lines", () => {
    assert.deepEqual(textsFiles([]), []);
    const lines = ["a\n", "bb\n", "cccccccc\n", "d\n", "e\n"];
    assert.deepEqual(textsFiles(lines, 5), ["a\nbb\n", "cccccccc\n", "d\ne\n"]);
    assert.deepEqual(textsFiles(lines), [lines.join("")]);
  });
});

describe("a Podcast Index job that misbehaves", () => {
  /**
   * Copies over a job that answers what a test says.
   *
   * @param replies - The job's replies by path; anything else is a 404.
   * @param state - Where the run is.
   * @returns Why it failed.
   */
  async function problem(
    replies: Record<string, BodyInit>,
    state: PodcastState = { phase: "copying", generation: "2027-01-02", next: 0 },
  ): Promise<string> {
    const copy = memoryBucket(new Map(objects));
    const manifest = await copy.get(PODCAST_MANIFEST_KEY);
    const end = await podcastTick(state, {
      get: async (path) => {
        const reply = replies[path.slice("/out/".length)];
        return reply === undefined ? new Response("", { status: 404 }) : new Response(reply);
      },
      bucket: copy,
    });
    assert.deepEqual(await copy.get(PODCAST_MANIFEST_KEY), manifest, "the live list stays");
    return end.phase === "failed" ? end.error : end.phase;
  }

  it("fails the run and leaves the live list alone", async () => {
    const live = await publishedPodcasts(bucket);
    assert.ok(live !== undefined);
    const state = `podcasts/state-${"9".repeat(16)}.txt`;
    const made = (day: string): Uint8Array<ArrayBuffer> =>
      new Uint8Array(podcastManifestBytes({ ...live, export: day, state }));
    const next = { [PODCAST_MANIFEST_KEY]: made("2027-01-02") };
    assert.match(await problem({}), /malformed manifest/);
    assert.match(await problem({ [PODCAST_MANIFEST_KEY]: made("2027-01-03") }), /malformed/);
    assert.match(await problem(next), /did not serve podcasts\/state/);
    assert.match(await problem({ ...next, [state]: "1 other\n" }), /not what it names/);
    assert.match(
      await problem(
        { [PODCAST_MANIFEST_KEY]: made("2026-12-01") },
        { phase: "copying", generation: "2026-12-01", next: 0 },
      ),
      /newer list/,
    );
    assert.match(await problem({}, { phase: "running", generation: "2027-01-02" }), /status/);
  });

  it("does not publish a list whose changed texts it cannot keep", async () => {
    const live = await publishedPodcasts(bucket);
    assert.ok(live !== undefined);
    const manifest = new Uint8Array(podcastManifestBytes({ ...live, export: "2027-01-02" }));
    const left = (count?: string): Record<string, BodyInit> => ({
      [PODCAST_MANIFEST_KEY]: manifest,
      ...(count === undefined ? {} : { "changes/texts-count.txt": count }),
      "changes/texts-000.jsonl": "{}\n",
      "changes/removed.txt": "",
    });
    for (const count of [undefined, "", "-1", "1e2", "1000", "9".repeat(9)])
      assert.match(await problem(left(count)), /how many/, count);
    assert.match(await problem(left("2")), /did not serve changes\/texts-001/);
  });

  it("never makes the first list, and reports a malformed one", async () => {
    const live = await publishedPodcasts(bucket);
    assert.ok(live !== undefined);
    const manifest = new Uint8Array(podcastManifestBytes(live));
    const state: PodcastState = { phase: "copying", generation: live.export, next: 0 };
    const get = async (): Promise<Response> => new Response(manifest);
    const end = await podcastTick(state, { get, bucket: memoryBucket() });
    assert.equal(end.phase === "failed" && end.error, "no list is published to update");
    const bad = memoryBucket(new Map([[PODCAST_MANIFEST_KEY, new TextEncoder().encode("{}")]]));
    await assert.rejects(podcastTick(state, { get, bucket: bad }), /malformed/);
  });
});
