// Signed local interactions, a fake public catalog and a private webhook mailbox.
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it, vi } from "vitest";
import { GLOBAL_MS } from "./answers.ts";
import { readDetails, MAX_BOOKS, MAX_BOOK_TEXT, MAX_LIST, type CatalogBooks } from "./catalog.ts";
import { V2 } from "./discovery-layout.ts";
import type { Env } from "./env.ts";
import type { LibrarySocket } from "./library.ts";
import type { Message } from "./render-parts.ts";
import { TEXT } from "./render.ts";
import { Routing } from "./routing.ts";
import { librarySeries } from "./series.ts";
import { sections } from "./test-support/sections.ts";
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
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  /** Inspect the actual payload delivered to the deferred webhook. */
  function edited() {
    assert.equal(calls.length, 1);
    const call = calls.pop()!;
    assert.match(call.line, /^PATCH \/webhooks\/\d+\/interaction-token\/messages\/@original$/);
    assert.deepEqual(call.body["allowed_mentions"], { parse: [] });
    return call.body;
  }

  it("keeps confirmed linked members if optional expansion fails and still checks the agreement", async () => {
    const linked = { id: "chosen", name: "Private Library", agreement: "current" };
    vi.spyOn(Routing.prototype, "destination").mockResolvedValue(linked);
    const verify = vi.spyOn(Routing.prototype, "linkedName").mockResolvedValue(linked.name);
    const exchange = vi.fn<LibrarySocket["exchange"]>();
    const service = testEnv({
      LIBRARIES: { getByName: () => ({ exchange }) } as unknown as Env["LIBRARIES"],
    });
    const options = { query: "East", scope: "library" };
    const handle = "k".repeat(91);
    const books = [
      { title: "East", series: "Compass", seriesPosition: "2", authors: ["Alice"], workId: handle },
    ];
    let now = Date.now();
    vi.spyOn(Date, "now").mockImplementation(() => now);
    for (const mode of ["busy", "rejection", "timeout", "changed", "denied"]) {
      exchange.mockClear().mockImplementationOnce(async () => {
        // Leave just five milliseconds for the optional request.
        now += GLOBAL_MS - 2005;
        return { kind: "books", books, more: 0 };
      });
      if (mode === "rejection") exchange.mockRejectedValueOnce(Error("unavailable"));
      else if (mode === "timeout")
        exchange.mockImplementationOnce(() => new Promise<never>(() => {}));
      else if (mode === "denied")
        exchange.mockResolvedValueOnce({ kind: "refused", reason: "not_allowed" });
      else exchange.mockResolvedValueOnce("busy");
      verify.mockClear();
      if (mode === "changed") verify.mockResolvedValueOnce(undefined);
      const hidden = mode === "rejection";
      const ack = await type(
        "series",
        { ...options, private: hidden },
        { permissions: "0" },
        service,
      );
      assert.deepEqual(ack, { type: 5, data: { flags: hidden ? 64 : 0 } });
      assert.deepEqual(exchange.mock.calls[1], [
        ID.user,
        { kind: "search", query: "Compass" },
        5,
        linked.agreement,
      ]);
      if (mode !== "denied")
        assert.deepEqual(verify.mock.calls, [[ID.user, linked.id, linked.agreement]]);
      const reply = edited();
      if (mode === "changed" || mode === "denied") {
        assert.equal(reply.content, TEXT.sharedUnavailable);
        assert.doesNotMatch(JSON.stringify(reply), /East|Compass/);
      } else {
        const body = JSON.stringify(reply);
        assert.match(body, /Compass.*East/);
        assert.equal(body.includes(linked.name), hidden);
        assert.equal(body.includes(handle), hidden);
      }
    }
  });

  it("selects an exact linked trilogy before a similarly named saga", () => {
    const saga = { title: "Autumn", authors: ["Bob"], series: "Seasons Saga" };
    const trilogy = { title: "Spring", authors: ["Alice"], series: "Seasons Trilogy" };
    const selected = librarySeries("The Seasons Trilogy", [saga, trilogy]);
    assert.equal(selected?.name, trilogy.series);
    assert.equal(selected.expand, false);
    assert.deepEqual(selected.members([]), [trilogy]);
  });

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
    const { menu, text, buttons, direct } = sections(reply);
    assert.match(text, /^## Red Rising\n-# 6 books found · Showing 1–5/);
    assert.doesNotMatch(text, /Light Bringer/);
    assert.deepEqual(buttons, ["volumes:5", "suits"]);
    assert.deepEqual(
      direct,
      menu.options.slice(0, 5).map((o) => "details:" + o.value),
    );
    assert.equal(menu.placeholder, "Choose a book for private details");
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
    const member = {
      permissions: "0",
      user: ID.other,
      message: { ...reply, application_id: ID.application },
    };
    assert.deepEqual(await interact(3, { custom_id: direct[0] }, member, env), {
      type: 5,
      data: { flags: 64 },
    });
    assert.match(JSON.stringify(edited()), /Red Rising/);
    assert.deepEqual(await interact(3, { custom_id: "volumes:5" }, member, env), {
      type: 5,
      data: { flags: 64 },
    });
    const page = sections(edited());
    assert.match(page.text, /Books in this series[\s\S]*Light Bringer[\s\S]*Position not listed/);
    assert.match(page.text, /6 books found · Showing 6\n/);
    assert.doesNotMatch(page.text, /Book 6\b|Golden Son/);
    assert.deepEqual(page.direct, ["details:" + missing.id]);
    assert.deepEqual(page.buttons, ["volumes:0", "suits"]);
    assert.deepEqual(page.menu, menu);
    assert.deepEqual(books.mock.calls.at(-1), [[missing.id]]);
    assert.equal(search.mock.calls.length, 2);
  });

  it("keeps five illustrated cards within Discord's limit on every signed page", async () => {
    const list = Array.from({ length: 25 }, (_, i) => ({
      ...work(i + 1, "Volume " + String(i + 1), "Archives", String(i + 1)),
      coverId: i + 1,
      audio: true,
      description: "Meet the crew in volume " + String(i + 1) + ". " + "At sea. ".repeat(80),
    }));
    const { env, books, search } = catalog([list[0]!], [...list].reverse());
    const sent: Record<string, unknown>[] = [];
    // Simulate cover uploads with JPEG markers. No external requests.
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      if (url.startsWith("https://covers.openlibrary.org/b/id/"))
        return new Response(new Uint8Array([255, 216, 255, 224, 0, 2, 255, 217]), {
          headers: { "Content-Type": "image/jpeg" },
        });
      assert.equal(init.method, "PATCH");
      assert.ok(init.body instanceof FormData);
      const raw = init.body.get("payload_json");
      assert.ok(typeof raw === "string");
      sent.push(JSON.parse(raw) as Record<string, unknown>);
      return new Response(null, { status: 204 });
    });
    const server = { permissions: "0" };
    assert.deepEqual(await type("series", { query: "Archives" }, server, env), {
      type: 5,
      data: { flags: 0 },
    });
    for (const [step, offset] of [0, 5, 0, 5, 10, 15, 20].entries()) {
      if (step) {
        const message = { ...sent[step - 1], application_id: ID.application };
        const next = await interact(
          3,
          { custom_id: "volumes:" + offset },
          { ...server, user: ID.other, message },
          env,
        );
        assert.deepEqual(next, { type: 5, data: { flags: 64 } });
      }
      const visible = list.slice(offset, offset + 5);
      if (step) assert.deepEqual(books.mock.calls.at(-1), [visible.map((book) => book.id)]);
      const body = sent[step]!;
      const page = sections(body);
      assert.deepEqual(
        page.direct,
        visible.map((book) => "details:" + book.id),
      );
      assert.deepEqual(
        page.menu.options.map((item) => item.value),
        list.map((book) => book.id),
      );
      assert.deepEqual(page.buttons, [
        ...(offset === 0 ? [] : ["volumes:" + (offset - 5)]),
        ...(offset === 20 ? [] : ["volumes:" + (offset + 5)]),
        "suits",
      ]);
      assert.equal(page.text.match(/Meet the crew/g)?.length, 5);
      assert.equal(page.text.match(/Audiobook/g)?.length, 5);
      assert.doesNotMatch(page.text, /At sea\. (?:At sea\. ){30}/);
      const json = JSON.stringify(body);
      assert.ok((json.match(/"type":\d+/g)?.length ?? 0) <= 40);
      assert.equal(json.match(/"type":17/g)?.length, 5);
      assert.equal(json.match(/"type":11/g)?.length, 5);
      for (const book of visible)
        assert.ok(json.includes("attachment://cover-" + book.coverId + ".jpg"));
    }
    assert.equal(search.mock.calls.length, 2);
    assert.equal(books.mock.calls.length, 8);
  });

  it("ignores changed numbering and displays the original menu title for a missing work", async () => {
    const list = Array.from({ length: 7 }, (_, i) =>
      work(i + 1, "Volume " + (i + 1), "Archives", String(i + 1)),
    );
    const { env, books } = catalog([list[0]!], list);
    await type("series", { query: "Archives" }, { permissions: "0" }, env);
    const message = { ...edited(), application_id: ID.application };
    books.mockResolvedValueOnce({
      ok: true,
      value: [work(7, "Volume 7", "Another series", "35"), work(99, "Stranger")],
    });
    const next = await interact(3, { custom_id: "volumes:5" }, { permissions: "0", message }, env);
    assert.deepEqual(next, { type: 5, data: { flags: 64 } });
    const page = sections(edited());
    assert.match(page.text, /Volume 6.*Pierce Brown.*Book 6.*Volume 7.*Book 7/s);
    assert.doesNotMatch(page.text, /Stranger|Another series|Book 35/);
    assert.deepEqual(
      page.direct,
      list.slice(5).map((book) => "details:" + book.id),
    );
  });

  it("fails privately on invalid pages and never runs another query", async () => {
    const list = Array.from({ length: 6 }, (_, i) =>
      work(i + 1, "Book " + (i + 1), "Archives", String(i + 1)),
    );
    const { env, binding, books, search } = catalog([list[0]!], list);
    await type("series", { query: "Archives" }, { permissions: "0" }, env);
    const message = { ...edited(), application_id: ID.application };
    for (const custom_id of [
      "volumes:1",
      "volumes:05",
      "volumes:5:0",
      "volumes:-5",
      "volumes:10",
      "volumes:25",
    ]) {
      const answer = await interact(3, { custom_id }, { permissions: "0", message }, env);
      assert.equal(answer.data?.content, TEXT.unknown);
      assert.equal((answer.data?.flags ?? 0) & 64, 64);
    }
    for (const source of [
      undefined,
      { ...message, application_id: "other" },
      { ...message, components: [] },
    ]) {
      const answer = await interact(
        3,
        { custom_id: "volumes:5" },
        { permissions: "0", message: source },
        env,
      );
      assert.equal(answer.data?.content, TEXT.unknown);
    }
    await interact(
      3,
      { custom_id: "volumes:5" },
      { permissions: "0", message },
      testEnv({ CATALOG: binding, LIMIT_THEMES: SHUT }),
    );
    assert.equal(edited().content, TEXT.searchLimited);
    assert.equal(books.mock.calls.length, 2);
    assert.equal(search.mock.calls.length, 2);
  });

  it("keeps commas in a series name and does not infer missing numbers from rank", async () => {
    const name = "Earth, Wind & Stars";
    const { env, search } = catalog(
      [work(3, "Last", name, "10")],
      [
        work(1, "First", name, "1.5"),
        { ...work(2, "Second", name, "2"), authors: ["Pierce Brown", "Coauthor"] },
        work(4, "Origins", name, "0"),
        work(5, "More", name, "Annual"),
      ],
    );
    await type("series", { query: name }, { permissions: "0", bot: "0" }, env);
    const reply = edited();
    assert.equal(reply["flags"], V2);
    assert.deepEqual(search.mock.calls[1], ['series:"earth wind and stars"', 25]);
    const { text, titles } = sections(reply);
    assert.deepEqual(titles, [
      "Book 0 · Origins",
      "Book 1.5 · First",
      "Book 2 · Second",
      "Book 10 · Last",
      "More",
    ]);
    assert.match(text, /Origins.*First.*Second.*Last.*More.*Position not listed/s);
    assert.doesNotMatch(text, /Annual/);
  });

  it("reads a single exact title before hydrating it with the rest of its series", async () => {
    const third = work(3, "Morning Star", "Red Rising", "3");
    const anchor = work(2, "Golden Son", "Red Rising", "2");
    const other = work(8, "The Golden Son", "Other Series", "7", "Someone Else");
    const { binding, books, search } = catalog([anchor, other], [third, first, anchor]);
    const find = vi.fn(async () => ({
      ok: true,
      value: [{ id: anchor.id, genres: ["series:Red Rising Trilogy", "series:Red Rising Saga"] }],
    }));
    const env = testEnv({ CATALOG: { ...binding, find } });
    await type("series", { query: "golden son" }, { permissions: "0" }, env);
    assert.equal(find.mock.calls.length, 1);
    const probeArgs: readonly unknown[] = find.mock.calls[0]!;
    assert.deepEqual(probeArgs.slice(0, 2), [anchor.id, "series"]);
    assert.ok(typeof probeArgs[2] === "number" && probeArgs[2] > 0 && probeArgs[2] <= 4000);
    assert.deepEqual(search.mock.calls, [
      ["golden son", 10],
      ['series:"red rising"', 25, { siblings: true }],
    ]);
    assert.deepEqual(books.mock.calls, [[[anchor.id, third.id, first.id], true, "series", 10_000]]);
    assert.deepEqual(sections(edited()).titles, [
      "Book 1 · Red Rising",
      "Book 2 · Golden Son",
      "Book 3 · Morning Star",
    ]);
  });

  it("gives a cold sibling lookup spare time only after confirming the member", async () => {
    let now = Date.now();
    vi.spyOn(Date, "now").mockImplementation(() => now);
    const timers = vi.spyOn(globalThis, "setTimeout");
    const anchor = work(2, "Golden Son", "Red Rising", "2");
    const other = work(8, "The Golden Son", "Other Series", "7", "Someone Else");
    for (const [confirmed, initialMs, expectedMs] of [
      [true, 141, 13_846], // The first two reads in the cold replay took 141 and 13 ms.
      [false, 141, 10_000], // A related-title search keeps its normal cap.
      [true, 5987, 8000], // The detail reserve comes from the original 19 seconds.
      [true, 10_987, 3000], // Eight seconds is the shortest regular window.
      [true, 11_187, 2600], // Just below it the one-third cap takes precedence.
      [true, 12_987, 2000], // A short window still gives one third to the field.
    ] as const) {
      const { binding, books, search } = catalog([anchor, other], [first]);
      const find = async () => {
        now += 13;
        return { ok: true, value: confirmed ? [anchor] : [] };
      };
      let fieldTimer = -1;
      search
        .mockImplementationOnce(async () => {
          now += initialMs;
          return { ok: true, value: { books: [anchor, other] } };
        })
        .mockImplementationOnce(async () => {
          // before() arms the read timeout as soon as this promise is returned.
          fieldTimer = timers.mock.calls.length;
          now += expectedMs - 1;
          return { ok: true, value: { books: [first] } };
        });
      const env = testEnv({ CATALOG: { ...binding, find } });
      await type("series", { query: anchor.title }, {}, env);
      assert.equal(timers.mock.calls[fieldTimer]?.[1], expectedMs);
      assert.deepEqual(search.mock.calls[1], [
        'series:"red rising"',
        25,
        ...(confirmed ? [{ siblings: true }] : []),
      ]);
      if (confirmed) {
        // The binding keeps one second of the remaining window for transport.
        const budget = GLOBAL_MS - initialMs - 13 - (expectedMs - 1) - 1000;
        assert.deepEqual(books.mock.calls, [[[anchor.id, first.id], true, "series", budget]]);
      }
      assert.deepEqual(sections(edited()).titles, ["Book 1 · Red Rising", "Book 2 · Golden Son"]);
    }
  });

  it("gets the full sequence even when a cold first volume shares the series name", async () => {
    const clock = Date.now.bind(Date);
    let elapsed = 0;
    vi.spyOn(Date, "now").mockImplementation(() => clock() + elapsed);
    const other = work(8, "Red Rising", "", "", "Ted Starkey");
    const volumes = [
      first,
      work(6, "Light Bringer"),
      work(3, "Morning Star", "Red Rising", "3"),
      work(5, "Dark Age", "Red Rising", "5"),
      work(7, "Red Rising (Artist Edition)", "Red Rising Saga"),
      work(4, "Iron Gold", "Red Rising", "4"),
      second,
    ];
    for (const query of ["Red Rising", "Red Rising Saga", "The Red Rising Series"]) {
      const { binding, books, search } = catalog([first, other], volumes);
      search.mockImplementationOnce(async () => {
        // Too late for an optional related-title search, still ample
        // time to check the series index and request a single batch.
        elapsed += 11_500;
        return { ok: true, value: { books: [first, other] } };
      });
      const find = vi.fn(async () => ({
        ok: true,
        value: [{ id: first.id, genres: ["series:Red Rising Trilogy", "series:Red Rising Saga"] }],
      }));
      await type(
        "series",
        { query },
        { permissions: "0" },
        testEnv({ CATALOG: { ...binding, find } }),
      );
      assert.equal(find.mock.calls.length, 1);
      const probeArgs: readonly unknown[] = find.mock.calls[0]!;
      assert.deepEqual(probeArgs.slice(0, 2), [first.id, "series"]);
      assert.ok(typeof probeArgs[2] === "number" && probeArgs[2] > 0 && probeArgs[2] <= 2000);
      assert.deepEqual(search.mock.calls, [
        [query, 10],
        ['series:"red rising"', 25, { siblings: true }],
      ]);
      assert.equal(books.mock.calls.length, 1);
      const call: readonly unknown[] = books.mock.calls[0]!;
      assert.deepEqual(call.slice(0, 3), [volumes.map((b) => b.id), true, "series"]);
      assert.ok(typeof call[3] === "number" && call[3] > 5500 && call[3] <= 6500);
      const { text, titles } = sections(edited());
      assert.deepEqual(titles, [
        "Book 1 · Red Rising",
        "Book 2 · Golden Son",
        "Book 3 · Morning Star",
        "Book 4 · Iron Gold",
        "Book 5 · Dark Age",
        "Light Bringer",
      ]);
      assert.doesNotMatch(text, /Ted Starkey|Artist Edition/);
    }
  });

  it("keeps a known sibling if the field has only the anchor or the read window is nearly over", async () => {
    const clock = Date.now.bind(Date);
    let elapsed = 0;
    vi.spyOn(Date, "now").mockImplementation(() => clock() + elapsed);
    for (const delay of [0, 17_000]) {
      const { env, books, search } = catalog([first, second], [first]);
      search.mockImplementationOnce(async () => {
        elapsed += delay;
        return { ok: true, value: { books: [first, second] } };
      });
      await type("series", { query: "Red Rising" }, {}, env);
      assert.equal(search.mock.calls.length, delay ? 1 : 2);
      assert.deepEqual(books.mock.calls, [[[first.id, second.id], true]]);
      assert.deepEqual(sections(edited()).titles, ["Book 1 · Red Rising", "Book 2 · Golden Son"]);
    }
  });

  it("keeps ranked siblings when every extra field hit is disqualified by author or series", async () => {
    for (const wrong of [
      work(3, "Namesake", "Red Rising", "2", "Someone Else"),
      work(4, "Another adventure", "Other Series", "2"),
    ]) {
      const { env, books } = catalog([first, second], [first, wrong]);
      await type("series", { query: "Red Rising" }, {}, env);
      assert.deepEqual(sections(edited()).titles, ["Book 1 · Red Rising", "Book 2 · Golden Son"]);
      const reads = books.mock.calls.flatMap(([ids]) => ids);
      assert.equal(reads.filter((id) => id === first.id).length, 1);
      if (wrong.authors[0] !== first.authors[0]) assert.ok(!reads.includes(wrong.id));
    }
  });

  it("recognizes a shorter numbered alias only when two field hits share it and the first bears the full series title", async () => {
    const name = "The Outer Frontier";
    const start = work(1, name, "Outer Trilogy", "1");
    const sequel = work(2, "Journey", name, "2");
    const finale = work(3, "Return", "Outer Trilogy", "3");
    const wrong = [
      work(4, "Other author", "Outer Trilogy", "4", "Someone Else"),
      work(5, "Wrong label", "Outer Limits", "5"),
      work(6, "Unnumbered", "Outer Trilogy"),
      work(7, "Duplicate", "Outer Trilogy", "2"),
    ];
    const { env } = catalog([start, sequel], [start, sequel, finale, ...wrong]);
    await type("series", { query: name }, {}, env);
    assert.deepEqual(sections(edited()).titles, [
      "Book 1 · The Outer Frontier",
      "Book 2 · Journey",
      "Book 3 · Return",
    ]);
    for (const field of [[start], [{ ...start, title: "Something else" }, finale]]) {
      await type("series", { query: name }, {}, catalog([sequel], field).env);
      assert.deepEqual(sections(edited()).titles, ["Book 2 · Journey"]);
    }
  });

  it("uses the bare series position on a work explicitly tagged in a requested trilogy", async () => {
    const third = {
      ...work(3, "Morning Star", "Red Rising", "3"),
      genres: ["series:Red Rising Trilogy"],
    };
    const fourth = work(4, "Iron Gold", "Red Rising Saga", "4");
    const { env } = catalog([first, third], [first, second, third, fourth]);
    await type("series", { query: "Red Rising Trilogy" }, {}, env);
    assert.deepEqual(sections(edited()).titles, [
      "Book 1 · Red Rising",
      "Book 2 · Golden Son",
      "Book 3 · Morning Star",
    ]);
  });

  it("recovers a numbered series after a conflicting work-level subject", async () => {
    const anchor = work(2, "Outbound", "Voyagers", "2");
    const start = work(1, "First Flight", "Voyagers", "1");
    const wrong = work(9, "Wrong anthology");
    const { binding, search, books } = catalog([anchor, wrong], [start, anchor]);
    search
      .mockImplementationOnce(async () => ({ ok: true, value: { books: [anchor, wrong] } }))
      .mockImplementationOnce(async () => ({ ok: true, value: { books: [wrong] } }));
    const find = async () => ({
      ok: true,
      value: [{ id: anchor.id, genres: ["series:Collected Works"] }],
    });
    await type("series", { query: "Outbound" }, {}, testEnv({ CATALOG: { ...binding, find } }));
    assert.deepEqual(
      search.mock.calls.map(([q]) => q),
      ["Outbound", 'series:"collected works"', 'series:"voyagers"'],
    );
    assert.deepEqual(books.mock.calls, [
      [[anchor.id, wrong.id], true, "series", 10_000],
      [[start.id], true],
    ]);
    assert.deepEqual(sections(edited()).titles, ["Book 1 · First Flight", "Book 2 · Outbound"]);
  });

  it("retains full disambiguation on absent, conflicting, foreign or failed work metadata", async () => {
    const anchor = work(4, "Iron Gold", "Red Rising", "4");
    const other = work(9, "Other title", "Another Series", "7");
    for (const value of [
      [],
      [{ id: anchor.id, genres: ["series:Iron Gold Tetralogy", "series:Red Rising Saga"] }],
      [other],
      undefined,
    ]) {
      const { binding, books, search } = catalog([anchor, other], [first, anchor]);
      const find = vi.fn(async () => {
        if (!value) throw Error("offline");
        return { ok: true, value };
      });
      await type("series", { query: "Iron Gold" }, {}, testEnv({ CATALOG: { ...binding, find } }));
      assert.equal(find.mock.calls.length, 1);
      const probeArgs: readonly unknown[] = find.mock.calls[0]!;
      assert.deepEqual(probeArgs.slice(0, 2), [anchor.id, "series"]);
      assert.ok(typeof probeArgs[2] === "number" && probeArgs[2] > 0 && probeArgs[2] <= 4000);
      assert.deepEqual(books.mock.calls, [
        [[anchor.id, other.id], true],
        [[first.id], true],
      ]);
      assert.deepEqual(search.mock.calls[1], ['series:"red rising"', 25]);
      assert.deepEqual(sections(edited()).titles, ["Book 1 · Red Rising", "Book 4 · Iron Gold"]);
    }
  });

  it("preserves confirmed siblings when the series search times out after an exact title", async () => {
    const anchor = work(2, "Golden Son", "Red Rising", "2");
    const { binding, books, search } = catalog([anchor, first], []);
    search
      .mockImplementationOnce(async () => ({ ok: true, value: { books: [anchor, first] } }))
      .mockRejectedValueOnce(new Error("timeout"));
    await type("series", { query: "Golden Son" }, {}, testEnv({ CATALOG: binding }));
    assert.deepEqual(books.mock.calls, [[[anchor.id, first.id], true]]);
    assert.deepEqual(sections(edited()).titles, ["Book 1 · Red Rising", "Book 2 · Golden Son"]);
  });

  it("matches whole author credits, preserving commas and allowing genuine coauthors", async () => {
    const name = "Seasons";
    const { env } = catalog(
      [work(1, "Spring", name, "1", "Smith, Alice")],
      [
        work(2, "Wrong surname match", name, "2", "Smith, Bob"),
        work(3, "Wrong given name match", name, "3", "Jones, Alice"),
        { ...work(4, "Summer", name, "2"), authors: ["Brown, Tom", "Smith, Alice"] },
        work(5, "Autumn", name, "3", "Alice Smith"),
        work(6, "Wrong partial credit", "", "", "Smith"),
      ],
    );
    await type("series", { query: name }, { permissions: "0" }, env);
    const { menu, titles, text } = sections(edited());
    assert.deepEqual(titles, ["Book 1 · Spring", "Book 2 · Summer", "Book 3 · Autumn"]);
    assert.deepEqual(
      menu.options.map((o) => o.description),
      ["Smith, Alice", "Brown, Tom, Smith, Alice", "Alice Smith"],
    );
    assert.doesNotMatch(text, /Wrong/);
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
    assert.match(sections(reply).text, /^## Red Rising\n/);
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
    assert.match(sections(reply).text, /^## Wheel of Time\n/);
    assert.deepEqual(sections(reply).titles, ["Book 2 · The Great Hunt"]);
  });

  it("retains a trilogy membership even when the preferred label only shows the saga", async () => {
    const both = {
      ...first,
      series: [{ name: "Red Rising Saga", place: "1" }, ...first.series],
      display: { series: [{ name: "Red Rising Saga", place: "1" }], genres: [] },
    };
    const later = work(4, "Iron Gold", "Red Rising Saga", "4");
    const { env } = catalog([both, later], [both, later]);
    await type("series", { query: "Red Rising Trilogy" }, { permissions: "0" }, env);
    const page = sections(edited());
    assert.match(page.text, /^## Red Rising Trilogy\n-# 1 book found/);
    assert.deepEqual(page.titles, ["Book 1 · Red Rising"]);
    assert.doesNotMatch(page.text, /Iron Gold|Saga/);
  });

  it("keeps an explicitly named trilogy separate from the wider saga", async () => {
    const fourth = work(4, "Iron Gold", "Red Rising", "4");
    const { env, search } = catalog([first, fourth], [first, second]);
    await type("series", { query: "The Red Rising Trilogy" }, { permissions: "0" }, env);
    const reply = edited();
    assert.deepEqual(search.mock.calls[1], ['series:"red rising trilogy"', 25]);
    assert.match(sections(reply).text, /^## Red Rising Trilogy\n-# 2 books found/);
    assert.doesNotMatch(JSON.stringify(reply), /Iron Gold/);
  });

  it("recovers a series from field metadata when the initial names do not resolve", async () => {
    const { env } = catalog([], [first, second]);
    await type("series", { query: "Red Rising" }, { permissions: "0" }, env);
    const reply = edited();
    assert.match(sections(reply).text, /2 books found/);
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
    assert.match(reply, new RegExp("check:" + standAlone.id));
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
    assert.equal(sections(edited()).direct.length, 1);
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
    const { menu } = sections(reply);
    assert.equal(menu.options.length, 25);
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
      const details = edited() as unknown as Message;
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
    const { menu, text } = sections(reply);
    assert.equal(menu.options.length, MAX_BOOKS);
    assert.ok(menu.options.every((o) => o.label.length <= 100));
    assert.ok(text.length <= 4000);
    assert.doesNotMatch(text, /(?<!\\)@everyone/);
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
