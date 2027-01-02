// What linked libraries say about recommended books, end to end: signed
// commands in, stand-ins for the catalog and for Discord, and libraries over
// the real WebSocket.

import assert from "node:assert/strict";
import { sections } from "./test-support/sections.ts";
import { env as bindings } from "cloudflare:test";
import { afterEach, beforeEach, describe, it, vi } from "vitest";

import { seed } from "./test-support/fuzz.ts";
import type { CatalogBooks } from "./catalog.ts";
import type { Env } from "./env.ts";
import { MAX_FRAME, type AskedBook, type Suits } from "./frames.ts";
import { CLUB_TEXT, confirmMessage, detailMessage, MAX_CONTENT, TEXT } from "./render.ts";
import { MEMBER_MS, Routing } from "./routing.ts";
import { agreement, askedBook, fitting, MAX_ASKED, MAX_PER_LIBRARY } from "./tastes.ts";
import {
  buttonUrls,
  emptyRouting,
  FakeLibrary,
  fakeDiscord,
  ID,
  interact,
  link,
  SHUT,
  testEnv,
  type,
  type DiscordCall,
  type From,
} from "./test-support/bot.ts";

/** The catalog's books, the best match of every theme first. */
const SHELF = ["Lamp", "Keeper", "Storm", "Tide", "Rock", "Wreck"].map((title, at) => ({
  id: `W${"0".repeat(25)}${String(at)}`,
  title,
  authors: ["A. Writer"],
  score: 0.9 - at / 50,
  genres: ["Lighthouses"],
  series: [{ name: "Shore", place: "1" }],
  description: "A keeper hides.",
  audio: true,
  asin: `B00000000${String(at)}`,
}));

/** A stand-in for the catalog. */
const CATALOG: CatalogBooks = {
  suggest: () => Promise.resolve({ ok: true, value: [] }),
  find: () => Promise.resolve({ ok: true, value: [] }),
  search: () => Promise.resolve({ ok: true, value: { books: SHELF, meaning: true } }),
  books: (ids) =>
    Promise.resolve({ ok: true, value: SHELF.filter((book) => ids.includes(book.id)) }),
};

/** The routing store. */
let routing: Routing;

/** What the bot asked Discord. */
let discord: DiscordCall[];

beforeEach(async () => {
  routing = await emptyRouting();
  discord = fakeDiscord();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

/**
 * A member of the test server.
 *
 * @param at - Tells members apart.
 * @returns Where they send from.
 */
function member(at: number): From & { user: string } {
  return { permissions: "2048", user: String(210_000_000_000_000_000n + BigInt(at)) };
}

/**
 * The bindings with the catalog.
 *
 * @param extra - Bindings to replace.
 * @returns The bindings.
 */
function withCatalog(extra: Partial<Env> = {}): Env {
  return testEnv({ CATALOG, ...extra });
}

/**
 * Members who linked one library and used the bot in the test server.
 *
 * @param library - The library.
 * @param from - Number of the first.
 * @param count - How many.
 */
async function join(library: FakeLibrary, from: number, count: number): Promise<void> {
  for (let at = from; at < from + count; at++) {
    await link(routing, member(at).user, library.id);
    await type("nominations", {}, member(at));
  }
}

/**
 * Titles of the cards of the last answer.
 *
 * @returns The titles, without their numbers.
 */
function titles(): string[] {
  return sections(discord.at(-1)?.body ?? {}).titles.map((title) =>
    title.replace(/^[0-9]+\. /, ""),
  );
}

/** The order without anyone's taste. */
const PLAIN = ["Lamp", "Keeper", "Storm", "Tide", "Rock"];

/** A member's opinion: the fifth book, not the first. */
const OPINION = ["unlikely", "neutral", "neutral", "neutral", "likely", "unknown"];

describe("a club's recommendations", () => {
  it("follow the tastes of three members, and say nothing about it", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await join(library, 1, 3);
    const asking = type("recommend", { query: "lighthouses" }, member(1), withCatalog());
    const users = new Set<string>();
    for (let i = 0; i < 3; i++) {
      const ask = await library.answer({ kind: "tastes", books: OPINION });
      users.add(ask.user);
      assert.ok(ask.question.kind === "tastes");
      assert.equal(ask.question.books.length, 6);
      assert.deepEqual(ask.question.books[0], {
        title: "Lamp",
        asin: "B000000000",
        authors: "A. Writer",
        series: "Shore #1",
        genres: "Lighthouses",
        description: "A keeper hides.",
      });
    }
    await asking;
    assert.equal(users.size, 3);
    assert.deepEqual(titles(), ["Rock", "Keeper", "Storm", "Tide", "Wreck"]);
    assert.doesNotMatch(JSON.stringify(discord.at(-1)?.body), /taste|member/i);
    // Nothing of it is kept.
    const { results } = await bindings.ROUTING.prepare("SELECT * FROM club_members").all();
    assert.deepEqual(Object.keys(results[0] ?? {}), ["guild_id", "user_id", "seen_at"]);
  });

  it("do not follow two members, nor three of whom one has no opinion", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await join(library, 1, 2);
    await type("recommend", { query: "lighthouses" }, member(1), withCatalog());
    assert.deepEqual(titles(), PLAIN);
    await join(library, 3, 1);
    const asking = type("recommend", { query: "lighthouses" }, member(1), withCatalog());
    await library.answer({ kind: "tastes", books: OPINION });
    await library.answer({ kind: "tastes", books: OPINION });
    await library.answer({ kind: "tastes", books: OPINION.map(() => "unknown") });
    await asking;
    assert.deepEqual(titles(), PLAIN);
  });

  it("do without libraries that are away, busy or answer something else", async () => {
    const away = await FakeLibrary.register("Away");
    const odd = await (await FakeLibrary.register("Odd")).connect();
    await join(away, 1, 2);
    await join(odd, 3, 2);
    const env = withCatalog();
    const asking = type("recommend", { query: "lighthouses" }, member(1), env);
    await odd.answer({ kind: "done" });
    const dropped = await odd.answer({ kind: "refused", reason: "not_linked" });
    await asking;
    assert.deepEqual(titles(), PLAIN);
    // The library's word ends the link here as well.
    assert.deepEqual(await routing.librariesOf(dropped.user), []);
    await join(odd, 5, 2);
    await type(
      "recommend",
      { query: "lighthouses" },
      member(1),
      withCatalog({ LIMIT_TASTES: SHUT }),
    );
    assert.deepEqual(titles(), PLAIN);
  });

  it("give up on a silent library", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const stub = bindings.LIBRARIES.getByName(library.id);
    const question = { kind: "tastes", books: [{ title: "Lamp" }] } as const;
    assert.equal(await stub.exchange(ID.user, question, 20), "silent");
    const ask = await library.next();
    library.send({ type: "answer", nonce: ask["nonce"], answer: { kind: "tastes", books: [] } });
    assert.deepEqual(await library.next(), { type: "late", nonce: ask["nonce"] });
  });

  it("count only known opinions, and only from three on", () => {
    const say = (...books: ("likely" | "neutral" | "unlikely" | "unknown")[]): typeof books =>
      books;
    const three = [say("likely", "unlikely"), say("likely", "neutral"), say("neutral", "unknown")];
    assert.deepEqual(agreement(three, 3), [2 / 3, 0, 0]);
    assert.deepEqual(agreement([...three, say("unlikely", "unlikely")], 2), [1 / 4, -2 / 3]);
    assert.deepEqual(agreement([], 1), [0]);
  });
});

describe("the switch", () => {
  it("takes a person out of every club, also with a library linked later", async () => {
    assert.equal((await type("taste", { clubs: "off" })).data?.content, TEXT.noLink);
    const one = await FakeLibrary.register("One");
    const two = await FakeLibrary.register("Two");
    await join(one, 1, 1);
    const { user } = member(1);
    const tasters = (): ReturnType<Routing["tasters"]> => routing.tasters(ID.guild, 12, 4);
    assert.deepEqual(await tasters(), [{ user, library: one.id }]);
    const off = await type("taste", { clubs: "off" }, member(1));
    assert.equal(off.data?.content, TEXT.tasteOff);
    assert.deepEqual(await tasters(), []);
    await link(routing, user, two.id);
    await type("nominations", {}, member(1));
    assert.deepEqual(await tasters(), []);
    const count = await bindings.ROUTING.prepare("SELECT COUNT(*) AS n FROM club_members").first();
    assert.deepEqual(count, { n: 0 });
    const on = await type("taste", { clubs: "on" }, member(1));
    assert.equal(on.data?.content, TEXT.tasteOn);
    await type("nominations", {}, member(1));
    assert.equal((await tasters()).length, 1);
  });

  it("is named before a person links", () => {
    assert.match(confirmMessage("patron", "One", "h").content, /your taste may help.*`\/taste`/);
    assert.doesNotMatch(confirmMessage("server", "One", "h").content, /taste/);
  });
});

describe("a club's members", () => {
  it("are only those with a linked library, in a server that added the bot", async () => {
    const library = await FakeLibrary.register();
    await type("nominations", {}, member(1));
    await link(routing, member(2).user, library.id);
    await type("libraries", {}, { ...member(2), personal: true });
    await type("libraries", {}, { user: member(2).user });
    assert.deepEqual(await routing.tasters(ID.guild, 12, 4), []);
    await type("libraries", {}, member(2));
    assert.equal((await routing.tasters(ID.guild, 12, 4)).length, 1);
    assert.deepEqual(await routing.tasters("300000000000000009", 12, 4), []);
  });

  it("are asked in small numbers, each through their default library", async () => {
    const [one, two] = [await FakeLibrary.register("One"), await FakeLibrary.register("Two")];
    await join(one, 1, MAX_PER_LIBRARY + 2);
    await join(two, 1, 1);
    await routing.choose(member(1).user, two.id);
    const asked = await routing.tasters(ID.guild, MAX_ASKED, MAX_PER_LIBRARY);
    assert.equal(asked.filter((one_) => one_.library === one.id).length, MAX_PER_LIBRARY);
    assert.deepEqual(
      asked.filter((one_) => one_.library === two.id).map((one_) => one_.user),
      [member(1).user],
    );
    assert.equal((await routing.tasters(ID.guild, 2, MAX_PER_LIBRARY)).length, 2);
  });

  it("are forgotten with their last link, on request and after a while", async () => {
    const [one, two] = [await FakeLibrary.register("One"), await FakeLibrary.register("Two")];
    const left = async (): Promise<number | null> =>
      bindings.ROUTING.prepare("SELECT COUNT(*) AS n FROM club_members").first<number>("n");
    await join(one, 1, 3);
    await link(routing, member(1).user, two.id);
    await routing.unlink(member(1).user, one.id);
    assert.equal(await left(), 3);
    await routing.unlink(member(1).user, two.id);
    assert.equal(await left(), 2);
    await type("forget", {}, member(2));
    assert.equal(await left(), 1);
    const later = new Routing(bindings.ROUTING, () => Date.now() + MEMBER_MS + 1000);
    assert.deepEqual(await later.tasters(ID.guild, 12, 4), []);
    await routing.purge();
    assert.equal(await left(), 1);
    await later.purge();
    assert.equal(await left(), 0);
    await join(one, 4, 1);
    await routing.removeLibrary(one.id);
    await routing.purge();
    assert.equal(await left(), 0);
  });
});

describe("how one book suits a person", () => {
  /**
   * Chooses a book in the menu.
   *
   * @param at - Which one.
   * @param env - Bindings.
   * @param from - Who chooses.
   * @returns The first answer.
   */
  function choose(
    at: number,
    env: Env = withCatalog(),
    from: From = {},
  ): ReturnType<typeof interact> {
    return interact(3, { custom_id: "suits", values: [SHELF[at]?.id ?? ""] }, from, env);
  }

  it("is told to them alone, with the price and a sample", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    await type("recommend", { query: "lighthouses" }, {}, withCatalog());
    const rows = discord.at(-1)?.body["components"] as {
      components: { custom_id: string; options: { label: string; value: string }[] }[];
    }[];
    const [menu] = rows.at(-1)?.components ?? [];
    assert.equal(menu?.custom_id, "suits");
    assert.deepEqual(menu.options[1], {
      label: "2. Keeper",
      value: SHELF[1]?.id,
      description: "A. Writer · Shore #1",
    });

    const first = choose(1, withCatalog(), member(0));
    assert.deepEqual(await first, { type: 5, data: { flags: 64 } });
    const unlinked = JSON.stringify(discord.at(-1)?.body);
    assert.match(unlinked, /Keeper/);
    assert.doesNotMatch(unlinked, /Maple Street|shop\.example|personal prices/);
    const answering = library.answer({
      kind: "suits",
      percent: 82,
      held: false,
      price: { amount: 1299, currency: "USD", url: "https://shop.example/a(b)" },
      sample: "https://cdn.example/s.mp3",
    });
    assert.deepEqual(await choose(1), { type: 5, data: { flags: 64 } });
    const { question, user } = await answering;
    assert.equal(user, ID.user);
    assert.ok(question.kind === "suits");
    assert.equal(question.book.asin, "B000000001");
    const result = JSON.stringify(discord.at(-1)?.body);
    assert.match(result, /Keeper/);
    assert.match(result, /82%/);
    assert.match(result, /12.*99 USD/);
    assert.deepEqual(buttonUrls(discord.at(-1)).sort(), [
      "https://cdn.example/s.mp3",
      "https://shop.example/a(b)",
    ]);
  });

  it("uses all confirmed Neuromancer formats for private prices, but only the requested recording for the member check", async () => {
    const row = {
      id: "W7Q6Q4RCW21YM7KJ0GPY1AJNMT1",
      title: "Neuromancer",
      authors: ["William Gibson"],
      audio: true,
      editions: [
        { format: "audio", isbn: "9780307969941" },
        { format: "print", isbn: "9780441569564" },
        { format: "ebook", isbn: "9781101146460" },
      ],
      audioIsbns: ["9780307969941", "9781004055050", "9781570420597"],
      ebookIsbns: ["9781101146460"],
    };
    const env = withCatalog({
      CATALOG: {
        ...CATALOG,
        books: async (ids) => ({ ok: true, value: ids.includes(row.id) ? [row] : [] }),
      },
    });
    const menu = { custom_id: "suits", values: [row.id] };
    const search =
      "https://itunes.apple.com/search?term=Neuromancer+William+Gibson&media=audiobook&entity=audiobook&country=us&limit=10";
    const lookup = (isbn: string) =>
      "https://itunes.apple.com/lookup?isbn=" + isbn + "&country=us&limit=2";
    discord = fakeDiscord((line) => {
      const url = line.split(" ")[1];
      if (url === search) return new Response(seed("apple_work", "recording.json"));
      if (url === lookup("9781101146460"))
        return Response.json({
          resultCount: 1,
          results: [{ kind: "ebook", trackId: 357924113, currency: "USD", price: 2.99 }],
        });
      if (url?.startsWith("https://itunes.apple.com/lookup?"))
        return Response.json({ resultCount: 0, results: [] });
      if (url?.startsWith("https://")) return new Response(null, { status: 404 });
      return new Response("{}");
    });
    assert.deepEqual(await interact(3, menu, {}, env), { type: 5, data: { flags: 64 } });
    const audio = "https://books.apple.com/us/audiobook/id1423809017";
    const ebook = "https://books.apple.com/us/book/id357924113";
    assert.deepEqual(buttonUrls(discord.at(-1)), [audio, ebook]);
    const text = JSON.stringify(discord.at(-1)?.body);
    assert.match(text, /Audio · Apple Books · US\$16\.99/);
    assert.match(text, /Ebook · Apple Books · US\$2\.99/);
    assert.deepEqual(
      discord
        .map((c) => c.line.split(" ")[1])
        .filter((url) => url?.startsWith("https://itunes.apple.com/")),
      [...row.audioIsbns.map(lookup), lookup("9781101146460"), search],
    );
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const member = "https://shop.example/recording";
    const answering = library.answer({
      kind: "suits",
      held: false,
      price: { amount: 899, currency: "USD", url: member },
    });
    assert.deepEqual(await interact(3, menu, {}, env), { type: 5, data: { flags: 64 } });
    const { question } = await answering;
    assert.ok(question.kind === "suits");
    assert.equal(question.book.isbn, row.audioIsbns[0]);
    assert.deepEqual(buttonUrls(discord.at(-1)), [member, ebook]);
    for (const call of discord.filter((c) => c.line.includes("https://"))) {
      assert.equal(call.authorization, null);
      assert.deepEqual(call.body, {});
      assert.ok(!call.line.includes(ID.user) && !call.line.includes(library.id));
      assert.doesNotMatch(call.line, /Maple|shop\.example|recording/);
    }
    discord.length = 0;
    const owned = library.answer({ kind: "suits", held: true });
    await interact(3, menu, {}, env);
    await owned;
    assert.ok(discord.every((c) => !c.line.includes("https://")));
    assert.match(JSON.stringify(discord.at(-1)?.body), /In your library/);
  });

  it("only combines audio identifiers when a single edition supplies both", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const ids = { asin: "B000000000", isbn: "9781470380281" };
    for (const confirmed of [false, true]) {
      const entry = {
        ...SHELF[0],
        ...ids,
        ...(confirmed ? { editions: [{ format: "audio", ...ids }] } : {}),
      };
      const env = withCatalog({
        CATALOG: { ...CATALOG, books: async () => ({ ok: true, value: [entry] }) },
      });
      const answering = library.answer({ kind: "suits", held: false });
      await choose(0, env);
      const { question } = await answering;
      assert.ok(question.kind === "suits");
      assert.equal(question.book.asin, ids.asin);
      assert.equal(question.book.isbn, confirmed ? ids.isbn : undefined);
      assert.deepEqual(buttonUrls(discord.at(-1)), []);
      assert.match(JSON.stringify(discord.at(-1)?.body), /No verified store prices/);
    }
  });

  it("keeps a match but hides library quotes and samples without an identified audiobook", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const price = { amount: 1234, currency: "EUR", url: "https://shop.example/recording" };
    for (const row of [
      // Unknown format despite a work-level identifier.
      { audio: false },
      // A listed edition without identifiers cannot borrow another recording's ASIN.
      { editions: [{ format: "audio" }] },
      { asin: "invalid", isbn: "9781470380280" },
      { audio: false, editions: [{ format: "print", isbn: "9780316069359" }] },
      { audio: false, editions: [{ format: "ebook", isbn: "9780316069359" }] },
      { asin: undefined, isbn: "9781470380281" },
    ]) {
      const entry = { ...SHELF[0], ...row };
      const env = withCatalog({
        CATALOG: { ...CATALOG, books: async () => ({ ok: true, value: [entry] }) },
      });
      const identified = row.isbn === "9781470380281";
      for (const modern of [false, true]) {
        discord = fakeDiscord((line) =>
          line.split(" ")[1] ===
          "https://itunes.apple.com/lookup?isbn=9780316069359&country=us&limit=2"
            ? new Response(seed("media", "book.json"))
            : new Response("{}"),
        );
        const answering = library.answer({
          kind: "suits",
          held: false,
          percent: 82,
          price,
          sample: "https://cdn.example/recording",
          ...(modern ? { offers: [{ ...price, store: "Shop", audience: "member" }] } : {}),
        });
        await choose(0, env);
        const { question } = await answering;
        assert.ok(question.kind === "suits");
        assert.equal(question.book.asin, undefined);
        const format = row.editions?.[0]?.format ?? (row.audio === false ? undefined : "audio");
        assert.equal(question.book.format, format);
        assert.equal(
          question.book.isbn,
          format === "print" || format === "ebook"
            ? "9780316069359"
            : identified
              ? row.isbn
              : undefined,
        );
        const displayed = JSON.stringify(discord.at(-1)?.body);
        assert.match(displayed, /82%/);
        if (identified) {
          assert.match(displayed, /EUR/);
          assert.match(displayed, /cdn\.example/);
        } else assert.doesNotMatch(displayed, /EUR|shop\.example|cdn\.example/);
        if (question.book.format === "ebook") assert.match(displayed, /Apple Books/);
      }
    }
  });

  it("says why it cannot tell", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const last = (): string | undefined => discord.at(-1)?.body.content;
    await choose(0, testEnv());
    assert.equal(last(), CLUB_TEXT.noDetails);
    await choose(0, withCatalog({ LIMIT_THEMES: SHUT }));
    assert.equal(last(), CLUB_TEXT.noDetails);
    const slow = await choose(0, withCatalog({ LIMIT_COMMANDS: SHUT }));
    assert.equal(slow.data?.content, TEXT.tooManyTries);
    for (const answer of [
      { kind: "refused", reason: "not_allowed" },
      { kind: "done" },
      { kind: "refused", reason: "not_linked" },
    ] as const) {
      const answering = library.answer(answer);
      await choose(0);
      await answering;
      assert.match(JSON.stringify(discord.at(-1)?.body), /couldn’t confirm availability/);
      assert.doesNotMatch(
        JSON.stringify(discord.at(-1)?.body),
        /In your library|Open in my library|Member price/,
      );
    }
    assert.deepEqual(await routing.librariesOf(ID.user), []);
    await link(routing, ID.user, (await FakeLibrary.register()).id);
    await choose(0);
    assert.match(JSON.stringify(discord.at(-1)?.body), /couldn’t confirm availability/);
  });

  it("asks a library for one book at a time", async () => {
    const library = await (await FakeLibrary.register()).connect();
    await link(routing, ID.user, library.id);
    const stub = bindings.LIBRARIES.getByName(library.id);
    const question = { kind: "suits", book: { title: "Keeper" } } as const;
    const first = stub.exchange(ID.user, question, 50);
    assert.equal(await stub.exchange(ID.user, question, 50), "busy");
    // Other questions still go through, and so does the next book.
    assert.equal(await stub.exchange(ID.user, { kind: "tastes", books: [] }, 50), "silent");
    assert.equal(await first, "silent");
    assert.equal(await stub.exchange(ID.user, question, 50), "silent");
  });

  it("cuts genres between characters", () => {
    const book = { id: "W1", title: "Keeper", authors: "A. Writer" };
    const details = { genres: ["\u{1F4DA}".repeat(150)] };
    const asked = askedBook(
      book as unknown as Parameters<typeof askedBook>[0],
      details as unknown as Parameters<typeof askedBook>[1],
    );
    assert.doesNotThrow(() => encodeURIComponent(asked.genres ?? "\ud800"));
  });

  it("fits in a message, whatever the library says", () => {
    const url = `https://shop.example/${"(".repeat(470)}`;
    const book = { title: "*".repeat(200), authors: "_".repeat(200), work: "W" + "0".repeat(26) };
    const text = (suits: Suits): string =>
      detailMessage({ book, details: undefined }, false, { library: "*".repeat(80), suits })
        .content;
    const long = { amount: 1e8, currency: "XQZ" };
    for (const link_ of [url, `https://shop.example/${"a".repeat(470)}`])
      assert.ok(
        text({ held: false, price: { ...long, url: link_ }, sample: link_ }).length <= MAX_CONTENT,
      );
    assert.doesNotMatch(text({ held: false, sample: url }), /\]\(/);
    assert.match(text({ held: true, price: long }), /In your library/);
    assert.doesNotMatch(text({ held: true, price: long }), /XQZ/);
    assert.match(text({ held: false, price: { amount: 500, currency: "JPY" } }), /¥500 JPY/);
    assert.match(text({ held: false, price: { amount: 0, currency: "USD" } }), /Lowest price Free/);
  });
});

describe("a list of books for a library", () => {
  it("fits in one message, and keeps the best books whole longest", () => {
    const details = {
      description: "é".repeat(220),
      genres: Array.from({ length: 64 }, () => "ü".repeat(200)),
      series: "ß".repeat(200),
      audio: true,
      isbn: "9780441172719",
    };
    const book = {
      work: "W0123456789ABCDEFGHJKMNPQRS",
      title: "語".repeat(200),
      authors: "語".repeat(200),
    };
    const size = (books: readonly AskedBook[]): number =>
      new TextEncoder().encode(JSON.stringify(books)).length;
    for (const count of [1, 5, 10, 25]) {
      const books = Array.from({ length: count }, () => askedBook(book, details));
      const kept = fitting(books);
      assert.ok(size(kept) < MAX_FRAME, String(count));
      assert.ok(kept.length > 0);
      assert.ok(kept.every((one) => one.title === book.title && one.isbn === details.isbn));
      assert.deepEqual(kept.at(-1)?.description === undefined, count > 5);
    }
    assert.deepEqual(askedBook({ ...book, title: "T", authors: "" }, undefined), { title: "T" });
  });
});
