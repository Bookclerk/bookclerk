// Pure Discord rendering checks. These examples exercise no network or account.
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import type { BookDetails } from "./catalog.ts";
import type { Book, Offer } from "./frames.ts";
import {
  addedMessage,
  booksMessage,
  catalogMessage,
  detailMessage,
  EPHEMERAL,
  helpMessage,
  MAX_CONTENT,
  SUPPRESS_EMBEDS,
  themeMessage,
  type Message,
  type Recommended,
} from "./render.ts";

/** A public work with two editions that must never share prices. */
const BOOK = { title: "Red Rising", authors: "Pierce Brown", work: "W" + "1".repeat(26) };
/** Public listing URL for an edition-specific price. */
const APPLE = "https://books.apple.com/us/audiobook/id1639989728";
/** The only permitted public lookup parameter identifies the ebook. */
const GOOGLE = "https://play.google.com/store/books/details?id=abc_DB-3";
/** A local work link that must stay confined to its own private result. */
const LIBRARY = "https://library.example.org/books/wrk_1";
/** Public shelf data. No membership state is embedded here. */
const DETAILS: BookDetails = {
  audio: true,
  description: "Darrow mines on Mars. Then the world changes.",
  series: "Red Rising #1",
  published: "2014",
  narrators: ["Tim Gerard Reynolds"],
  minutes: 972,
  formats: ["audio", "ebook", "print"],
  editions: [
    { format: "audio", isbn: "9781470380281", asin: "B00I2VWW5U" },
    { format: "ebook", isbn: "9780316069359" },
    { format: "print", isbn: "9780441172719" },
  ],
  offers: [
    { store: "Apple Books", format: "audio", price: "$11.99", url: APPLE },
    { store: "Google Play", format: "ebook", price: "$3.99", url: GOOGLE },
  ],
  genres: ["Science fiction"],
  cover: "attachment://cover-351.jpg",
};
/** A display-only sample. */
const ENTRY: Recommended = { book: BOOK, details: DETAILS };
/** A connected store quote with an explicit redemption cost. */
const MEMBER: Offer = {
  amount: 499,
  currency: "USD",
  store: "Audible",
  audience: "member",
  credits: 1,
  observedAt: "2026-11-01T09:00:00Z",
  url: "https://www.audible.com/pd/B00I2VWW5U",
};

/**
 * Checks combined text budgets as Discord sees them, after escaping.
 *
 * @param payload - Final message ready to send.
 */
function valid(payload: Message): void {
  assert.deepEqual(payload.allowed_mentions, { parse: [] });
  assert.ok(payload.content.length <= MAX_CONTENT);
  const cards = payload.embeds ?? [];
  if (cards.length > 0) assert.equal(payload.flags & SUPPRESS_EMBEDS, 0);
  assert.ok(cards.length <= 10);
  let total = 0;
  for (const card of cards) {
    assert.ok(card.title.length > 0 && card.title.length <= 256);
    assert.ok((card.description?.length ?? 0) <= 4096);
    total += card.title.length + (card.description?.length ?? 0);
    for (const field of card.fields ?? []) {
      assert.ok(field.name.length <= 256 && field.value.length <= 1024);
      total += field.name.length + field.value.length;
    }
  }
  assert.ok(total <= 6000, String(total));
  assert.ok(payload.components.length <= 5);
  const ids = new Set<string>();
  for (const row of payload.components) {
    assert.ok(row.components.length > 0 && row.components.length <= 5);
    for (const component of row.components) {
      if ("custom_id" in component) {
        assert.ok(component.custom_id.length <= 100);
        assert.ok(!ids.has(component.custom_id));
        ids.add(component.custom_id);
      }
      if (component.type === 3) {
        assert.equal(row.components.length, 1);
        assert.ok(component.options.length > 0 && component.options.length <= 25);
        assert.equal(new Set(component.options.map((o) => o.value)).size, component.options.length);
        for (const option of component.options) {
          assert.ok(option.label.length <= 100 && option.value.length <= 100);
          assert.ok((option.description?.length ?? 0) <= 100);
        }
      } else {
        assert.ok(component.label.length <= 80);
        if (component.style === 5) assert.ok(component.url.length <= 512);
      }
    }
  }
}

/**
 * Reads only clickable web destinations.
 *
 * @param payload - Rendered response.
 * @returns Canonical link targets in button order.
 */
function urls(payload: Message): string[] {
  return payload.components.flatMap((row) =>
    row.components.flatMap((c) => ("url" in c ? [c.url] : [])),
  );
}

/** Verifies that help always offers a private action and a route back. */
describe("help cards", () => {
  it("uses the same five help topics with or without embeds", () => {
    const topics = ["books", "podcasts", "account", "club", "server"] as const;
    for (const topic of topics) {
      const rich = helpMessage(topic);
      const text = helpMessage(topic, false);
      valid(rich);
      valid(text);
      assert.equal(rich.flags, EPHEMERAL);
      assert.equal(text.flags, EPHEMERAL | SUPPRESS_EMBEDS);
      assert.equal(rich.embeds?.length, 1);
      assert.equal(rich.embeds[0]?.color, 0x4c_b6_b0);
      assert.equal(rich.embeds[0]?.thumbnail?.url, "https://bookclerk.app/favicon-96x96.png");
      assert.deepEqual(text.embeds, []);
      assert.ok(text.content.includes(rich.embeds[0]?.title ?? ""));
      assert.deepEqual(rich.components, text.components);
      assert.deepEqual(
        rich.components[0]?.components.map((c) => ("custom_id" in c ? c.custom_id : undefined)),
        ["form:search", "form:podcasts", "form:recommend"],
      );
      const menu = rich.components[1]?.components[0];
      assert.ok(menu?.type === 3 && menu.custom_id === "help");
      assert.deepEqual(
        menu.options.map((o) => o.value),
        topics,
      );
      assert.ok(menu.options.every((option) => option.emoji?.name));
      assert.equal(
        menu.options.find((option) => option.value === "account")?.label,
        "Link your library",
      );
    }
    assert.deepEqual(
      helpMessage().embeds?.[0]?.fields?.map(({ name }) => name),
      [
        "Find a specific book",
        "Find a podcast",
        "Get ideas for the club",
        "Have a Bookclerk library?",
      ],
    );
    const text = helpMessage("books", false).content;
    assert.match(text, /scope:global/);
    assert.match(text, /Only you see results/);
    assert.match(text, /\/link.*private suggestions/);
    assert.match(text, /everyone sees the theme/);
    assert.match(text, /\/podcasts/);
    assert.match(helpMessage("account", false).content, /\/recommend.*without a theme/);
  });
});

describe("ranked books", () => {
  it("keeps all ten choices with author and position behind three compact cards", () => {
    const books = Array.from({ length: 10 }, (_, i) => ({
      ...BOOK,
      work: "W" + String(i).repeat(26),
    }));
    const reply = catalogMessage(
      { books, titlesOnly: false },
      new Map(books.map((book) => [book.work, DETAILS])),
    );
    valid(reply);
    assert.equal(reply.embeds?.length, 3);
    assert.match(reply.content, /Showing 3 of 10/);
    assert.equal(reply.embeds[0]?.thumbnail?.url, DETAILS.cover);
    assert.match(
      reply.embeds[0]?.description ?? "",
      /Pierce Brown.*\nRed Rising \\#1 · Audiobook · Ebook · Print\nDarrow/,
    );
    assert.equal(reply.components[0]?.components.length, 3);
    const first = reply.components[0]?.components[0];
    assert.ok(first && "custom_id" in first && first.custom_id === "details:" + books[0]?.work);
    const menu = reply.components.at(-1)?.components[0];
    assert.ok(menu?.type === 3 && menu.custom_id === "suits");
    assert.deepEqual(
      menu.options.map((o) => o.value),
      books.map((book) => book.work),
    );
    assert.match(menu.options[0]?.description ?? "", /Pierce Brown · Red Rising #1/);
    assert.doesNotMatch(JSON.stringify(reply), /nominate|\.apple\.com|\.google\.com|11\.99/);
  });

  it("retains detail routes if embeds or optional enrichment are missing", () => {
    for (const cards of [true, false]) {
      const payload = catalogMessage({ books: [BOOK], titlesOnly: true }, new Map(), cards);
      valid(payload);
      assert.match(payload.content, /titles only/);
      if (!cards) assert.match(payload.content, /Red Rising.*Pierce Brown/);
      assert.match(JSON.stringify(payload), /details:W/);
      assert.doesNotMatch(JSON.stringify(payload), /Audiobook|Formats|undefined|thumbnail/);
    }
  });

  it("exposes nominations only to a club and never shares offers", () => {
    const entries = Array.from({ length: 5 }, (_, i) => ({
      ...ENTRY,
      book: { ...BOOK, work: "W" + String(i).repeat(26) },
    }));
    for (const cards of [true, false])
      for (const buttons of [true, false]) {
        const answer = themeMessage("funny @everyone", entries, { cards, buttons });
        valid(answer);
        assert.match(answer.content, /funny \\@everyone/);
        assert.equal(answer.embeds?.length ?? 0, cards ? 3 : 0);
        assert.equal(JSON.stringify(answer).includes("nominate:"), buttons);
        assert.equal(urls(answer).length, 0);
        assert.doesNotMatch(JSON.stringify(answer), /11\.99|3\.99|member/i);
      }
  });
});

describe("private editions and prices", () => {
  it("shows only the current format’s price, runtime, narrator and trusted attachment", () => {
    const audio = detailMessage(ENTRY);
    valid(audio);
    assert.deepEqual(urls(audio), [APPLE]);
    assert.equal(audio.embeds?.[0]?.thumbnail?.url, DETAILS.cover);
    assert.match(
      audio.embeds?.[0]?.description ?? "",
      /16 h 12 min.*2014\nNarrated by Tim Gerard Reynolds/,
    );
    assert.match(JSON.stringify(audio), /format:ebook:W/);
    assert.match(JSON.stringify(audio), /Apple Books · \$11\.99/);
    const ebook = detailMessage(ENTRY, true, undefined, "ebook");
    valid(ebook);
    assert.deepEqual(urls(ebook), [GOOGLE]);
    assert.doesNotMatch(JSON.stringify(ebook), /16 h|Narrated by|11\.99/);
    const print = detailMessage(ENTRY, false, undefined, "print");
    valid(print);
    assert.deepEqual(urls(print), ["https://www.thriftbooks.com/browse/?b.search=9780441172719"]);
    assert.doesNotMatch(JSON.stringify(print), /B00I2VWW5U|11\.99|3\.99/);
  });

  it("does not infer availability from an identifier alone or render stale choices", () => {
    const entry = {
      book: BOOK,
      details: { audio: false, series: "", genres: [], description: "", asin: "B00I2VWW5U" },
    };
    assert.deepEqual(urls(detailMessage(entry)), []);
    assert.deepEqual(urls(detailMessage(entry, true, undefined, "ebook")), []);
    const lookups = detailMessage({ book: BOOK, details: { ...DETAILS, offers: [] } });
    assert.deepEqual(urls(lookups), [
      MEMBER.url,
      "https://www.thriftbooks.com/browse/?b.search=9781470380281",
    ]);
  });

  it("displays a sparse edition without inferring a format or showing subject prefixes", () => {
    const details = {
      audio: false,
      series: "",
      description: "",
      genres: ["series:Red Rising", "franchise:Red Rising", "genre:science fiction"],
      unspecified: { isbn: "9781473642409", imprint: "Hodder & Stoughton · 2014" },
    };
    const reply = detailMessage({ book: BOOK, details });
    valid(reply);
    const text = reply.embeds?.[0]?.description ?? "";
    assert.match(text, /science fiction/);
    assert.doesNotMatch(text, /series:|genre:|franchise:|Audiobook|Print|Ebook/);
    assert.match(text, /Format not listed.*2014.*9781473642409/);
    assert.deepEqual(urls(reply), ["https://www.thriftbooks.com/browse/?b.search=9781473642409"]);
  });

  it("confines a legacy price and audio sample to the audiobook", () => {
    const sample = "https://store.example.org/clip.mp3";
    const legacy = { library: "Shelf", suits: { held: false, price: MEMBER, sample } };
    const audio = detailMessage(ENTRY, true, legacy, "audio");
    assert.deepEqual(urls(audio), [sample, MEMBER.url, APPLE]);
    assert.match(audio.content, /Lowest price/);
    for (const format of ["ebook", "print"] as const) {
      const selected = detailMessage(ENTRY, true, legacy, format);
      assert.doesNotMatch(JSON.stringify(selected), /Lowest price|clip\.mp3|audible\.com|4\.99/);
      assert.deepEqual(urls(selected), [
        format === "ebook" ? GOOGLE : "https://www.thriftbooks.com/browse/?b.search=9780441172719",
      ]);
    }
  });

  it("puts the reader’s price first, keeps credit costs separate and shows observation time", () => {
    const regular: Offer = { ...MEMBER, audience: "public", amount: 1299 };
    const answer = detailMessage(ENTRY, true, {
      library: "Shelf",
      suits: {
        held: false,
        percent: 72,
        offers: [regular, MEMBER],
        sample: "https://store.example.org/sample.mp3",
      },
    });
    valid(answer);
    assert.match(answer.content, /72%/);
    assert.ok(answer.content.indexOf("Member") < answer.content.indexOf("Public"));
    assert.match(answer.content, /USD or 1 credit · <t:[0-9]+:R>/);
    assert.equal(answer.content.match(/credit/g)?.length, 1);
    assert.deepEqual(urls(answer), ["https://store.example.org/sample.mp3", MEMBER.url, APPLE]);
    assert.match(JSON.stringify(answer), /audible\.com · \$4\.99/);
  });

  it("replaces all store buttons when a holding is confirmed, regardless of a stale price", () => {
    for (const libraryUrl of [
      LIBRARY,
      "https://localhost/books/wrk_1",
      LIBRARY + "?token=secret",
      "https://staff:secret@library.example.org/books/wrk_1",
    ]) {
      const response = detailMessage(ENTRY, true, {
        library: "My library",
        suits: { held: true, offers: [MEMBER], price: MEMBER, libraryUrl },
      });
      valid(response);
      assert.match(response.content, /In your library/);
      assert.deepEqual(urls(response), libraryUrl === LIBRARY ? [LIBRARY] : []);
      assert.doesNotMatch(JSON.stringify(response), /Audible|11\.99|Member|secret|localhost/);
      assert.match(JSON.stringify(response), /format:ebook:W/);
    }
    const offline = detailMessage(ENTRY, true, { library: "My library" });
    assert.match(offline.content, /couldn’t confirm/);
    assert.deepEqual(urls(offline), []);
  });

  it("blocks malformed public cover, store and sample links", () => {
    const offers: NonNullable<BookDetails["offers"]> = [
      { store: "Google", price: "$0", url: GOOGLE + "&token=secret", format: "ebook" },
      {
        store: "Google",
        price: "$0",
        url: "https://staff:password@play.google.com/store/books/details?id=A",
        format: "ebook",
      },
      { store: "Apple", price: "$0", url: APPLE, format: "ebook" },
    ];
    const reply = detailMessage(
      { book: BOOK, details: { ...DETAILS, cover: "https://private.local/secret", offers } },
      true,
      {
        library: "My library",
        suits: {
          held: false,
          offers: [{ ...MEMBER, url: "https://store.example.org/?token=secret" }],
          sample: "https://private.local/sample",
        },
      },
      "ebook",
    );
    valid(reply);
    assert.doesNotMatch(
      JSON.stringify(reply),
      /thumbnail|secret|private\.local|staff|\.apple\.com/,
    );
  });
});

describe("library messages", () => {
  it("keeps sealed handles private and never exports them to the new arrivals channel", () => {
    const book: Book = {
      title: BOOK.title,
      authors: [BOOK.authors],
      workId: "X".repeat(91),
      held: true,
      libraryUrl: LIBRARY,
      series: "Saga",
      seriesPosition: "2.5",
      formats: ["ebook"],
      description: "A private blurb.",
    };
    const list = { books: [book], more: 0 };
    const reply = booksMessage("search", "Home", list);
    valid(reply);
    assert.match(reply.embeds?.[0]?.description ?? "", /Saga · Book 2\\\.5 · Ebook/);
    assert.match(JSON.stringify(reply), /ld:X{91}/);
    assert.deepEqual(urls(reply), []);
    assert.deepEqual(urls(booksMessage("detail", "Home", list)), [LIBRARY]);
    const shared = addedMessage("Home", list);
    assert.doesNotMatch(JSON.stringify(shared), /X{91}|wrk_1|private blurb/);
    const legacy = booksMessage("recommend", "Home", {
      books: [{ ...book, workId: "wrk_1" }],
      more: 0,
    });
    assert.doesNotMatch(JSON.stringify(legacy), /wrk_1/);
  });

  it("fits ten worst-case books, six offers and a long escaped synopsis with or without cards", () => {
    const value = "👋*[@everyone]~^_".repeat(300);
    const full = {
      ...DETAILS,
      description: value,
      genres: Array.from({ length: 8 }, () => value),
      series: value,
      narrators: [value],
    };
    const book = { ...BOOK, title: value, authors: value };
    const entries = Array.from({ length: 10 }, (_, i) => ({
      ...book,
      work: "W" + String(i).repeat(26),
    }));
    const list = {
      books: entries.map((item) => ({
        title: item.title,
        authors: [item.authors],
        series: value,
        description: value,
        formats: DETAILS.formats ?? [],
      })),
      more: 99,
    };
    const offers = Array.from({ length: 6 }, (_, i) => ({
      ...MEMBER,
      store: value,
      url: "https://shop.example.org/" + String(i),
    }));
    for (const cards of [true, false]) {
      valid(booksMessage("recommend", value, list, cards));
      valid(
        catalogMessage(
          { books: entries, titlesOnly: false },
          new Map(entries.map((e) => [e.work, full])),
          cards,
        ),
      );
      valid(
        detailMessage({ book, details: full }, cards, {
          library: value,
          suits: { held: false, offers, sample: "https://sample.example.org/1" },
        }),
      );
    }
  });
});
