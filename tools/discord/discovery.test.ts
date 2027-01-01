// Signed interaction tests for private help, catalog and library detail controls.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";

import { CLUB_TEXT, TEXT } from "./render.ts";
import type { Routing } from "./routing.ts";
import {
  buttonUrls,
  emptyRouting,
  FakeLibrary,
  fakeDiscord,
  ID,
  interact,
  link,
  testEnv,
  type,
  type DiscordCall,
} from "./test-support/bot.ts";

/** Catalog id shared by the public result and private selection. */
const work = "W" + "0".repeat(26);
/** A plugin-issued handle in a private library result. */
const handle = "k".repeat(91);
/** A library whose administrator enabled public patron links. */
const libraryUrl = "https://books.example.org/books/one";
/** A book with two different editions and an older audio-only identifier. */
const book = {
  id: work,
  title: "North",
  authors: ["Alice"],
  audio: true,
  asin: "B000000001",
  isbn: "9780441172719",
  editions: [
    { format: "ebook", isbn: "9780261102217" },
    { format: "audio", asin: "B000000001" },
  ],
  series: [{ name: "Compass", place: "1.5" }],
  genres: ["Adventure"],
  description: "A mountain journey.",
};
/** Catalog responses for the public routes. */
const env = testEnv({
  CATALOG: {
    suggest: async () => ({ ok: true, value: [] }),
    find: async () => ({ ok: true, value: [] }),
    search: async () => ({ ok: true, value: { books: [{ ...book, score: 0.8 }], meaning: true } }),
    books: async () => ({ ok: true, value: [book] }),
  },
});
/** The deferred private acknowledgment. */
const deferred = { type: 5, data: { flags: 64 } };
/** Linked users in the current test. */
let routing: Routing;
/** Calls to Discord in the current test. */
let calls: DiscordCall[];
beforeEach(async () => {
  routing = await emptyRouting();
  calls = fakeDiscord();
});
afterEach(() => {
  vi.unstubAllGlobals();
});

/** A signed modal submission, including its label wrapper. */
function submit(form: string, value: string) {
  return interact(
    5,
    {
      custom_id: "prompt:" + form,
      components: [{ type: 18, component: { type: 4, custom_id: "query", value } }],
    },
    {},
    env,
  );
}

/** The last answer in either text or embed mode. */
function last() {
  return JSON.stringify(calls.at(-1)?.body ?? {});
}

describe("private discovery controls", () => {
  it("updates the original help post and opens a labeled input for each action", async () => {
    const start = await type("help");
    assert.equal(start.data?.flags, 64);
    assert.match(JSON.stringify(start), /form:podcasts/);
    for (const topic of ["account", "server", "club", "books", "podcasts"]) {
      const selected = await interact(3, { custom_id: "help", values: [topic] });
      assert.equal(selected.type, 7);
      assert.equal(selected.data?.flags, 0);
      assert.match(JSON.stringify(selected), /Browse help topics/);
    }
    for (const form of ["search", "recommend", "podcasts"]) {
      const modal = await interact(3, { custom_id: "form:" + form });
      assert.equal(modal.type, 9);
      assert.match(JSON.stringify(modal), new RegExp("prompt:" + form));
      assert.equal((await submit(form, "  North  ")).type, 5);
    }
    assert.match(JSON.stringify(calls), /mountain journey/);
    assert.equal((await submit("search", "  ")).data?.content, TEXT.unknown);
    assert.equal((await submit("link", "secret")).data?.content, TEXT.unknown);
    for (const custom_id of [
      "format:video:" + work,
      "format:audio:" + work + ":extra",
      "details:other",
      "ld:short",
      "form:unlink",
      "help",
    ]) {
      assert.equal((await interact(3, { custom_id })).data?.content, TEXT.unknown);
    }
  });

  it("sends only the selected edition to the current patron's library and never shops for a holding", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    for (const format of ["ebook", "audio"]) {
      const answering = library.answer({
        kind: "suits",
        held: true,
        libraryUrl,
        price: { currency: "USD", amount: 1299 },
      });
      assert.deepEqual(
        await interact(3, { custom_id: "format:" + format + ":" + work }, {}, env),
        deferred,
      );
      const { question, user } = await answering;
      assert.equal(user, ID.user);
      assert.ok(question.kind === "suits");
      assert.equal(question.book.format, format);
      assert.equal(question.book.asin, format === "audio" ? "B000000001" : undefined);
      assert.equal(question.book.isbn, format === "ebook" ? "9780261102217" : undefined);
      assert.deepEqual(buttonUrls(calls.at(-1)), [libraryUrl]);
      assert.doesNotMatch(last(), /USD|itunes|Google Books|Audible/);
    }
    assert.deepEqual(await interact(3, { custom_id: "format:print:" + work }, {}, env), deferred);
    assert.ok(last().includes(CLUB_TEXT.noDetails));
    assert.deepEqual(
      await interact(3, { custom_id: "details:" + work }, { user: "211111111111111111" }, env),
      deferred,
    );
    assert.match(last(), /mountain journey/);
    assert.doesNotMatch(last(), /books\.example\.org|Maple Street/);
  });

  it("rechecks the agreement after a personalized quote has been requested", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await routing.reserveLink(ID.user, library.id);
    await interact(3, { custom_id: "details:" + work }, {}, env);
    assert.equal(calls.at(-1)?.body.content, TEXT.linkPending);
    await link(routing, ID.user, library.id);
    const waiting = interact(3, { custom_id: "details:" + work }, {}, env);
    const request = await library.next();
    await routing.unlink(ID.user, library.id);
    await link(routing, ID.user, library.id);
    library.send({
      type: "answer",
      nonce: request["nonce"],
      answer: { kind: "suits", held: true, libraryUrl },
    });
    assert.deepEqual(await waiting, deferred);
    assert.equal(calls.at(-1)?.body.content, TEXT.linkChanged);
    assert.doesNotMatch(last(), /books\.example\.org/);
  });

  it("keeps a fresh shelf offer private to the detail response", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const url = "https://www.audible.com/pd/B00ABCDE01";
    const answer = {
      kind: "books",
      more: 0,
      books: [
        {
          title: "North",
          authors: ["Alice"],
          formats: ["audio"],
          workId: handle,
          access: {
            held: false,
            offers: [{ audience: "member", amount: 999, currency: "USD", url, store: "Audible" }],
          },
        },
      ],
    };
    const first = library.answer(answer);
    await type("recommend");
    await first;
    await vi.waitFor(() => assert.ok(last().includes(handle)));
    assert.doesNotMatch(last(), /USD|audible\.com/);
    const second = library.answer(answer);
    assert.deepEqual(await interact(3, { custom_id: "ld:" + handle }), deferred);
    await second;
    await vi.waitFor(() => assert.deepEqual(buttonUrls(calls.at(-1)), [url]));
    assert.match(last(), /9.*99 USD/);
  });

  it("resolves sealed library controls privately with no catalog fallback", async () => {
    const library = await (await FakeLibrary.register()).connect();
    const button = { custom_id: "ld:" + handle };
    assert.deepEqual(await interact(3, button), deferred);
    assert.equal(calls.at(-1)?.body.content, TEXT.noLink);
    await link(routing, ID.user, library.id);
    for (const selection of [button, { custom_id: "ld", values: [handle] }]) {
      const answering = library.answer({
        kind: "books",
        more: 0,
        books: [{ title: "North", authors: ["Alice"], held: true, libraryUrl }],
      });
      assert.deepEqual(await interact(3, selection), deferred);
      assert.deepEqual((await answering).question, { kind: "detail", workId: handle });
      await vi.waitFor(() => assert.deepEqual(buttonUrls(calls.at(-1)), [libraryUrl]));
      assert.ok(!last().includes(handle));
      calls.length = 0;
    }
  });
});
