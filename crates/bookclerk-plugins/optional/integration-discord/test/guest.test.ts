/**
 * The plugin's triggers, against a fake bot that reads every message with
 * the hosted bot's own parser, and the database test kit in every profile.
 */

import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { TEST_DATABASE_PROFILES } from "@bookclerk/plugin-sdk/testkit";
import type { HostWebSocket } from "@bookclerk/plugin-sdk/workerd";
import { BOT_HOST, sha256 } from "../src/connection.ts";
import { COVER_HOSTS, isDiscoverUrl, MAX_BOOKS, PING, PONG, write } from "../src/frames.ts";
import * as guest from "../src/guest.ts";
import { describe, GIVE_UP_MS, MAX_LOOKUPS, MAX_SENDS } from "../src/posts.ts";
import { selections } from "../src/selections.ts";
import {
  book,
  BOT,
  HASH,
  HostError,
  ID,
  NOW,
  world,
  UNKNOWN_MATCH,
  type FakeSocket,
  type World,
} from "./support.ts";

/** Two display axes with distinct values for a reader and the selected book. */
const RADAR = [
  { name: "Mystery", share: 0, bookShare: 640 },
  { name: "Science fiction", share: 1000, bookShare: 360 },
];

/**
 * Runs a test in a fresh world under every database profile.
 *
 * @param name - Test name.
 * @param run - The test.
 */
function each(name: string, run: (w: World, t: TestContext) => Promise<void>): void {
  for (const profile of TEST_DATABASE_PROFILES) {
    test(`${name} (${profile})`, async (t) => {
      t.mock.method(console, "warn", () => undefined);
      const w = await world(profile);
      try {
        await run(w, t);
      } finally {
        await w.close();
      }
    });
  }
}

/**
 * The newest socket.
 *
 * @param w - The world.
 * @returns The socket.
 */
function socketOf(w: World): FakeSocket {
  const socket = w.sockets.at(-1);
  assert.ok(socket);
  return socket;
}

/**
 * Lets the bot send a message.
 *
 * @param w - The world.
 * @param frame - The message.
 * @returns The last thing the plugin sent.
 */
async function bot(w: World, frame: object): Promise<unknown> {
  const socket = socketOf(w);
  await guest.onMessage(w.ctx, socket as unknown as HostWebSocket, JSON.stringify(frame));
  return socket.sent.at(-1);
}

/**
 * Asks a question and returns the answer.
 *
 * @param w - The world.
 * @param question - The question.
 * @param nonce - Its nonce.
 * @returns The `answer` of the reply.
 */
async function ask(w: World, question: object, nonce = "q1"): Promise<unknown> {
  const reply = await bot(w, { type: "ask", nonce, user: ID.user, question });
  assert.ok(typeof reply === "object" && reply !== null && "answer" in reply);
  assert.equal((reply as { nonce?: unknown }).nonce, nonce);
  return reply.answer;
}

each("registers once, connects, and keeps its secret to itself", async (w) => {
  assert.equal((await guest.health(w.ctx)).ok, false);
  await Promise.all([guest.start(w.state, w.ctx), guest.onSchedule(w.state, w.ctx)]);
  assert.equal(w.opened.length, 1);
  assert.equal((await guest.health(w.ctx)).ok, true);
  const signIn = await w.store.signIn();
  assert.ok(signIn);
  // Written down only in the form every log blanks.
  const [row] = (await w.ctx.db.prepare("SELECT header FROM discord_sign_in").all()).results ?? [];
  const value = `Bearer ${signIn.library}.${signIn.secret}`;
  assert.deepEqual(row?.["header"], { kind: "text", value });
  const hash = await sha256(signIn.secret);
  assert.deepEqual(w.registrations, [{ name: "Maple Street", secretHash: hash }]);
  assert.ok(BOT.parseRegistration(JSON.stringify(w.registrations[0])).ok);
  const [{ url, options } = { url: "", options: undefined }] = w.opened;
  assert.equal(url, `wss://${BOT_HOST}/v1/connect`);
  assert.deepEqual(options, {
    protocols: ["bookclerk-discord.v1"],
    headers: { Authorization: `Bearer ${signIn.library}.${signIn.secret}` },
  });
  const presented = new Headers(options?.headers).get("Authorization");
  // The ids here are stand-ins that only look like one of the bot's.
  const credential = BOT.parseCredential(
    presented?.replace(signIn.library, "A".repeat(22)) ?? null,
  );
  assert.equal(credential?.secret, signIn.secret);
  const socket = socketOf(w);
  assert.deepEqual(socket.heartbeat, { intervalMs: 300_000, message: PING, acks: [PONG] });
  assert.deepEqual(socket.sent[0], { type: "hello", name: "Maple Street" });

  // After a restart of the bot it signs in again as the same library.
  w.sockets.length = 0;
  await guest.onClose(w.state, w.ctx, 1006);
  assert.equal(w.registrations.length, 1);
  assert.equal(w.opened.length, 2);

  // Turned away: coming back at once would push another computer out.
  w.sockets.length = 0;
  await guest.onClose(w.state, w.ctx, 1008);
  assert.equal(w.opened.length, 2);
  await guest.onSchedule(w.state, w.ctx);
  assert.equal(w.opened.length, 3);
});

each("does not keep a connection it could not set up", async (w, t) => {
  t.mock.method(console, "warn", () => undefined);
  const made = w.ctx.sockets.connect;
  const sockets = {
    ...w.ctx.sockets,
    connect: async (...args: Parameters<typeof made>) => {
      const socket = await made(...args);
      socketOf(w).broken = new Error("gone");
      return socket;
    },
  };
  await guest.start(w.state, w.with({ sockets }));
  assert.equal(socketOf(w).closed, 1011);
});

each("tries again later when the bot cannot be reached", async (w, t) => {
  const warn = t.mock.method(console, "warn", () => undefined);
  w.refusals.push(new HostError("unavailable", "the server refused the socket with HTTP 503"));
  await guest.start(w.state, w.ctx);
  assert.equal(w.sockets.length, 0);
  assert.equal(warn.mock.callCount(), 1);
  const signIn = await w.store.signIn();
  assert.ok(signIn && !String(warn.mock.calls[0]?.arguments[0]).includes(signIn.secret));
  const down = w.with({ fetch: () => Promise.reject(new Error("no")) });
  await guest.onSchedule(w.state, down);
  assert.equal(w.sockets.length, 1);
  assert.equal(w.registrations.length, 1);
});

each("keeps nothing of a registration that failed", async (w) => {
  for (const [status, body] of [
    [503, "{}"],
    [201, "<html>"],
    [201, "null"],
    [201, '{"id":"short"}'],
    [201, " ".repeat(2000)],
  ] as const) {
    const ctx = w.with({ fetch: () => Promise.resolve(new Response(body, { status })) });
    await guest.start(w.state, ctx);
    assert.equal(await w.store.signIn(), undefined);
  }
  assert.equal(w.opened.length, 0);
});

each("registers again when the bot has forgotten the library", async (w) => {
  await guest.start(w.state, w.ctx);
  const before = await w.store.signIn();
  await w.store.addServer(ID.guild);
  w.sockets.length = 0;
  w.refusals.push(new HostError("unavailable", "the server refused the socket with HTTP 401"));
  await guest.onClose(w.state, w.ctx, 1006);
  const after = await w.store.signIn();
  assert.notEqual(after?.library, before?.library);
  assert.notEqual(after?.secret, before?.secret);
  assert.deepEqual(await w.store.servers(), []);
  assert.equal(w.sockets.length, 1);
});

each("signs in as one library from two computers", async (w) => {
  const mine = await w.store.keepSignIn({ library: "A", secret: "a" });
  assert.deepEqual(await w.store.keepSignIn({ library: "B", secret: "b" }), mine);
  await w.store.dropSignIn("B");
  assert.deepEqual(await w.store.signIn(), mine);
});

each("tells the bot the hash of a code, and only while it works", async (w) => {
  const made = { kind: "patron", codeHash: HASH, expiresAtUnixMs: NOW + 1 };
  await guest.onCode(w.state, w.ctx, made);
  const code = { type: "code", id: `c${HASH.slice(0, 31)}`, kind: "patron", hash: HASH };
  assert.deepEqual(socketOf(w).sent.at(-1), code);
  await guest.onCode(w.state, w.ctx, { ...made, kind: "library" });
  assert.deepEqual(socketOf(w).sent.at(-1), { ...code, kind: "server" });
  const count = socketOf(w).raw.length;
  for (const bad of [
    null,
    {},
    { ...made, kind: "other" },
    { ...made, codeHash: "x" },
    { ...made, expiresAtUnixMs: NOW },
    { ...made, expiresAtUnixMs: "soon" },
  ])
    await guest.onCode(w.state, w.ctx, bad);
  assert.equal(socketOf(w).raw.length, count);
  w.sockets.length = 0;
  w.refusals.push(new Error("down"));
  await assert.rejects(guest.onCode(w.state, w.ctx, made), /down/);
});

each("links a person by the code they confirmed", async (w) => {
  await guest.start(w.state, w.ctx);
  const link = { kind: "link", code: HASH, name: "  Robin \u202e\n🎧 " };
  assert.deepEqual(await ask(w, { kind: "search", query: "x" }), {
    kind: "refused",
    reason: "not_linked",
  });
  assert.deepEqual(await ask(w, link), { kind: "done" });
  const redeemed = { kind: "patron", codeHash: HASH, externalId: ID.user, label: "Robin 🎧" };
  assert.deepEqual(w.calls.at(-1), ["redeemCode", redeemed]);
  await ask(w, { ...link, name: "🎧".repeat(80) }, "q2");
  assert.equal((w.calls.at(-1)?.[1] as { label: string }).label, "🎧".repeat(32));
  await ask(w, { ...link, name: "\u200b" }, "q3");
  assert.equal((w.calls.at(-1)?.[1] as { label: string }).label, "Discord");

  // Too late: the bot did not link them, so the library must not either. The
  // link stays while one of the questions was in time, whichever it was.
  await bot(w, { type: "late", nonce: "q1" });
  await bot(w, { type: "late", nonce: "q3" });
  assert.ok(w.links.has(ID.user));
  await bot(w, { type: "late", nonce: "q2" });
  assert.ok(!w.links.has(ID.user));
  await bot(w, { type: "late", nonce: "q1" });
  assert.equal(w.calls.filter(([name]) => name === "unlink").length, 1);

  await ask(w, link, "q4");
  await bot(w, { type: "unlinked", user: ID.user });
  assert.ok(!w.links.has(ID.user));

  // The connection broke before the bot heard of it.
  socketOf(w).broken = new Error("closed");
  await assert.rejects(ask(w, link, "q5"), /closed/);
  assert.ok(!w.links.has(ID.user));

  // Whom the host refuses now is linked anew, and stays.
  const { patrons } = w.ctx;
  const refusing = { ...patrons, linked: () => Promise.reject(new HostError("forbidden")) };
  const frame = JSON.stringify({ type: "ask", nonce: "q6", user: ID.user, question: link });
  const ctx = w.with({ patrons: refusing as unknown as NonNullable<guest.Context["patrons"]> });
  await guest.onMessage(ctx, socketOf(w) as unknown as HostWebSocket, frame);
  await bot(w, { type: "late", nonce: "q6" });
  assert.ok(w.links.has(ID.user));
});

each("says why a code did not link", async (w) => {
  await guest.start(w.state, w.ctx);
  const failing = (error: Error): Partial<guest.Context> => ({
    patrons: {
      ...w.ctx.patrons,
      redeemCode: () => Promise.reject(error),
    } as unknown as NonNullable<guest.Context["patrons"]>,
  });
  const frame = JSON.stringify({
    type: "ask",
    nonce: "q",
    user: ID.user,
    question: { kind: "pair", code: HASH, guild: ID.guild },
  });
  for (const [error, reason] of [
    [new HostError("not_found"), "expired"],
    [new HostError("rate_limited"), "failed"],
    [new Error("?"), "failed"],
  ] as const) {
    const socket = socketOf(w);
    await guest.onMessage(w.with(failing(error)), socket as unknown as HostWebSocket, frame);
    assert.deepEqual(socket.sent.at(-1), {
      type: "answer",
      nonce: "q",
      answer: { kind: "refused", reason },
    });
  }
  assert.deepEqual(await w.store.servers(), []);
});

each("connects and disconnects a server", async (w) => {
  await guest.start(w.state, w.ctx);
  const pair = { kind: "pair", code: HASH, guild: ID.guild };
  assert.deepEqual(await ask(w, pair), { kind: "done" });
  assert.deepEqual(w.calls.at(-1), ["redeemCode", { kind: "library", codeHash: HASH }]);
  assert.deepEqual(await w.store.servers(), [ID.guild]);
  await bot(w, { type: "late", nonce: "q1" });
  assert.deepEqual(await w.store.servers(), []);
  await ask(w, pair, "q2");
  await bot(w, { type: "unpaired", guild: ID.guild });
  assert.deepEqual(await w.store.servers(), []);

  // Moved to another channel, too late: the bot still has the old one.
  await ask(w, pair, "q3");
  await ask(w, pair, "q4");
  await bot(w, { type: "late", nonce: "q4" });
  assert.deepEqual(await w.store.servers(), [ID.guild]);

  // What was agreed to before the server left does not keep it now.
  await bot(w, { type: "unpaired", guild: ID.guild });
  await ask(w, pair, "q5");
  await bot(w, { type: "late", nonce: "q5" });
  assert.deepEqual(await w.store.servers(), []);
});

each("searches as the patron, and shows the first matches", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  for (let n = 0; n < 13; n++)
    w.books.set(`e${String(n)}`, book(n, { title: ` T\n${"x".repeat(n * 40)}` }));
  const found = (await ask(w, { kind: "search", query: " dune\n" })) as {
    books: { title: string; authors: string[] }[];
    more: number;
  };
  assert.deepEqual(w.calls[0], ["search", { query: "dune", forPatron: "7", limit: 50 }]);
  assert.equal(found.books.length, 10);
  assert.equal(found.more, 3);
  assert.equal(found.books[0]?.title, "T");
  assert.deepEqual(found.books[0]?.authors, ["A, B"]);
  assert.ok(found.books.every((one) => one.title.length <= 200));
  const count = w.calls.length;
  assert.deepEqual(await ask(w, { kind: "search", query: "\u200b" }), {
    kind: "books",
    books: [],
    more: 0,
  });
  assert.equal(w.calls.length, count);
});

each("fits linked searches to the host's UTF-8 budget without splitting a character", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  for (const [input, query] of [
    ["a".repeat(500), "a".repeat(256)],
    ["é".repeat(130), "é".repeat(128)],
    ["海".repeat(100), "海".repeat(85)],
    ["x".repeat(252) + "🗺!", "x".repeat(252) + "🗺"],
    ["x".repeat(253) + "🗺!", "x".repeat(253)],
    ["  a\n\t" + "b".repeat(253) + " 海", "a " + "b".repeat(253)],
  ] as const) {
    const before = w.calls.length;
    await ask(w, { kind: "search", query: input });
    assert.deepEqual(w.calls[before], ["search", { query, forPatron: "7", limit: 50 }]);
    assert.ok(Buffer.byteLength(query, "utf8") <= 256);
  }
});

each("opens only a private search's first confirmed holding", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const description = "A true story. ".repeat(40).trim();
  const libraryUrl = "https://library.example.org/books/w1";
  const first = book(1, { description, libraryUrl });
  w.books.set("e1", first);
  w.books.set("e2", book(2, { description, libraryUrl: "https://library.example.org/books/w2" }));
  w.matches.set("Book 1", { ...UNKNOWN_MATCH, known: true, percent: 74, radar: RADAR });
  const search = { kind: "search", query: "book" };
  const personal = { ...search, withAccess: true };
  for (const withAccess of [undefined, false, "true", 1]) {
    await ask(w, { ...search, withAccess });
    const text = socketOf(w).raw.at(-1) ?? "";
    assert.match(text, /Book 1/);
    assert.doesNotMatch(text, /"held"|"libraryUrl"|library\.example/);
    assert.ok(!text.includes(description));
  }
  assert.ok(!w.calls.some(([name]) => name === "matches"));
  const { books } = (await ask(w, personal)) as {
    books: { held?: boolean; libraryUrl?: string; description: string; access?: unknown }[];
  };
  assert.deepEqual(books[0]?.access, { held: true, percent: 74, radar: RADAR });
  assert.equal(books[1]?.access, undefined);
  assert.equal(w.calls.filter(([name]) => name === "matches").length, 1);
  assert.equal(books[0]?.held, true);
  assert.equal(books[0]?.libraryUrl, libraryUrl);
  assert.equal(books[0]?.description, description);
  assert.equal(books[1]?.held, undefined);
  assert.equal(books[1]?.libraryUrl, undefined);
  assert.ok(books[1] && books[1].description.length <= 220);
  assert.ok(!socketOf(w).raw.at(-1)?.includes("/books/w2"));
  // A visible second holding cannot take the first result's place.
  w.books.set("e1", { ...first, held: false });
  await ask(w, personal);
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"held"|"libraryUrl"/);
  assert.equal(w.calls.filter(([name]) => name === "matches").length, 1);
});

each("withholds private search access after a mismatch or revocation", async (w, t) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  w.books.set("e1", book(1, { libraryUrl: "https://library.example.org/books/w1" }));
  const question = { kind: "search", query: "book", withAccess: true };
  const books = w.ctx.library?.books;
  assert.ok(books);
  const get = t.mock.method(books, "get", async () =>
    book(2, { libraryUrl: "https://library.example.org/books/w2" }),
  );
  await ask(w, question);
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"held"|"libraryUrl"|Book 2/);
  get.mock.mockImplementation(async () => {
    throw new HostError("forbidden");
  });
  assert.deepEqual(await ask(w, question), { kind: "refused", reason: "not_allowed" });
  get.mock.restore();
  const patrons = w.ctx.patrons;
  assert.ok(patrons);
  let reads = 0;
  t.mock.method(patrons, "linked", async () => (++reads === 1 ? "7" : undefined));
  assert.deepEqual(await ask(w, question), { kind: "refused", reason: "not_linked" });
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"held"|"libraryUrl"/);
});

each("binds fresh private details to this library, patron and Discord user", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const id = "7ea3c000-d059-4fe3-a038-1579f3cae6be";
  const libraryUrl = "https://library.example.org/books/" + id;
  const description = "A true story. ".repeat(40).trim();
  const saved = book(1, {
    workId: id,
    description,
    libraryUrl,
    seriesPosition: "1.5",
    names: [{ kind: "series", id: "s", name: "Tales" }],
  });
  w.books.set("e1", saved);
  const found = (await ask(w, { kind: "search", query: "book" })) as {
    books: { workId: string; description: string; formats: string[] }[];
  };
  const [row] = found.books;
  assert.ok(row);
  assert.equal(row.workId.length, 91);
  assert.ok(!JSON.stringify(found).includes(id));
  assert.ok(row.description.length <= 220);
  assert.deepEqual(row.formats, ["audio"]);
  const selection = { kind: "detail", workId: row.workId };
  const opened = await ask(w, selection);
  assert.deepEqual(opened, {
    kind: "books",
    more: 0,
    books: [
      {
        title: "Book 1",
        authors: [],
        description,
        series: "Tales",
        seriesPosition: "1.5",
        held: true,
        libraryUrl,
        formats: ["audio"],
      },
    ],
  });
  assert.deepEqual(w.calls.at(-2), ["get", { book: { workId: id }, forPatron: "7" }]);
  assert.deepEqual(w.calls.at(-1), [
    "matches",
    {
      patronId: "7",
      books: [{ title: "Book 1", authors: "", genres: "", description, series: "Tales" }],
      radarLimit: 6,
    },
  ]);
  const expired = await selections(w.store, NOW + 900_000, ID.user, "7");
  assert.equal(await expired?.open(row.workId), undefined);
  const other = await selections(w.store, NOW, "another", "7");
  assert.equal(await other?.open(row.workId), undefined);
  w.links.set(ID.user, "9");
  assert.deepEqual(await ask(w, selection), { kind: "refused", reason: "expired" });
  w.links.set(ID.user, "7");
  w.books.set("e1", { ...saved, held: false });
  assert.deepEqual(await ask(w, selection), { kind: "refused", reason: "not_allowed" });
  w.books.delete("e1");
  assert.deepEqual(await ask(w, selection), { kind: "refused", reason: "not_allowed" });
});

each("uses one held edition for a private taste match without asking stores", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const libraryUrl = "https://books.example.org/books/w1";
  const asin = "B00ABCDE01";
  w.books.set(
    "e1",
    book(1, {
      libraryUrl,
      genres: ["Mystery", "Fantasy"],
      editions: [
        { editionId: "p1", title: "Book 1", mediaKind: "print", isbn: "9780441172719" },
        { editionId: "a1", title: "Book 1", mediaKind: "audio", asin },
      ],
    }),
  );
  w.matches.set("Book 1", {
    ...UNKNOWN_MATCH,
    known: true,
    percent: 0,
    radar: RADAR,
    offers: [{ pluginKey: "p", priceCents: 1299, currency: "USD" }],
    discoverUrl: "https://books.example.org/books/audible/B00ABCDE01",
  });
  const { books } = (await ask(w, { kind: "search", query: "Book 1" })) as {
    books: { workId: string }[];
  };
  const detail = { kind: "detail", workId: books[0]?.workId };
  const opened = (await ask(w, detail)) as { books: { access?: unknown; libraryUrl?: string }[] };
  assert.equal(opened.books[0]?.libraryUrl, libraryUrl);
  assert.deepEqual(opened.books[0]?.access, { held: true, percent: 0, radar: RADAR });
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"offers"|"discoverUrl"|B00ABCDE01/);
  assert.deepEqual(w.calls.at(-1), [
    "matches",
    {
      patronId: "7",
      radarLimit: 6,
      books: [{ title: "Book 1", authors: "Ann Author", genres: "Mystery, Fantasy", asin }],
    },
  ]);
  const failing = (code: string) => ({
    ...w,
    ctx: w.with({
      discover: {
        matches: async () => {
          throw new HostError(code);
        },
      },
    }),
  });
  await ask(failing("rate_limited"), detail);
  assert.match(socketOf(w).raw.at(-1) ?? "", /"libraryUrl"/);
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"access"|"percent"|"radar"/);
  assert.deepEqual(await ask(failing("forbidden"), detail), {
    kind: "refused",
    reason: "not_allowed",
  });
});

each("reopens only the same private shelf entries, including books not yet held", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const id = "7ea3c000-d059-4fe3-a038-1579f3cae6be";
  const libraryUrl = "https://library.example.org/books/" + id;
  w.books.set("e1", book(1, { workId: id, description: "A true story.", libraryUrl }));
  const shelves = w.ctx.discover?.shelves;
  assert.ok(shelves);
  const url = "https://www.audible.com/pd/B00ABCDE01";
  const discoverUrl = "https://library.example.org/books/audible/B00ABCDE01";
  w.matches.set("Dune", {
    ...UNKNOWN_MATCH,
    discoverUrl,
    offers: [
      {
        pluginKey: "platform:bookclerk/source-audible",
        currency: "USD",
        priceCents: 999,
        audience: "member",
        url,
      },
    ],
  });
  let asin = "B00ABCDE01";
  const ctx = w.with({
    discover: {
      ...w.ctx.discover,
      shelves: {
        list: (patron) => shelves.list(patron),
        get: async () => ({
          books: [
            { title: "Book 1", workId: id, asin: "B000000007", narrators: "Reader", listings: [] },
            { title: "Dune", asin, narrators: "A reader", listings: [] },
            { title: "Another", isbn: "9780441172719", listings: [] },
          ],
        }),
      },
    },
  });
  const askShelf = async (question: object, desk = ctx) => {
    const text = JSON.stringify({ type: "ask", nonce: "q", user: ID.user, question });
    await guest.onMessage(desk, socketOf(w) as unknown as HostWebSocket, text);
    return (
      socketOf(w).sent.at(-1) as unknown as {
        answer: {
          books: {
            workId: string;
            libraryUrl?: string;
            access?: {
              discoverUrl?: string;
              wishlistId?: string;
              offers?: { url?: string; amount: number; audience: string }[];
            };
          }[];
        };
      }
    ).answer;
  };
  const list = await askShelf({ kind: "recommend" });
  assert.equal(list.books.length, 3);
  assert.ok(!JSON.stringify(list).includes(id));
  assert.doesNotMatch(
    JSON.stringify(list),
    /"libraryUrl"|"discoverUrl"|"offers"|"amount"|B00ABCDE01/,
  );
  assert.match(JSON.stringify(list), /A true story/);
  const open = (i: number) => askShelf({ kind: "detail", workId: list.books[i]?.workId });
  assert.equal((await open(0)).books[0]?.libraryUrl, libraryUrl);
  // An unavailable or mismatched holding cannot be treated as absent.
  const books = ctx.library?.books;
  assert.ok(books);
  const selected = { kind: "detail", workId: list.books[0]?.workId };
  const before = w.calls.filter(([name]) => name === "matches").length;
  for (const get of [
    async () => {
      throw new HostError("rate_limited");
    },
    async () => book(2, { workId: "other", held: false }),
    () => new Promise<never>(() => {}),
  ]) {
    assert.deepEqual(await askShelf(selected, { ...ctx, library: { books: { ...books, get } } }), {
      kind: "refused",
      reason: "failed",
    });
  }
  assert.deepEqual(await askShelf(selected, { ...ctx, library: {} }), {
    kind: "refused",
    reason: "failed",
  });
  assert.equal(w.calls.filter(([name]) => name === "matches").length, before);
  w.books.set("e1", book(1, { workId: id, held: false }));
  await open(0);
  assert.equal(w.calls.filter(([name]) => name === "matches").length, before + 1);
  const access = (await open(1)).books[0]?.access;
  assert.equal(access?.discoverUrl, discoverUrl);
  const quote = access?.offers?.[0];
  assert.equal(quote?.url, url);
  assert.equal(quote?.audience, "member");
  assert.equal(quote?.amount, 999);
  assert.equal((await open(2)).books[0]?.access, undefined);
  const enabled = { ...ctx, addWish: async () => "saved" as const };
  for (const index of [1, 2]) {
    const detail = await askShelf({ kind: "detail", workId: list.books[index]?.workId }, enabled);
    assert.ok(detail.books[0]?.access?.wishlistId);
  }
  assert.deepEqual(w.calls.at(-1), [
    "matches",
    {
      patronId: "7",
      radarLimit: 6,
      books: [{ title: "Another", isbn: "9780441172719" }],
    },
  ]);
  asin = "B00ABCDE02";
  assert.deepEqual(await open(1), { kind: "refused", reason: "expired" });
  w.links.set(ID.user, "9");
  assert.deepEqual(await open(0), { kind: "refused", reason: "expired" });
});

each("recommends each book once, from the first shelves that hold any", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const { books } = (await ask(w, { kind: "recommend" })) as { books: { title: string }[] };
  assert.deepEqual(
    w.calls.filter(([name]) => name === "shelf").map(([, id]) => id),
    ["s1", "s2"],
  );
  const titles = books.map((one) => one.title);
  assert.equal(titles.length, 10);
  assert.deepEqual(titles.slice(0, 4), ["Everywhere", "s1 1", "s2 1", "s2 2"]);
  assert.equal(new Set(titles).size, 10);

  // A shelf that ended since is passed over, and what was found counts.
  const shelves = (failing: string, error: Error): Partial<guest.Context> => {
    const real = w.ctx.discover?.shelves;
    assert.ok(real);
    const get: typeof real.get = (params) =>
      params.shelfId === failing ? Promise.reject(error) : real.get(params);
    return { discover: { shelves: { list: (id) => real.list(id), get } } };
  };
  const recommended = async (change: Partial<guest.Context>): Promise<unknown> => {
    const question = { kind: "recommend" };
    const text = JSON.stringify({ type: "ask", nonce: "q", user: ID.user, question });
    await guest.onMessage(w.with(change), socketOf(w) as unknown as HostWebSocket, text);
    const { answer } = socketOf(w).sent.at(-1) as unknown as { answer: Record<string, unknown> };
    return Array.isArray(answer["books"]) ? answer["books"].length : answer["reason"];
  };
  assert.equal(await recommended(shelves("s1", new HostError("not_found"))), 10);
  assert.equal(await recommended(shelves("s2", new HostError("rate_limited"))), 2);
  assert.equal(await recommended(shelves("s1", new HostError("rate_limited"))), "failed");
});

each("refuses what an administrator or the host does not allow", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const socket = socketOf(w);
  const asked = async (kind: string, change: Partial<guest.Context>): Promise<unknown> => {
    const question = { kind, query: "dune" };
    const text = JSON.stringify({ type: "ask", nonce: "q", user: ID.user, question });
    await guest.onMessage(w.with(change), socket as unknown as HostWebSocket, text);
    return (socket.sent.at(-1) as unknown as { answer: { reason: string } }).answer.reason;
  };
  const search = (error: Error): Partial<guest.Context> => ({
    library: { books: { search: () => Promise.reject(error) } } as unknown as NonNullable<
      guest.Context["library"]
    >,
  });
  assert.equal(await asked("recommend", { discover: undefined }), "not_allowed");
  assert.equal(await asked("search", { library: undefined }), "failed");
  assert.equal(await asked("search", { patrons: undefined }), "not_linked");
  assert.equal(await asked("search", search(new HostError("forbidden"))), "not_allowed");
  assert.equal(await asked("search", search(new HostError("unavailable", "dune"))), "failed");
});

each("posts what is new once, together, with what is known of each book", async (w) => {
  await guest.start(w.state, w.ctx);
  await w.store.addServer(ID.guild);
  await w.store.addServer("300000000000000002");
  const [edition] = book(1).editions;
  assert.ok(edition);
  w.books.set(
    "e1",
    book(1, {
      seriesPosition: "2",
      names: [
        { kind: "author", id: "a", name: "Ann Author" },
        { kind: "narrator", id: "n", name: "Nat Narrator" },
        { kind: "series", id: "s", name: "Tides" },
      ],
      editions: [
        { ...edition, editionId: "other", durationMinutes: 1 },
        {
          ...edition,
          durationMinutes: 682,
          coverUrl: "https://m.media-amazon.com/images/I/a.jpg",
        },
      ],
    }),
  );
  // Another edition of the same work, and one that is gone again.
  w.books.set("e1b", book(1));
  for (const editionId of ["e1", "e1", "e1b", "gone"]) await guest.onAcquired(w.ctx, { editionId });
  await guest.onAcquired(w.ctx, null);
  await guest.onSchedule(w.state, w.ctx);
  const posts = socketOf(w).sent.slice(2) as unknown as { id: string; guild: string }[];
  assert.equal(posts.length, 2);
  assert.deepEqual(new Set(posts.map((post) => post.guild)).size, 2);
  assert.deepEqual(posts[0], {
    type: "added",
    id: posts[0]?.id,
    guild: posts[0]?.guild,
    books: [
      {
        title: "Book 1",
        authors: ["Ann Author"],
        narrators: ["Nat Narrator"],
        series: "Tides 2",
        minutes: 682,
        cover: "https://m.media-amazon.com/images/I/a.jpg",
      },
    ],
    more: 0,
  });
  await bot(w, { type: "done", id: posts[0]?.id });
  await bot(w, { type: "refused", id: posts[1]?.id, reason: "later" });

  // Only what is not confirmed goes out again, under its old id.
  await guest.onSchedule(w.state, w.ctx);
  assert.deepEqual(socketOf(w).sent.slice(4), [posts[1]]);
  await bot(w, { type: "refused", id: posts[1]?.id, reason: "not_paired" });
  assert.equal((await w.store.servers()).length, 1);

  // Downloaded once more later: nothing new to say.
  await guest.onAcquired(w.ctx, { editionId: "e1" });
  await guest.onSchedule(w.state, w.ctx);
  assert.equal(socketOf(w).sent.length, 5);
});

each("counts what does not fit in the post of a big import", async (w) => {
  await guest.start(w.state, w.ctx);
  await w.store.addServer(ID.guild);
  const total = MAX_LOOKUPS + 25;
  const long = "\u00e9".repeat(900);
  for (let n = 0; n < total; n++) {
    const id = String(n).padStart(3, "0");
    const names = Array.from({ length: 12 }, (_, at) => ({
      kind: at % 2 === 0 ? ("author" as const) : ("narrator" as const),
      id: String(at),
      name: long,
    }));
    w.books.set(`e${id}`, book(n, { title: long, names }));
    await guest.onAcquired(w.ctx, { editionId: `e${id}` });
  }
  await guest.onSchedule(w.state, w.ctx);
  const post = socketOf(w).sent.at(-1) as unknown as {
    type: string;
    books: unknown[];
    more: number;
  };
  assert.equal(post.type, "added");
  // Not even ten of these fit in one message.
  assert.ok(post.books.length > 1 && post.books.length < MAX_BOOKS);
  assert.equal(post.books.length + post.more, total);
  assert.equal(w.calls.filter(([name]) => name === "get").length, MAX_LOOKUPS);
  assert.deepEqual(await w.store.fresh(), []);
});

each("posts to every server it can have, however long the names are", async (w) => {
  await guest.start(w.state, w.ctx);
  const guilds = Array.from({ length: 10 }, (_, at) => `3000000000000000${String(at + 10)}`);
  for (const guild of guilds) await w.store.addServer(guild);
  // Three bytes each in the database.
  const title = "書".repeat(200);
  const names = Array.from({ length: 5 }, (_, at) => ({
    kind: "author" as const,
    id: String(at),
    name: `${String(at)}${title}`,
  }));
  for (let n = 0; n < MAX_BOOKS; n++) {
    w.books.set(`e${String(n)}`, book(n, { title: `${String(n)}${title}`, names }));
    await guest.onAcquired(w.ctx, { editionId: `e${String(n)}` });
  }
  await guest.onSchedule(w.state, w.ctx);
  const sent = socketOf(w).sent.slice(2) as unknown as { guild: string; books: unknown[] }[];
  assert.deepEqual(sent.map((post) => post.guild).sort(), guilds);
  assert.ok(sent.every((post) => post.books.length === MAX_BOOKS));
  assert.deepEqual(await w.store.fresh(), []);
});

each("sends nothing of a round that did not finish", async (w) => {
  await guest.start(w.state, w.ctx);
  const post = { id: "p1", guild: ID.guild, body: "x".repeat(10) };
  // The second is no text a database takes, so the round stops there.
  const broken = { id: "p2", guild: ID.guild, body: undefined as unknown as string };
  await assert.rejects(w.store.queue([], ["w1"], [post, broken], NOW));
  assert.deepEqual(await w.store.posts(9), []);
  assert.equal(await w.store.announced("w1"), false);
  await w.store.queue([], ["w1"], [{ ...post, id: "p3" }], NOW);
  assert.deepEqual(await w.store.posts(9), [{ ...post, id: "p3" }]);
});

test("an answer names as many books as fit", () => {
  const title = '"'.repeat(200);
  const authors = Array.from({ length: 5 }, () => title);
  const books = Array.from({ length: MAX_BOOKS }, () => ({ title, authors }));
  const text = write({ type: "answer", nonce: "n1", answer: { kind: "books", books, more: 3 } });
  const read = BOT.parseFrame(text) as unknown as { answer: { books: unknown[]; more: number } };
  assert.ok(read.answer.books.length > 1 && read.answer.books.length < MAX_BOOKS);
  assert.equal(read.answer.books.length + read.answer.more, MAX_BOOKS + 3);
});

each("posts nothing unless asked to, and nothing old when that changes", async (w) => {
  const off = w.with({ settings: { libraryName: "L", postNewBooks: false } });
  await guest.start(w.state, off);
  await w.store.addServer(ID.guild);
  w.books.set("e1", book(1));
  await guest.onAcquired(off, { editionId: "e1" });
  assert.deepEqual(await w.store.fresh(), []);
  await guest.onAcquired(w.ctx, { editionId: "e1" });
  await guest.onSchedule(w.state, off);
  await guest.onSchedule(w.state, w.ctx);
  assert.ok(socketOf(w).sent.every((frame) => frame?.type === "hello"));

  // No server yet: what came before it was connected is not posted later.
  await w.store.dropServer(ID.guild);
  await guest.onAcquired(w.ctx, { editionId: "e1" });
  await guest.onSchedule(w.state, w.ctx);
  assert.deepEqual(await w.store.fresh(), []);
});

each("keeps new books while the library cannot say what they are", async (w) => {
  await guest.start(w.state, w.ctx);
  await w.store.addServer(ID.guild);
  w.books.set("e1", new HostError("unavailable"));
  await guest.onAcquired(w.ctx, { editionId: "e1" });
  await assert.rejects(guest.onSchedule(w.state, w.ctx), { code: "unavailable" });
  assert.deepEqual(await w.store.fresh(), ["e1"]);
  // Discord does not lose the library over it.
  w.sockets.length = 0;
  await assert.rejects(guest.onSchedule(w.state, w.ctx), { code: "unavailable" });
  assert.equal(w.sockets.length, 1);
});

each("looks at every new book, also after many that were posted before", async (w) => {
  await guest.start(w.state, w.ctx);
  await w.store.addServer(ID.guild);
  const acquire = async (from: number, count: number): Promise<void> => {
    for (let n = from; n < from + count; n++) {
      w.books.set(`e${String(n)}`, book(n));
      await guest.onAcquired(w.ctx, { editionId: `e${String(n)}` });
    }
  };
  await acquire(100, MAX_LOOKUPS);
  await guest.onSchedule(w.state, w.ctx);
  const [first] = await w.store.posts(1);
  await bot(w, { type: "done", id: first?.id });
  const { length } = socketOf(w).sent;
  await acquire(100, MAX_LOOKUPS);
  await acquire(200, 1);
  await guest.onSchedule(w.state, w.ctx);
  assert.deepEqual(await w.store.fresh(), ["e200"]);
  await guest.onSchedule(w.state, w.ctx);
  const posts = socketOf(w).sent.slice(length) as unknown as { books: { title: string }[] }[];
  assert.deepEqual(
    posts.map((post) => post.books[0]?.title),
    ["Book 200"],
  );
});

test("sends no private cover address to the bot", () => {
  assert.deepEqual(COVER_HOSTS, BOT.COVER_HOSTS);
  const [edition] = book(1).editions;
  assert.ok(edition);
  for (const coverUrl of [
    "https://media.home.example/a.jpg?token=abc",
    "https://covers.libro.fm/a.jpg?token=abc",
    "https://covers.libro.fm.home.example/a.jpg",
    `https://covers.libro.fm/${"a".repeat(500)}`,
  ])
    assert.ok(!("cover" in describe(book(1, { editions: [{ ...edition, coverUrl }] }), "e1")));
});

each("lets a server that refuses its posts hold up no other", async (w) => {
  await guest.start(w.state, w.ctx);
  await w.store.queue(
    [],
    [],
    Array.from({ length: MAX_SENDS + 1 }, (_, at) => ({
      id: `p${String(at).padStart(2, "0")}`,
      guild: at < MAX_SENDS ? ID.guild : "300000000000000002",
      body: write({ type: "added", id: `p${String(at)}`, guild: ID.guild, books: [], more: 0 }),
    })),
    NOW,
  );
  await guest.onSchedule(w.state, w.ctx);
  assert.equal(socketOf(w).raw.length, 2 + MAX_SENDS);
  await guest.onSchedule(w.state, w.with({ now: () => NOW + 900_000 }));
  assert.match(socketOf(w).raw[2 + MAX_SENDS] ?? "", new RegExp(`"p${String(MAX_SENDS)}"`));
});

each("gives a post up after a day", async (w) => {
  await guest.start(w.state, w.ctx);
  await w.store.addServer(ID.guild);
  w.books.set("e1", book(1));
  await guest.onAcquired(w.ctx, { editionId: "e1" });
  await guest.onSchedule(w.state, w.ctx);
  const [post] = await w.store.posts(1);
  await bot(w, { type: "refused", id: post?.id, reason: "forbidden" });
  await bot(w, { type: "refused", id: post?.id, reason: "code" });
  await bot(w, { type: "refused", id: "unknown", reason: "not_paired" });
  assert.equal((await w.store.posts(9)).length, 1);
  await guest.onSchedule(w.state, w.with({ now: () => NOW + GIVE_UP_MS + 1 }));
  assert.deepEqual(await w.store.posts(9), []);
});

each("ignores what it cannot read", async (w, t) => {
  const warn = t.mock.method(console, "warn", () => undefined);
  await guest.start(w.state, w.ctx);
  const socket = socketOf(w) as unknown as HostWebSocket;
  await guest.onMessage(w.ctx, socket, "{");
  await guest.onMessage(w.ctx, socket, new ArrayBuffer(2));
  await bot(w, { type: "unreadable" });
  assert.equal(warn.mock.callCount(), 1);
  assert.equal(socketOf(w).raw.length, 2);
});

each("tells a club roughly what a linked person would like", async (w) => {
  await guest.start(w.state, w.ctx);
  const books = ["Likely", "Fair", "Low", "Unlikely", "New"].map((title) => ({ title }));
  const question = { kind: "tastes", books };
  assert.deepEqual(await ask(w, question), { kind: "refused", reason: "not_linked" });
  w.links.set(ID.user, "7");
  const offers = [{ pluginKey: "p", priceCents: 1, currency: "USD" }];
  for (const [title, percent] of [
    ["Likely", 80],
    ["Fair", 79],
    ["Low", 40],
    ["Unlikely", 39],
  ] as const)
    w.matches.set(title, {
      ...UNKNOWN_MATCH,
      known: true,
      percent,
      held: true,
      offers,
      radar: RADAR,
    });
  // Words and nothing else: not the match, not what the library has.
  assert.deepEqual(await ask(w, question), {
    kind: "tastes",
    books: ["likely", "neutral", "neutral", "unlikely", "unknown"],
  });
  assert.deepEqual(w.calls.at(-1), ["matches", { patronId: "7", books }]);
});

each("tells a person how one book suits them", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const book_ = { title: "Dune", authors: "Frank Herbert", isbn: "9780441172719" };
  const question = { kind: "suits", book: book_ };
  assert.deepEqual(await ask(w, question), { kind: "suits", held: false });
  const query = { patronId: "7", books: [book_], withOffers: true, radarLimit: 6 };
  assert.deepEqual(w.calls.at(-1), ["matches", query]);
  const url = "https://shop.example/dune";
  const sampleUrl = "https://cdn.example/dune.mp3";
  const offers = [{ pluginKey: "p", priceCents: 1299, currency: "USD", url }];
  const match = { known: true, percent: 82, held: false, offers, sampleUrl, radar: RADAR };
  w.matches.set("Dune", match);
  const price = { amount: 1299, currency: "USD", url };
  const said = { kind: "suits", percent: 82, held: false, price, sample: sampleUrl, radar: RADAR };
  assert.deepEqual(await ask(w, question), said);
  const { price: _, ...owned } = said;
  w.matches.set("Dune", { ...match, held: true });
  assert.deepEqual(await ask(w, question), { ...owned, held: true });
  w.matches.set("Dune", { ...match, sampleUrl: `https://cdn.example/${"x".repeat(600)}` });
  const { sample: __, ...silent } = said;
  assert.deepEqual(await ask(w, question), silent);
});

each("keeps only a known private score with a complete bounded radar", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const question = { kind: "suits", book: { title: "Dune", format: "print" } };
  const known = { ...UNKNOWN_MATCH, known: true, percent: 100 };
  const plain = { kind: "suits", held: false };
  const axis = { name: "é".repeat(32), share: 600, bookShare: 1000 };
  const six = Array.from({ length: 6 }, (_, n) =>
    n ? { ...axis, name: "Axis " + String(n) } : axis,
  );
  w.matches.set("Dune", { ...known, radar: six });
  assert.deepEqual(await ask(w, question), { ...plain, percent: 100, radar: six });
  for (const radar of [
    [],
    [...six, axis],
    [{ ...axis, name: "" }],
    [{ ...axis, name: "\tMystery" }],
    [{ ...axis, name: "Mystery\u2067" }],
    [{ ...axis, name: axis.name + "a" }],
    [axis, { ...axis, share: -1 }],
    [{ ...axis, bookShare: 1001 }],
    [{ ...axis, bookShare: 3.5 }],
  ]) {
    w.matches.set("Dune", { ...known, radar });
    await ask(w, question);
    assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"radar"/);
    assert.match(socketOf(w).raw.at(-1) ?? "", /"percent":100/);
  }
  for (const incomplete of [
    { known: false },
    { percent: -1 },
    { percent: 101 },
    { percent: 1.5 },
  ]) {
    w.matches.set("Dune", { ...known, radar: RADAR, ...incomplete });
    assert.deepEqual(await ask(w, question), plain);
    assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /"radar"|"percent"/);
  }
});

test("accepts only public Discover book pages for a store and product pair", () => {
  const origin = "https://books.example.org";
  const path = "/books/source-audio/Book_01";
  assert.ok(isDiscoverUrl(origin + path));
  for (const candidate of [
    origin + "/books/w1",
    origin + path + "/extra",
    origin + path + "?ticket=abc",
    origin + path + "#session",
    origin + path + "%2Fextra",
    origin + path + "x".repeat(128),
    origin + "/books/" + "a".repeat(129) + "/id",
    "https://patron:secret@books.example.org" + path,
    "https://library.example" + path,
    "https://library.home" + path,
    "https://127.0.0.1" + path,
    "http://books.example.org" + path,
  ])
    assert.equal(isDiscoverUrl(candidate), false, candidate);
});

each("keeps prices edition-specific and suppresses stale offers on a holding", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const question = { kind: "suits", book: { title: "Dune", format: "audio", asin: "B00ABCDE01" } };
  const url = "https://www.audible.com/pd/B00ABCDE01";
  const libraryUrl = "https://library.example.org/books/w1";
  const discoverUrl = "https://library.example.org/books/audible/B00ABCDE01";
  const offer = {
    pluginKey: "platform:bookclerk/source-audible",
    currency: "USD",
    priceCents: 999,
    url,
  };
  const offers = [
    { ...offer, audience: "member", credits: 1 },
    { ...offer, audience: "public", priceCents: 1599 },
  ];
  w.matches.set("Dune", { ...UNKNOWN_MATCH, offers, libraryUrl, discoverUrl });
  const price = { amount: 999, currency: "USD", url };
  assert.deepEqual(await ask(w, question), {
    kind: "suits",
    held: false,
    discoverUrl,
    price,
    offers: [
      { ...price, store: "audible", audience: "member", credits: 1 },
      { ...price, store: "audible", audience: "public", amount: 1599 },
    ],
  });
  assert.deepEqual(await ask(w, { kind: "suits", book: { ...question.book, format: "print" } }), {
    kind: "suits",
    held: false,
  });
  w.matches.set("Dune", { ...UNKNOWN_MATCH, offers, held: true, libraryUrl, discoverUrl });
  assert.deepEqual(await ask(w, question), { kind: "suits", held: true, libraryUrl });
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /discoverUrl|offers/);
  w.matches.set("Dune", { ...UNKNOWN_MATCH, discoverUrl });
  assert.deepEqual(await ask(w, question), { kind: "suits", held: false, discoverUrl });
  w.matches.set("Dune", { ...UNKNOWN_MATCH, discoverUrl: libraryUrl });
  assert.deepEqual(await ask(w, question), { kind: "suits", held: false });
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /discoverUrl/);
  w.matches.set("Dune", {
    ...UNKNOWN_MATCH,
    offers,
    held: true,
    libraryUrl: "https://library.home/books/w1?token=abc",
  });
  assert.deepEqual(await ask(w, question), { kind: "suits", held: true });
});

each("pairs the compact price with its store and keeps other currencies separate", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const question = { kind: "suits", book: { title: "Dune", format: "audio", asin: "B00ABCDE01" } };
  const url = "https://store.example.org/books/123";
  const offer = {
    pluginKey: "platform:bookclerk/source-audible",
    currency: "USD",
    audience: "member",
    priceCents: 999,
  };
  w.matches.set("Dune", {
    ...UNKNOWN_MATCH,
    offers: [
      offer,
      { ...offer, priceCents: 250, currency: "EUR" },
      {
        ...offer,
        priceCents: 750,
        audience: "public",
        url,
        pluginKey: "platform:bookclerk/source-store",
      },
    ],
  });
  const price = { amount: 750, currency: "USD", url };
  assert.deepEqual(await ask(w, question), {
    kind: "suits",
    held: false,
    price,
    offers: [
      { amount: 999, currency: "USD", store: "audible", audience: "member" },
      { amount: 250, currency: "EUR", store: "audible", audience: "member" },
      { ...price, store: "store", audience: "public" },
    ],
  });
});

each("adds only the private matched edition to this reader's wishlist", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const writes: unknown[] = [];
  const enabled = {
    ...w,
    ctx: w.with({
      addWish: async (edit) => {
        writes.push(edit);
        return writes.length % 2 ? "saved" : "unchanged";
      },
    }),
  };
  const asin = "B00ABCDE01";
  const isbn = "9780441172719";
  for (const edition of [
    { asin, isbn, format: "audio" },
    { asin, format: "audio" },
    { isbn, format: "ebook" },
    { isbn: "080442957X", format: "print" },
  ]) {
    const book = { title: "Dune", ...edition };
    const { wishlistId } = (await ask(enabled, { kind: "suits", book })) as { wishlistId: string };
    assert.match(wishlistId, /^[A-Za-z0-9_-]{44,91}$/);
    assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /9780441172719|B00ABCDE01|080442957X/);
    if (edition.format !== "audio")
      assert.deepEqual(w.calls.at(-1), [
        "matches",
        { patronId: "7", books: [book], radarLimit: 6 },
      ]);
    const prior = writes.length;
    for (const click of [1, 2]) {
      const wish = { kind: "wish", wishlistId, patronId: "8", book: { asin: "B00WRONG01" } };
      assert.deepEqual(await ask(enabled, wish), { kind: "done" });
      assert.deepEqual(w.calls.at(-1), [
        "matches",
        {
          patronId: "7",
          books: [
            ...(edition.asin ? [{ title: asin, asin }] : []),
            ...(edition.isbn ? [{ title: edition.isbn, isbn: edition.isbn }] : []),
          ],
        },
      ]);
      assert.equal(writes.length, prior + click);
      assert.deepEqual(writes.at(-1), {
        patronId: "7",
        book: edition.asin ? { asin } : { isbn: edition.isbn },
      });
    }
  }
});

each("refuses stale, disallowed or re-linked wishlist changes", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  let writes = 0;
  const enabled = {
    ...w,
    ctx: w.with({
      addWish: async () => {
        writes++;
        return "saved";
      },
    }),
  };
  const asin = "B00ABCDE01";
  const isbn = "9780441172719";
  const quote = { kind: "suits", book: { title: "Dune", format: "audio", asin, isbn } };
  const denied = { kind: "refused", reason: "not_allowed" };
  const expired = { kind: "refused", reason: "expired" };
  // Without a grant, valid identifier, or unheld match no write control leaves the guest.
  assert.deepEqual(await ask(w, quote), { kind: "suits", held: false });
  for (const ids of [{}, { asin: "short" }, { isbn: "9780441172710" }, { isbn: "0804429571" }]) {
    assert.deepEqual(await ask(enabled, { kind: "suits", book: { title: "Dune", ...ids } }), {
      kind: "suits",
      held: false,
    });
    assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /wishlistId/);
  }
  w.matches.set("Dune", { ...UNKNOWN_MATCH, held: true });
  assert.deepEqual(await ask(enabled, quote), { kind: "suits", held: true });
  assert.doesNotMatch(socketOf(w).raw.at(-1) ?? "", /wishlistId/);
  w.matches.clear();
  const { wishlistId } = (await ask(enabled, quote)) as { wishlistId: string };
  const wish = { kind: "wish", wishlistId };
  assert.deepEqual(await ask(w, wish), denied);
  assert.deepEqual(
    await ask({ ...w, ctx: { ...enabled.ctx, now: () => NOW + 900_000 } }, wish),
    expired,
  );
  for (const purpose of ["book", "shelf", "wish"] as const) {
    const reader = await selections(w.store, NOW, ID.user, "7", purpose);
    assert.ok(reader);
    const invalid = await reader.seal(purpose === "wish" ? "bad_id" : asin + "_" + isbn);
    assert.deepEqual(await ask(enabled, { kind: "wish", wishlistId: invalid }), expired);
  }
  w.links.set(ID.user, "8");
  assert.deepEqual(await ask(enabled, wish), expired);
  w.links.set(ID.user, "7");
  for (const id of [asin, isbn]) {
    w.matches.set(id, { ...UNKNOWN_MATCH, held: true });
    assert.deepEqual(await ask(enabled, wish), denied);
    w.matches.clear();
  }
  const unlinked = {
    ...w,
    ctx: {
      ...enabled.ctx,
      discover: {
        matches: async () => {
          w.links.delete(ID.user);
          return [UNKNOWN_MATCH, UNKNOWN_MATCH];
        },
      },
    },
  };
  assert.deepEqual(await ask(unlinked, wish), { kind: "refused", reason: "not_linked" });
  assert.equal(writes, 0);
});

each("confirms a completed wishlist change when the reader unlinks during the write", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  let writes = 0;
  const enabled = {
    ...w,
    ctx: w.with({
      addWish: async (edit) => {
        assert.deepEqual(edit, { patronId: "7", book: { asin: "B00ABCDE01" } });
        writes++;
        w.links.delete(ID.user);
        return "saved";
      },
    }),
  };
  const { wishlistId } = (await ask(enabled, {
    kind: "suits",
    book: { title: "Dune", format: "audio", asin: "B00ABCDE01" },
  })) as { wishlistId: string };
  const wish = { kind: "wish", wishlistId };
  assert.deepEqual(await ask(enabled, wish), { kind: "done" });
  assert.deepEqual(await ask(enabled, wish), { kind: "refused", reason: "not_linked" });
  assert.equal(writes, 1);
});

each("drops an answer if another patron took the link during a lookup", async (w, t) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const patrons = w.ctx.patrons;
  assert.ok(patrons);
  let reads = 0;
  t.mock.method(patrons, "linked", async () => (++reads === 1 ? "7" : "8"));
  w.matches.set("Private", {
    ...UNKNOWN_MATCH,
    held: true,
    libraryUrl: "https://books.example.org/books/w1",
  });
  assert.deepEqual(
    await ask(w, { kind: "suits", book: { title: "Private", asin: "B00PRIVATE" } }),
    { kind: "refused", reason: "not_linked" },
  );
});

each("leaves the price out when the stores are slow", async (w, t) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  w.matches.set("Slow", {
    ...UNKNOWN_MATCH,
    known: true,
    percent: 82,
    radar: RADAR,
    discoverUrl: "https://books.example.org/books/audible/B00ABCDE01",
    offers: [
      {
        pluginKey: "platform:bookclerk/source-audible",
        currency: "USD",
        audience: "member",
        priceCents: 999,
      },
    ],
  });
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const answer = ask(w, {
    kind: "suits",
    book: { title: "Slow", format: "audio", asin: "B00ABCDE01" },
  });
  while (w.calls.at(-1)?.[0] !== "matches") await new Promise(setImmediate);
  t.mock.timers.tick(5000);
  assert.deepEqual(await answer, { kind: "suits", percent: 82, held: false, radar: RADAR });
  assert.deepEqual(w.calls.at(-1), [
    "matches",
    {
      patronId: "7",
      books: [{ title: "Slow", format: "audio", asin: "B00ABCDE01" }],
      radarLimit: 6,
    },
  ]);
});

each("says nothing of tastes when that was not approved", async (w) => {
  await guest.start(w.state, w.ctx);
  w.links.set(ID.user, "7");
  const { matches: _, ...discover } = w.ctx.discover ?? {};
  const book_ = { title: "Dune" };
  for (const question of [
    { kind: "tastes", books: [book_] },
    { kind: "suits", book: book_ },
  ]) {
    const frame = { type: "ask", nonce: "q1", user: ID.user, question };
    const ctx = w.with({ discover });
    const socket = socketOf(w);
    await guest.onMessage(ctx, socket as unknown as HostWebSocket, JSON.stringify(frame));
    const answer = { kind: "refused", reason: "not_allowed" };
    assert.deepEqual(socket.sent.at(-1), { type: "answer", nonce: "q1", answer });
  }
});
