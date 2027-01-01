/** Replay public book and podcast queries over the authenticated API. No user queries or credentials are logged. */
import { checkRecords } from "./check-records.ts";
import assert from "node:assert/strict";
import { URL } from "node:url";
import { readFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { connect, send, staging, timingsOf } from "./edge-connection.ts";
import type { FoundEpisodes, FoundPodcasts } from "../episode-search.ts";
import type { Found } from "../search.ts";

const podcasts = process.env["REPLAY"] === "podcasts";
const search = "/catalog/v1/search";
type Books = [string, string[]][];

/** A reference belongs to one immutable routing graph and uses the same public query list. */
function reference(): Books | [boolean, string, string[]][] {
  const load = (name: string): unknown =>
    JSON.parse(readFileSync(new URL(name, import.meta.url), "utf8"));
  if (podcasts) return load("./podcast-replay.json") as [boolean, string, string[]][];
  const books = load("./book-replay.json") as Books;
  const pin = process.env["ROUTING"];
  if (!pin || pin === "off") return books;
  const { pin: recorded, release } = load("./routed-book-replay.json") as {
    pin: string;
    release: Books;
  };
  assert.equal(recorded, pin);
  assert.deepEqual(
    release.map(([text]) => text),
    books.map(([text]) => text),
  );
  assert.ok(release.every(([, ids]) => ids.length === 10 && new Set(ids).size === 10));
  return release;
}
const fixture = reference();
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
    return {
      i,
      ms,
      kind,
      bytes: data.byteLength,
      meaning: answer.meaning,
      lexicalOnly: kind === "books" && text === "1984",
      first: ids[0] === expected[0],
      common: ids.filter((id) => expected.includes(id)).length,
      expected: expected.length,
      ...timingsOf(response),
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
  // A solely numeric title is deliberately looked up lexically by the unified planner.
  for (const row of rows) if ("meaning" in row) assert.equal(row.meaning, !row.lexicalOnly);
  // Stored local query vectors were made by the float model. The live
  // Worker uses the packed model, so ties and close scores can change.
  assert.ok(first >= Math.floor(rows.length * 0.9) && common >= expected * 0.75);
}

try {
  await connect();
  let used = 0;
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
        // Cold reads can spread a burst across two quota windows. Leave a
        // full minute after its last response before sending the next burst.
        await delay(62_000);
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
