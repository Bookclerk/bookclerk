/** Replay public book and podcast queries over the authenticated API. No user queries or credentials are logged. */
import { checkRecords } from "./check-records.ts";
import assert from "node:assert/strict";
import { URL } from "node:url";
import { readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { sessionBody } from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/client.ts";
import {
  ORIGIN,
  SESSION_WORK_BITS,
} from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
import type { FoundEpisodes, FoundPodcasts } from "../episode-search.ts";
import type { Found } from "../search.ts";

const origin = process.env["STAGE_ORIGIN"] ?? ORIGIN;
const secret = process.env["STAGE_KEY"];
const staging = origin !== ORIGIN;
if (staging) {
  assert.equal(origin, "http://127.0.0.1:8787");
  assert.ok(secret);
} else assert.ok(!secret);
const headers = new Headers({ "content-type": "application/json" });
if (secret) headers.set("x-stage-key", secret);
const podcasts = process.env["REPLAY"] === "podcasts";
const session = "/catalog/v1/session";
const search = "/catalog/v1/search";
const replay = new URL(podcasts ? "./podcast-replay.json" : "./book-replay.json", import.meta.url);
const fixture = JSON.parse(readFileSync(replay, "utf8")) as (
  [string, string[]] | [boolean, string, string[]]
)[];
const samples = fixture.map((row) =>
  row.length === 2
    ? { kind: "books" as const, text: row[0], expected: row[1], path: search }
    : {
        kind: row[0] ? ("episodes" as const) : ("shows" as const),
        text: row[1],
        expected: row[2],
        path: row[0] ? "/catalog/v1/podcasts/episodes/search" : "/catalog/v1/podcasts/search",
      },
);
let operation = "startup";

/** Refuse redirects, including those of a transient preview. */
function send(path: string, body: string, auth = headers) {
  return fetch(origin + path, {
    method: "POST",
    headers: auth,
    body,
    redirect: "error",
    signal: AbortSignal.timeout(20000),
  });
}

/** Wait for preview startup without sending a session credential. */
async function connect() {
  for (let attempt = 0; attempt < 14; attempt++) {
    const result = await send(search, "{}").catch(() => undefined);
    await result?.body?.cancel();
    if (result?.status === 401) break;
    if (!staging || attempt === 13) throw new Error("unavailable");
    await delay(4000);
  }
  if (staging) {
    const blocked = await send(search, "{}", new Headers());
    await blocked.body?.cancel();
    assert.equal(blocked.status, 404);
  }
  operation = "authenticate";
  const url = (staging ? "https://stage.invalid" : origin) + session;
  const response = await send(
    session,
    await sessionBody(url, Math.floor(Date.now() / 1000), SESSION_WORK_BITS),
  );
  assert.equal(response.status, 200);
  const { token } = (await response.json()) as { token: string };
  assert.ok(token);
  headers.set("authorization", "Bearer " + token);
}

/** Keep just numeric telemetry and result comparisons. */
async function measure(i: number) {
  const sample = samples[i];
  assert.ok(sample);
  const { kind, text, expected, path } = sample;
  const start = performance.now();
  try {
    const response = await send(path, JSON.stringify({ text, limit: 10 }));
    const data = await response.arrayBuffer();
    const ms = Math.round(performance.now() - start);
    if (response.status !== 200) return { i, ms, error: response.status };
    assert.match(response.headers.get("cache-control") ?? "", /no-store/);
    const answer = JSON.parse(new TextDecoder().decode(data)) as
      Found | FoundEpisodes | FoundPodcasts;
    const ids =
      kind === "books"
        ? (answer as Found).books.map((book) => book.id)
        : kind === "episodes"
          ? (answer as FoundEpisodes).episodes.map((episode) => episode.show + "/" + episode.id)
          : (answer as FoundPodcasts).podcasts.map((show) => String(show.show));
    const pattern =
      kind === "books"
        ? /^W[0-9A-Z]{26}$/
        : kind === "episodes"
          ? /^[1-9][0-9]*\/[0-9a-f]{16}$/
          : /^[1-9][0-9]*$/;
    assert.ok(
      ids.length &&
        ids.length <= 10 &&
        ids.every((id) => pattern.test(id)) &&
        new Set(ids).size === ids.length,
    );
    const timing = response.headers.get("server-timing") ?? "";
    const stats: Record<string, number> = {};
    for (const match of timing.matchAll(/(\w+)(?:;dur=(\d+))?(?:;desc="(\d+)")?/g)) {
      if (match[2]) stats[match[1] + "Ms"] = Number(match[2]);
      if (match[3]) stats[match[1] + "Count"] = Number(match[3]);
    }
    return {
      i,
      ms,
      kind,
      bytes: data.byteLength,
      meaning: answer.meaning,
      first: ids[0] === expected[0],
      common: ids.filter((id) => expected.includes(id)).length,
      expected: expected.length,
      ...stats,
    };
  } catch {
    return { i, ms: Math.round(performance.now() - start), error: "timeout or invalid response" };
  }
}
type Measurement = Awaited<ReturnType<typeof measure>>;

/** Nearest-rank percentiles. A first read may find cached blocks. */
function summary(phase: string, rows: Measurement[]) {
  const sorted = rows.map((row) => row.ms).sort((a, b) => a - b);
  const percentile = (p: number) => sorted[Math.ceil(p * sorted.length) - 1];
  const failed = rows.filter((row) => row.error !== undefined);
  const hybrid = rows.filter((row) => "meaning" in row && row.meaning).length;
  const first = rows.filter((row) => "first" in row && row.first).length;
  const common = rows.reduce((count, row) => count + ("common" in row ? row.common : 0), 0);
  const expected = rows.reduce((count, row) => count + ("expected" in row ? row.expected : 0), 0);
  console.log(
    JSON.stringify({
      phase,
      staging,
      count: rows.length,
      failed: failed.length,
      hybrid,
      first,
      common,
      expected,
      p50: percentile(0.5),
      p95: percentile(0.95),
      p99: percentile(0.99),
    }),
  );
  assert.equal(failed.length, 0);
  assert.equal(hybrid, rows.length);
  // Stored local query vectors were made by the float model. The live
  // Worker uses the packed model, so ties and close scores can change.
  assert.ok(first >= Math.floor(rows.length * 0.9) && common >= expected * 0.75);
}

try {
  await connect();
  let windowStart = performance.now(),
    used = 0;
  if (podcasts) {
    operation = "record prefix lookup";
    await checkRecords(send);
    used++;
  }
  for (const phase of ["distinct", "warm", "concurrent"]) {
    operation = phase;
    const rows: Measurement[] = [];
    const indices =
      phase === "distinct"
        ? samples.map((_, i) => i)
        : podcasts
          ? [0, 3, 6, 9, 12, 15, 18, 21]
          : [0, 3, 11, 17, 33, 40, 45, 47, 49, 53, 54, 55];
    const width = phase === "concurrent" ? 3 : 1;
    for (let offset = 0; offset < indices.length; offset += width) {
      if (!staging && used + width > 27) {
        await delay(Math.max(0, 62000 - (performance.now() - windowStart)));
        windowStart = performance.now();
        used = 0;
      }
      const batch = await Promise.all(indices.slice(offset, offset + width).map(measure));
      rows.push(...batch);
      used += batch.length;
      for (const row of batch) console.log(JSON.stringify({ phase, ...row }));
      if (rows.filter((row) => row.error !== undefined).length >= 3) break;
    }
    assert.equal(rows.length, indices.length);
    summary(phase, rows);
  }
} catch {
  throw new Error(
    (podcasts ? "Podcast" : "Book") + " search verification failed during " + operation,
  );
}
