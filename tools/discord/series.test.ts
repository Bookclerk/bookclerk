// Signed local interactions, a fake public catalog and a private webhook mailbox.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import { readDetails, MAX_BOOKS, MAX_BOOK_TEXT, MAX_LIST, type CatalogBooks } from "./catalog.ts";
import { V2 } from "./discovery-layout.ts";
import type { Message } from "./render-parts.ts";
import { TEXT } from "./render.ts";
import {
  emptyRouting,
  fakeDiscord,
  ID,
  interact,
  SHUT,
  testEnv,
  type,
  type DiscordCall,
} from "./test-support/bot.ts";

/** Model both the old and current details contracts. */
function work(i: number, title: string, name = "", place = "", author = "Pierce Brown") {
  return {
    id: "W" + String(i).padStart(26, "0"),
    title,
    authors: [author],
    score: 1,
    series: name ? [{ name, place }] : [],
    genres: [] as string[],
  };
}

/** Provide ranked names and separately metered detail batches. */
function catalog(
  general: readonly ReturnType<typeof work>[],
  series: readonly ReturnType<typeof work>[],
) {
  const search = vi.fn(async (text: string, limit: number) => ({
    ok: true,
    value: { books: (text.startsWith("series:") ? series : general).slice(0, limit) },
  }));
  const books = vi.fn(async (ids: readonly string[], _list?: boolean) => ({
    ok: true,
    value: [...general, ...series].filter((b) => ids.includes(b.id)),
  }));
  const binding: CatalogBooks = {
    suggest: async () => assert.fail("unexpected suggestion"),
    find: async () => ({ ok: true, value: general }),
    search,
    books,
  };
  return { search, books, binding, env: testEnv({ CATALOG: binding, PUBLIC_STORE_PRICES: "off" }) };
}

/** An explicit display label overrides the raw series, not the original ranking fields. */
const second = {
  ...work(2, "Golden Son", "Publisher imprint", "17"),
  display: { series: [{ name: "Red Rising Trilogy", place: "#2" }], genres: [] },
};
/** Two identical book titles with different authors, and one selected series. */
const first = work(1, "Red Rising", "Red Rising Trilogy", "1");

describe("one public series and private work details", () => {
  let calls: DiscordCall[];
  beforeEach(async () => {
    await emptyRouting();
    calls = fakeDiscord();
  });
  afterEach(() => vi.unstubAllGlobals());

  /** Inspect the actual payload delivered to the deferred webhook. */
  function edited() {
    assert.equal(calls.length, 1);
    const call = calls.pop()!;
    assert.match(call.line, /^PATCH \/webhooks\/\d+\/interaction-token\/messages\/@original$/);
    const payload = call.body as unknown as Message;
    assert.deepEqual(payload.allowed_mentions, { parse: [] });
    return payload;
  }

  it("resolves a member title, orders the matching books and opens the reader’s private work", async () => {
    const missing = { ...work(6, "Light Bringer"), genres: ["series:Red Rising Saga"] };
    const { env, search, books } = catalog(
      [second, work(7, "Golden Son", "Other Series", "1", "Other Author")],
      [
        work(5, "Dark Age", "Red Rising", "5"),
        missing,
        first,
        work(3, "Morning Star", "The Red Rising trilogy -- book III"),
        work(4, "Iron Gold", "Red Rising", "4"),
        work(8, "Red Rising (Artist Edition)", "Red Rising Saga"),
        work(9, "Red Rising (part 1/2)", "Red Rising", "1"),
        work(10, "Dark Age", "Red Rising", "5"),
        work(11, "Red Rising Box Set", "Red Rising Saga"),
        work(12, "Namesake", "Red Rising", "13", "Someone Else"),
        work(13, "Unrelated", "Another Series", "5"),
      ],
    );
    const flags = await type(
      "series",
      { query: "Golden Son" },
      { permissions: "0", personal: true },
      env,
    );
    assert.deepEqual(flags, { type: 5, data: { flags: 0 } });
    assert.deepEqual(search.mock.calls, [
      ["Golden Son", 10],
      ['series:"red rising"', 25],
    ]);
    assert.equal(books.mock.calls.length, 2);
    assert.ok(books.mock.calls.every(([, list]) => list));
    const reply = edited();
    assert.equal(reply.embeds?.length, 1);
    assert.equal(reply.embeds[0]?.title, "Red Rising");
    assert.match(reply.embeds[0]?.description ?? "", /6 books found[\s\S]*Position not listed/);
    const menu = reply.components[0]?.components[0];
    assert.ok(menu?.type === 3 && menu.custom_id === "suits");
    assert.deepEqual(
      menu.options.map((o) => o.label),
      [
        "Book 1 · Red Rising",
        "Book 2 · Golden Son",
        "Book 3 · Morning Star",
        "Book 4 · Iron Gold",
        "Book 5 · Dark Age",
        "Light Bringer",
      ],
    );
    assert.doesNotMatch(
      JSON.stringify(reply),
      /Publisher|Namesake|Other Author|Unrelated|Artist Edition/,
    );
    const details = await interact(
      3,
      { custom_id: "suits", values: [second.id] },
      { permissions: "0", user: ID.other, message: { ...reply, application_id: ID.application } },
      env,
    );
    assert.deepEqual(details, { type: 5, data: { flags: 64 } });
    assert.match(JSON.stringify(edited()), /Golden Son/);
    assert.deepEqual(books.mock.calls.at(-1), [[second.id]]);
  });

  it("keeps commas in a series name and does not infer missing numbers from rank", async () => {
    const name = "Earth, Wind & Stars";
    const { env, search } = catalog(
      [work(3, "Last", name, "10")],
      [
        work(1, "First", name, "1.5"),
        work(2, "Second", name, "2", "Pierce Brown, Coauthor"),
        work(4, "Origins", name, "0"),
        work(5, "More", name, "Annual"),
      ],
    );
    await type("series", { query: name }, { permissions: "0", bot: "0" }, env);
    const reply = edited();
    assert.equal(reply.flags, V2);
    assert.deepEqual(search.mock.calls[1], ['series:"earth wind and stars"', 25]);
    const text = JSON.stringify(reply);
    assert.match(text, /Origins.*First.*Second.*Last.*Position not listed.*More/);
    assert.doesNotMatch(text, /Annual/);
  });

  it("prefers a numbered membership over a subseries tag and skips resolved lookups", async () => {
    const fourth = {
      ...work(4, "Iron Gold", "Red Rising", "4"),
      genres: ["series:Iron Gold Tetralogy"],
    };
    const other = work(9, "Another edition", "Red Rising", "4");
    const { env, books, search } = catalog([fourth], [fourth, first, other]);
    await type("series", { query: "Iron Gold" }, {}, env);
    const reply = edited();
    assert.deepEqual(search.mock.calls[1], ['series:"red rising"', 25]);
    assert.deepEqual(books.mock.calls[1], [[first.id, other.id], true]);
    assert.equal(reply.embeds?.[0]?.title, "Red Rising");
    assert.doesNotMatch(JSON.stringify(reply), /Another edition|Tetralogy/);
  });

  it("finds a member with a redundant series subtitle and hides that suffix in the list", async () => {
    const hunt = work(
      2,
      "The Great Hunt (The Wheel of Time Book 2)",
      "Wheel of Time",
      "2",
      "Robert Jordan",
    );
    const { env, search, books } = catalog([hunt], [hunt]);
    await type("series", { query: "The Great Hunt" }, { permissions: "0" }, env);
    const reply = edited();
    assert.deepEqual(search.mock.calls[1], ['series:"wheel of time"', 25]);
    assert.equal(books.mock.calls.length, 1);
    assert.equal(reply.embeds?.[0]?.title, "Wheel of Time");
    assert.match(reply.embeds?.[0]?.description ?? "", /The Great Hunt$/);
  });

  it("keeps an explicitly named trilogy separate from the wider saga", async () => {
    const fourth = work(4, "Iron Gold", "Red Rising", "4");
    const { env, search } = catalog([first, fourth], [first, second]);
    await type("series", { query: "The Red Rising Trilogy" }, { permissions: "0" }, env);
    const reply = edited();
    assert.deepEqual(search.mock.calls[1], ['series:"red rising trilogy"', 25]);
    assert.equal(reply.embeds?.[0]?.title, "Red Rising Trilogy");
    assert.match(reply.embeds?.[0]?.description ?? "", /2 books found/);
    assert.doesNotMatch(JSON.stringify(reply), /Iron Gold/);
  });

  it("recovers a series from field metadata when the initial names do not resolve", async () => {
    const { env } = catalog([], [first, second]);
    await type("series", { query: "Red Rising" }, { permissions: "0" }, env);
    const reply = edited();
    assert.match(reply.embeds?.[0]?.description ?? "", /2 books found/);
  });

  it("shows just the strongest work if it has no known series, even when a namesake has one", async () => {
    const standAlone = work(1, "The Martian", "", "", "Andy Weir");
    const { env } = catalog(
      [standAlone, work(2, "The Martian", "Film adaptations", "4", "Someone Else")],
      [work(3, "A Princess of Mars", "Martian Tales", "1")],
    );
    await type("series", { query: "The Martian" }, { permissions: "0" }, env);
    const reply = JSON.stringify(edited());
    assert.match(reply, /couldn’t confirm a series/);
    assert.match(reply, /Andy Weir/);
    assert.match(reply, new RegExp("details:" + standAlone.id));
    assert.doesNotMatch(reply, /suits|Film adaptations|A Princess of Mars|Someone Else/);
  });

  it("honors quota, keeps confirmed members on an optional timeout and handles misses", async () => {
    const { env, binding, search } = catalog([first], []);
    await type(
      "series",
      { query: "Red Rising" },
      { permissions: "0" },
      testEnv({ CATALOG: binding, LIMIT_THEMES: SHUT }),
    );
    assert.equal(edited().content, TEXT.searchLimited);
    assert.equal(search.mock.calls.length, 0);
    search.mockRejectedValueOnce(new Error("away"));
    await type("series", { query: first.id }, { permissions: "0" }, env);
    assert.equal(edited().embeds?.length, 1);
    assert.equal(search.mock.calls.length, 1);
    await type("series", { query: "Uncatalogued" }, { permissions: "0" }, catalog([], []).env);
    assert.match(edited().content, /couldn’t find/);
  });

  it("retains the full 25-book selector on a private detail but rejects larger menus", async () => {
    const list = Array.from({ length: 25 }, (_, i) =>
      work(i + 1, "Volume " + String(i + 1), "Archives", String(i + 1)),
    );
    const { env } = catalog([list[0]!], list);
    await type("series", { query: "Archives" }, { permissions: "0" }, env);
    const reply = edited();
    const menu = reply.components[0]?.components[0];
    assert.ok(menu?.type === 3 && menu.options.length === 25);
    for (const options of [
      menu.options,
      [...menu.options, { label: "More", value: work(26, "More").id }],
    ]) {
      const message = {
        ...reply,
        application_id: ID.application,
        components: [{ type: 1, components: [{ ...menu, options }] }],
      };
      const response = await interact(
        3,
        { custom_id: "suits", values: [list[24]!.id] },
        { permissions: "0", user: ID.other, message },
        env,
      );
      assert.deepEqual(response, { type: 5, data: { flags: 64 } });
      const details = edited();
      assert.match(JSON.stringify(details), /Volume 25/);
      const another = details.components
        .flatMap((row) => row.components)
        .find((item) => item.type === 3);
      if (options.length === 25) {
        assert.equal(another?.placeholder, "View another book");
        assert.deepEqual(another?.options, menu.options);
      } else assert.equal(another, undefined);
    }
  });

  it("bounds and escapes long labels and rejects operators in generated field clauses", async () => {
    const name = 'Stars" OR title:"something';
    const list = Array.from({ length: MAX_BOOKS }, (_, i) =>
      work(i + 1, String(i + 1) + " @everyone " + "*".repeat(185), name, String(i + 1)),
    );
    const { env, search } = catalog([list[0]!], list);
    await type("series", { query: "Stars OR title something" }, { permissions: "0" }, env);
    const reply = edited();
    assert.deepEqual(search.mock.calls[1], ['series:"stars or title something"', 25]);
    const menu = reply.components[0]?.components[0];
    assert.ok(menu?.type === 3 && menu.options.length === MAX_BOOKS);
    assert.ok(menu.options.every((o) => o.label.length <= 100));
    assert.ok((reply.embeds?.[0]?.description?.length ?? Infinity) <= 4096);
  });

  it("keeps structured memberships bounded and ignores malformed catalog entries", () => {
    const parts = [
      null,
      {},
      false,
      { name: "\nA, B\r", place: "#0.5" },
      ...Array.from({ length: MAX_LIST }, () => ({
        name: "c".repeat(301),
        place: "x".repeat(101),
      })),
    ];
    const data = readDetails({ ok: true, value: [{ id: first.id, series: parts }] })?.get(first.id);
    assert.deepEqual(data?.seriesParts?.[0], { name: "A, B", place: "0.5" });
    assert.equal(data?.seriesParts?.length, MAX_LIST - 3);
    assert.ok(
      data?.seriesParts.every(
        (p) => p.name.length <= MAX_BOOK_TEXT && (p.place?.length ?? 0) <= 32,
      ),
    );
  });
});
