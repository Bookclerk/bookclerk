// The private selection and price extensions to bookclerk-discord.v1.
import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { isLibraryUrl, isOfferUrl, parseFrame, type Answer } from "./frames.ts";

/** A library response after the same validation used for live answers. */
function read(answer: unknown): Answer | undefined {
  const parsed = parseFrame(JSON.stringify({ type: "answer", nonce: "detail", answer }));
  return parsed?.type === "answer" ? parsed.answer : undefined;
}

const libraryUrl = "https://library.example.org/books/wrk_1";
const amount = { amount: 1299, currency: "USD" };
const member = {
  ...amount,
  audience: "member",
  store: "audible",
  credits: 1,
  observedAt: "2026-12-21T12:34:56Z",
};
const publicPrice = { ...amount, amount: 2399, audience: "public", store: "audible" };

describe("private book frames", () => {
  it("preserves labeled quotes and the previous single price without a holding", () => {
    const answer = { kind: "suits", held: false, offers: [member, publicPrice], price: amount };
    assert.deepEqual(read({ ...answer, libraryUrl }), answer);
    assert.deepEqual(read({ ...answer, offers: [member, { ...publicPrice, credits: 2 }] }), answer);
    const old = { kind: "suits", held: false, price: amount };
    assert.deepEqual(read(old), old);
    assert.deepEqual(read({ ...old, offers: Array(7).fill(member) }), old);
    assert.deepEqual(read({ ...old, offers: [{ ...member, audience: "trial" }] }), old);
  });

  it("rejects malformed radar data without dropping the reader's score or availability", () => {
    const spoke = { name: "Space opera", share: 710, bookShare: 1000 };
    const result = { kind: "suits", held: true, percent: 0 };
    const radar = [spoke];
    assert.deepEqual(read({ ...result, radar }), { ...result, radar });
    assert.deepEqual(read({ kind: "suits", held: true, radar }), { kind: "suits", held: true });
    for (const bad of [
      null,
      [],
      [null],
      Array(7).fill(spoke),
      ...[
        { name: " " },
        { name: "x\nX" },
        { name: "é".repeat(33) },
        { share: -1 },
        { share: 3.4 },
        { bookShare: 1001 },
        { bookShare: "1" },
      ].map((change) => [spoke, { ...spoke, ...change }]),
    ]) {
      assert.deepEqual(read({ ...result, radar: bad }), result);
    }
  });

  it("reserves a validated Discover route for unheld personal matches", () => {
    const unheld = { kind: "suits", held: false };
    const owned = { kind: "suits", held: true, libraryUrl };
    const discoverUrl = "https://library.example.org/books/audible/B000000001";
    assert.deepEqual(read({ ...unheld, discoverUrl, libraryUrl }), { ...unheld, discoverUrl });
    assert.deepEqual(read({ ...owned, discoverUrl }), owned);
    for (const bad of [
      libraryUrl,
      discoverUrl + "?user=100",
      discoverUrl + "#token",
      discoverUrl + "/more",
      discoverUrl.replace("audible", ".."),
      discoverUrl.replace("audible", "a%2Fb"),
      discoverUrl.replace("example.org", "local"),
      discoverUrl.replace("https://", "https://key@"),
    ]) {
      assert.deepEqual(read({ ...unheld, discoverUrl: bad }), unheld);
    }
    const bare = { title: "North", authors: ["Alice"] };
    const post = {
      type: "added",
      id: "one",
      guild: "123456789012345678",
      books: [{ ...bare, access: { held: false, discoverUrl } }],
      more: 0,
    };
    assert.deepEqual(parseFrame(JSON.stringify(post)), { ...post, books: [bare] });
  });

  it("never mixes a holding with a stale store quote", () => {
    const held = { kind: "suits", held: true, libraryUrl };
    assert.deepEqual(read({ ...held, offers: [member], price: amount }), held);
    assert.deepEqual(read({ ...held, libraryUrl: "http://library.local/books/wrk_1" }), {
      kind: "suits",
      held: true,
    });
    assert.equal(read({ kind: "suits", price: amount }), undefined);
  });

  it("keeps a patron selection and library link out of channel announcements", () => {
    const bare = { title: "A story", authors: ["A Writer"], series: "Stories" };
    const book = {
      ...bare,
      held: true,
      libraryUrl,
      workId: "z".repeat(91),
      description: "A short introduction.",
      seriesPosition: "2.5",
      formats: ["audio", "ebook"],
    };
    const answer = { kind: "books", books: [book], more: 0 };
    assert.deepEqual(read(answer), answer);
    const post = { type: "added", id: "one", guild: "123456789012345678", books: [book], more: 0 };
    assert.deepEqual(parseFrame(JSON.stringify(post)), { ...post, books: [bare] });
    assert.deepEqual(
      read({
        ...answer,
        books: [
          {
            ...bare,
            workId: "private",
            description: "x".repeat(3001),
            formats: ["unknown"],
            libraryUrl,
          },
        ],
      }),
      { ...answer, books: [bare] },
    );
  });

  it("only accepts public HTTPS links with no credentials or private routes", () => {
    assert.ok(isLibraryUrl(libraryUrl));
    assert.ok(isOfferUrl("https://libro.fm/audiobooks/9780000000001"));
    for (const host of [
      "localhost",
      "127.0.0.1",
      "library.internal",
      "reader.home.arpa",
      "10.1.2.3",
      "[::1]",
      "office.local",
      "login:pw@example.org",
    ]) {
      const url = "https://" + host + "/books/wrk_1";
      assert.ok(!isLibraryUrl(url));
      assert.ok(!isOfferUrl(url));
    }
    for (const url of [
      libraryUrl + "?token=secret",
      libraryUrl + "#secret",
      libraryUrl + "/auth",
      "https://library.example.org/connected-services/approve",
    ]) {
      assert.ok(!isLibraryUrl(url));
    }
    assert.deepEqual(
      read({
        kind: "suits",
        held: false,
        price: { ...amount, url: "https://shop.example.org/b?session=secret" },
        sample: "https://host.lan/file",
      }),
      { kind: "suits", held: false, price: amount },
    );
  });
});
