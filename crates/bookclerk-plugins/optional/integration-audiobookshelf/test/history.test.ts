/**
 * The listening history: how a pass walks Audiobookshelf's pages, and what
 * a session on them becomes.
 *
 * The page body comes from a server the plugin does not control, so each
 * seed in `fuzz/abs_sessions/` is replayed and then mutated, against the
 * rules the host reads a session by, restated here. `FUZZ_SEED` and
 * `FUZZ_ITERATIONS` pick another run.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import { AbsClient, AbsFailure } from "../src/client.ts";
import { listeningSessions, type Context } from "../src/guest.ts";
import {
  HISTORY_PAGE_SIZE,
  formatHistoryCursor,
  parseHistoryCursor,
  readHistory,
} from "../src/history.ts";
import { fakeServer, json, type FakeServer } from "./support.ts";

/** One session as Audiobookshelf lists it. */
interface Listed {
  id: string;
  userId: string;
  mediaType: string;
  mediaMetadata: { asin: string | null; isbn: string | null };
  timeListening: number;
  startedAt: number;
  updatedAt: number;
}

/**
 * A session that ended at `updatedAt`.
 *
 * @param id - Session id.
 * @param updatedAt - When it last changed.
 * @param patch - Fields to change.
 * @returns The session.
 */
function listed(id: string, updatedAt: number, patch: Partial<Listed> = {}): Listed {
  return {
    id,
    userId: "ada",
    mediaType: "book",
    mediaMetadata: { asin: "B00TEST001", isbn: null },
    timeListening: 60,
    startedAt: updatedAt - 100,
    updatedAt,
    ...patch,
  };
}

/**
 * A server listing `sessions` in the order given.
 *
 * @param sessions - Every session.
 * @returns The server.
 */
function sessionServer(sessions: () => readonly Listed[]): FakeServer {
  return fakeServer((seen) => {
    const url = new URL(seen.path, "https://abs.example");
    if (url.pathname !== "/api/sessions") return undefined;
    const size = Number(url.searchParams.get("itemsPerPage"));
    const page = Number(url.searchParams.get("page"));
    return json({ sessions: sessions().slice(page * size, (page + 1) * size) });
  });
}

/**
 * Follows a pass to its end.
 *
 * @param server - The server.
 * @param from - The cursor to begin with.
 * @returns The ids read and the cursor kept.
 */
async function pass(server: FakeServer, from: string): Promise<{ ids: string[]; cursor: string }> {
  const client = new AbsClient(server.baseUrl, "key", server.fetch);
  const ids: string[] = [];
  let cursor = from;
  for (;;) {
    const page = await readHistory(client, cursor);
    ids.push(...page.items.map((item) => item.sessionId));
    cursor = page.cursor;
    if (!page.more) return { ids, cursor };
  }
}

test("a pass reads every page, and the next one only what changed", async () => {
  let all = Array.from({ length: HISTORY_PAGE_SIZE * 2 + 5 }, (_, i) =>
    listed(`s${i}`, 1_000_000 - i),
  );
  const server = sessionServer(() => all);
  const first = await pass(server, "");
  assert.equal(new Set(first.ids).size, all.length);
  assert.equal(server.seen.length, 3);
  assert.deepEqual(parseHistoryCursor(first.cursor), { floor: 1_000_000, newest: 0, page: 0 });

  all = [listed("new", 2_000_000), ...all];
  server.seen.length = 0;
  const second = await pass(server, first.cursor);
  assert.equal(server.seen.length, 1);
  assert.ok(second.ids.includes("new"));
  assert.equal(parseHistoryCursor(second.cursor).floor, 2_000_000);
});

test("a server that lists in another order is read to the end", async () => {
  const all = Array.from({ length: HISTORY_PAGE_SIZE + 5 }, (_, i) => listed(`s${i}`, 1_000 + i));
  const server = sessionServer(() => all);
  const { ids } = await pass(server, "1:1100:0:0");
  assert.equal(ids.length, all.length);
});

test("a session becomes what the host stores", async () => {
  const server = sessionServer(() => [
    listed("book", 5_000.9, { mediaMetadata: { asin: " B00TEST001 ", isbn: "" } }),
    listed("isbn", 4_000, { mediaMetadata: { asin: null, isbn: "9780000000002" } }),
    listed("podcast", 3_000, { mediaType: "podcast" }),
    listed("unnamed", 2_000, { mediaMetadata: { asin: null, isbn: " " } }),
    listed("silent", 1_000, { timeListening: 0 }),
    listed("early", -5),
    listed("backwards", 500, { startedAt: 900 }),
  ]);
  const page = await readHistory(new AbsClient(server.baseUrl, "key", server.fetch), "");
  assert.deepEqual(page.items, [
    {
      sessionId: "book",
      externalUserId: "ada",
      asin: "B00TEST001",
      startedAtUnixMs: 4_900,
      endedAtUnixMs: 5_000,
      listenedSeconds: 60,
    },
    {
      sessionId: "isbn",
      externalUserId: "ada",
      isbn: "9780000000002",
      startedAtUnixMs: 3_900,
      endedAtUnixMs: 4_000,
      listenedSeconds: 60,
    },
    {
      sessionId: "backwards",
      externalUserId: "ada",
      asin: "B00TEST001",
      startedAtUnixMs: 900,
      endedAtUnixMs: 900,
      listenedSeconds: 60,
    },
  ]);
});

test("a server without the sessions route has no history", async () => {
  const settings = { baseUrl: "https://abs.example", apiKey: "key" } as Context["settings"];
  const missing = fakeServer({});
  assert.deepEqual(await listeningSessions({ settings, fetch: missing.fetch }, "1:2:3:4"), {
    items: [],
    cursor: "1:2:3:4",
    more: false,
  });
  const refused = fakeServer(() => json({}, 403));
  await assert.rejects(
    listeningSessions({ settings, fetch: refused.fetch }, ""),
    (err: unknown) => err instanceof AbsFailure && err.code === "forbidden",
  );
});

test("only a cursor this plugin wrote is followed", () => {
  const cursor = { floor: 12, newest: 345, page: 6 };
  assert.deepEqual(parseHistoryCursor(formatHistoryCursor(cursor)), cursor);
  for (const text of ["", "2:1:1:1", "1:1:1", "1:-1:1:1", "1:1:1:1x", "1:9999999999999999:1:1"]) {
    assert.deepEqual(parseHistoryCursor(text), { floor: 0, newest: 0, page: 0 }, text);
  }
});

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5eed);

/** Mutated bodies checked. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 1500);

/**
 * Reads one body and holds the page to what the host accepts.
 *
 * @param body - The response body.
 * @param cursor - The cursor asked from.
 */
async function check(body: string, cursor: string): Promise<void> {
  const server = fakeServer(() => new Response(body));
  let page;
  try {
    page = await readHistory(new AbsClient(server.baseUrl, "key", server.fetch), cursor);
  } catch (err) {
    assert.ok(err instanceof AbsFailure, String(err));
    return;
  }
  for (const item of page.items) {
    assert.ok(Number.isSafeInteger(item.startedAtUnixMs) && item.startedAtUnixMs >= 0);
    assert.ok(Number.isSafeInteger(item.endedAtUnixMs));
    assert.ok(item.endedAtUnixMs >= item.startedAtUnixMs);
    assert.ok(Number.isFinite(item.listenedSeconds) && item.listenedSeconds > 0);
    assert.ok((item.asin ?? "") !== "" || (item.isbn ?? "") !== "");
  }
  const before = parseHistoryCursor(cursor);
  const after = parseHistoryCursor(page.cursor);
  // The text it wrote reads back, and the pass moves on or is over.
  assert.equal(formatHistoryCursor(after), page.cursor);
  if (page.more) assert.deepEqual([after.floor, after.page], [before.floor, before.page + 1]);
  else assert.ok(after.page === 0 && after.floor >= before.floor);
}

test("any body reads into sessions the host accepts", async () => {
  const dir = new URL("../fuzz/abs_sessions/", import.meta.url);
  const seeds = readdirSync(dir).map((name) => readFileSync(new URL(name, dir), "utf8"));
  assert.ok(seeds.length > 0);
  let state = SEED >>> 0;
  const next = (below: number): number => {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return Math.floor((state / 2 ** 32) * below);
  };
  const pieces = ["null", "-1", "1e308", "0.5", '""', "[]", "{}", "9007199254740993", '"x"'];
  for (const seed of seeds) await check(seed, "");
  for (let i = 0; i < ITERATIONS; i += 1) {
    let body = seeds[next(seeds.length)] ?? "";
    for (let n = 1 + next(3); n > 0; n -= 1) {
      // Swap one JSON scalar, or cut a piece out.
      const scalars = [...body.matchAll(/-?\d[\d.e+]*|"[^"]*"(?!\s*:)|null|true|false/g)];
      const at = scalars[next(Math.max(scalars.length, 1))];
      if (at !== undefined && next(4) > 0) {
        const end = at.index + at[0].length;
        body = body.slice(0, at.index) + (pieces[next(pieces.length)] ?? "") + body.slice(end);
      } else {
        const from = next(body.length + 1);
        body = body.slice(0, from) + body.slice(from + next(8));
      }
    }
    try {
      await check(body, next(2) === 0 ? "" : `1:${next(2_000_000)}:${next(2_000_000)}:${next(9)}`);
    } catch (err) {
      throw new Error(`seed ${SEED} iteration ${i}: ${body}`, { cause: err });
    }
  }
});
