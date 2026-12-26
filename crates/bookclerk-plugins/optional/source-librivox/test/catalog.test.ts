import { PluginError } from "./sdk.ts";
import { NOTHING, book, section, serve, type Answer } from "./fake.ts";

import assert from "node:assert/strict";
import { afterEach, beforeEach, mock, test } from "node:test";

import type { SearchCatalogParams } from "@bookclerk/plugin-sdk/workerd";

const catalog = await import("../src/catalog.ts");
const client = await import("../src/client.ts");
const records = await import("../src/records.ts");
const { publishedBooks } = await import("../src/books.ts");

beforeEach(() => {
  client.resetClient();
  // Requests are spaced by timers; only the pacing test looks at them.
  mock.method(globalThis, "setTimeout", (run: () => void) => {
    queueMicrotask(run);
    return 0;
  });
});
afterEach(() => mock.restoreAll());

/** A search as the host sends one. */
function asked(query: string, more: Partial<SearchCatalogParams> = {}): SearchCatalogParams {
  return { query, field: "any", limit: 20, page: 1, ...more } as SearchCatalogParams;
}

/** The ids of what a search finds. */
async function found(query: string, more: Partial<SearchCatalogParams> = {}): Promise<string[]> {
  return (await catalog.searchCatalog(asked(query, more))).map((hit) => hit.productId);
}

/** Answers title, author and archive searches from the given lists. */
function store(answers: { title?: Answer; author?: Answer; archive?: Answer }) {
  return serve((url) => {
    if (url.hostname === "archive.org") {
      return answers.archive ?? { response: { docs: [] } };
    }
    if (url.searchParams.has("title")) return answers.title ?? NOTHING;
    return answers.author ?? NOTHING;
  });
}

const EMMA = book({ id: "86", title: "Emma", slug: "emma-by-jane-austen" });

test("a title search leaves out the leading article and stops at a match", async () => {
  const seen = store({
    title: {
      books: [
        book({ id: "47", title: "Count of Monte Cristo", slug: "the-count-of-monte-cristo-by-x" }),
      ],
    },
  });
  const [hit] = await catalog.searchCatalog(asked("The Count of Monte Cristo"));
  assert.equal(hit?.productId, "47");
  assert.equal(hit?.title, "The Count of Monte Cristo");
  assert.equal(seen.urls.length, 1);
  assert.equal(seen.urls[0]?.searchParams.get("title"), "^Count of Monte Cristo");
});

test("words that start no title are looked up by author, ranked by what matches", async () => {
  const seen = store({
    author: { books: [book({ id: "253", title: "Pride and Prejudice" }), EMMA] },
  });
  assert.deepEqual(await found("emma austen"), ["86"]);
  assert.equal(seen.urls[1]?.searchParams.get("author"), "austen");
});

test("one word is looked up as a title and as an author", async () => {
  store({
    title: { books: [EMMA] },
    author: { books: [EMMA, book({ id: "9", title: "Emma", author: ["Ann", "Emma"] })] },
  });
  assert.deepEqual(await found("emma"), ["86", "9"]);
});

test("a word inside a title is found through the archive's search", async () => {
  const count = book({
    id: "47",
    title: "Count of Monte Cristo",
    slug: "the-count-of-monte-cristo",
  });
  const seen = serve((url) => {
    if (url.hostname === "archive.org") {
      return {
        response: {
          docs: [
            { title: "The Count of Monte Cristo" },
            { title: "Count of Monte Cristo (Version 3)" },
          ],
        },
      };
    }
    return url.searchParams.get("title") === "^Count of Monte Cristo"
      ? { books: [count] }
      : NOTHING;
  });
  assert.deepEqual(await found("monte cristo"), ["47"]);
  assert.equal(
    seen.urls[2]?.searchParams.get("q"),
    'collection:librivoxaudio AND title:("monte" AND "cristo")',
  );
  assert.equal(seen.urls.length, 4, "the same title is looked up once");
});

test("the archive's search failing finds nothing instead of failing", async () => {
  store({ archive: new Response("busy", { status: 500 }) });
  assert.deepEqual(await found("monte cristo"), []);
});

test("an author search asks for the author only", async () => {
  const seen = store({ author: { books: [EMMA] } });
  assert.deepEqual(await found("jane austen", { field: "author" }), ["86"]);
  assert.equal(seen.urls.length, 1);
});

test("searches LibriVox cannot answer make no request", async () => {
  const seen = store({});
  for (const field of ["narrator", "series", "genre"] as const) {
    assert.deepEqual(await found("x", { field }), []);
  }
  assert.deepEqual(await found("  "), []);
  assert.deepEqual(await found("?!"), []);
  assert.equal(seen.urls.length, 0);
});

test("a preferred language comes first, and pages slice the matches", async () => {
  store({
    title: {
      books: [
        book({ id: "1", title: "Faust eins", language: "English" }),
        book({ id: "2", title: "Faust eins", language: "German" }),
        book({ id: "3", title: "Faust eins", language: "English" }),
      ],
    },
  });
  assert.deepEqual(await found("faust eins", { language: "de" }), ["2", "1", "3"]);
  assert.deepEqual(await found("faust eins"), ["1", "2", "3"], "the kept answer is not reordered");
  assert.deepEqual(await found("faust eins", { limit: 2, page: 2 }), ["3"]);
  assert.deepEqual(await found("faust eins", { limit: 0 }), ["1", "2", "3"]);
});

test("details carry everything LibriVox says about a free book", async () => {
  serve(() => ({
    books: [
      book({
        id: "9845",
        title: "Count of Monte Cristo (Version 4 dramatic reading)",
        slug: "the-count-of-monte-cristo-version-4",
        extra: {
          translators: [{ id: "7", first_name: "", last_name: "Anon" }],
          totaltimesecs: 7260,
        },
        sections: [
          section(1, { playtime: "20" }),
          section(2),
          section(3, {
            readers: [
              { reader_id: "15", display_name: "Bob" },
              { reader_id: "14", display_name: "Kristin LeMoine" },
            ],
          }),
        ],
      }),
    ],
  }));
  const hit = await catalog.catalogDetail("9845");
  assert.ok(hit);
  assert.equal(hit.title, "The Count of Monte Cristo");
  assert.equal(hit.subtitle, "Version 4 dramatic reading");
  assert.equal(hit.expressionKind, "dramatisation");
  assert.deepEqual(hit.identifiers, [{ scheme: "sourceEdition", value: "librivox:9845" }]);
  assert.equal(hit.priceCents, 0n);
  assert.equal(hit.priceLabel, "Free");
  assert.equal(hit.lengthMinutes, 121n);
  assert.equal(hit.language, "en");
  assert.equal(hit.coverUrl, "https://www.archive.org/download/covers/some.jpg");
  assert.equal(hit.sampleUrl, "https://archive.org/download/some_item/part_2_64kb.mp3");
  assert.deepEqual(hit.genres, [{ path: [{ name: "Romance" }] }]);
  assert.deepEqual(
    hit.credits.map(({ name, role, storeContributorId }) => [name, role, storeContributorId]),
    [
      ["Jane Austen", "author", "author-155"],
      ["Anon", "translator", "author-7"],
      ["Kristin LeMoine", "narrator", "reader-14"],
      ["Bob", "narrator", "reader-15"],
    ],
  );
});

test("an id LibriVox cannot have makes no request, an unknown one names no book", async () => {
  const seen = serve(() => NOTHING);
  for (const id of ["", "047", "abc", "1234567890"]) {
    assert.equal(await catalog.catalogDetail(id), null);
  }
  assert.equal(seen.urls.length, 0);
  assert.equal(await catalog.catalogDetail("5"), null);
});

test("every known book is priced free without a request", async () => {
  const seen = serve(() => ({ books: [EMMA] }));
  await catalog.catalogDetail("86");
  const answers = catalog.purchaseAnswers([
    { productId: "86" },
    { productId: "87" },
    { title: "Emma", authors: ["Jane Austen"] },
  ] as never);
  assert.equal(answers[0]?.hint?.url, "https://librivox.org/emma-by-jane-austen/");
  assert.equal(answers[0]?.hint?.title, "Emma");
  assert.equal(answers[1]?.hint?.priceCents, 0n);
  assert.equal(answers[1]?.hint?.url, undefined);
  assert.equal(answers[2]?.hint, null);
  assert.equal(seen.urls.length, 1);
});

test("the feed lists the last month's recordings, newest first", async () => {
  const seen = serve(() => ({
    books: [EMMA, book({ id: "900", title: "Later" }), book({ id: "95", title: "Between" })],
  }));
  const [feed] = catalog.listFeeds().feeds;
  const page = await catalog.readFeed({
    feedId: feed?.feedId ?? "",
    cursor: "",
    limit: 2,
  } as never);
  assert.deepEqual(
    page.entries.map(({ rank, hit }) => [rank, hit.productId]),
    [
      [1, "900"],
      [2, "95"],
    ],
  );
  const since = Number(seen.urls[0]?.searchParams.get("since"));
  assert.equal(since % 86_400, 0);
  assert.ok(Date.now() / 1000 - since >= catalog.FEED_DAYS * 86_400);
  await assert.rejects(catalog.readFeed({ feedId: "no", cursor: "", limit: 0 } as never), {
    code: "not_found",
  });
  await assert.rejects(catalog.readFeed({ feedId: "new", cursor: "2", limit: 0 } as never), {
    code: "invalid_cursor",
  });
});

test("titles split into title, article and edition", () => {
  const { splitTitle } = records;
  assert.deepEqual(splitTitle("Emma (version 4)"), { title: "Emma", edition: "Version 4" });
  assert.deepEqual(splitTitle("Silvia (Recuerdos del Valois)"), {
    title: "Silvia (Recuerdos del Valois)",
  });
  assert.deepEqual(
    splitTitle("Tale of Two Cities", "https://librivox.org/a-tale-of-two-cities-by-x/"),
    {
      title: "A Tale of Two Cities",
    },
  );
  assert.deepEqual(splitTitle("Emma", "https://librivox.org/emma-by-x/"), { title: "Emma" });
  assert.deepEqual(splitTitle("Emma", "https://librivox.org/"), { title: "Emma" });
});

test("languages without a code keep their name, and a mix has none", () => {
  assert.equal(records.bookLanguage("German"), "de");
  assert.equal(records.bookLanguage("Multilingual"), undefined);
  assert.equal(records.bookLanguage("Some Dialect"), "Some Dialect");
});

test("a book with no usable section has no sample", () => {
  const [read] = publishedBooks({
    books: [
      book({
        id: "3",
        title: "X",
        sections: [section(1, { listen_url: "" }), section(2, { playtime: "99999" })],
      }),
    ],
  });
  assert.ok(read);
  assert.equal(records.sampleOf(read), undefined);
});

test("an answer that is not LibriVox's is unavailable", async () => {
  for (const answer of [{}, new Response("<html>"), new Response("no", { status: 502 })]) {
    client.resetClient();
    serve(() => answer);
    await assert.rejects(catalog.catalogDetail("86"), { code: "unavailable" });
    mock.restoreAll();
  }
});

test("a rate limit is passed on and pauses later requests", async () => {
  const seen = serve(() => new Response("slow", { status: 429, headers: { "retry-after": "60" } }));
  const limited = (err: unknown): boolean =>
    err instanceof PluginError && err.code === "rate_limited";
  await assert.rejects(catalog.catalogDetail("86"), limited);
  await assert.rejects(catalog.catalogDetail("87"), limited);
  assert.equal(seen.urls.length, 1, "the second lookup waits out the pause");
});

test("Retry-After is seconds or a date, at most a day", () => {
  assert.equal(client.retryAfterMs("5"), 5000);
  assert.equal(client.retryAfterMs("999999999"), 86_400_000);
  assert.equal(client.retryAfterMs("Wed, 21 Oct 2015 07:28:00 GMT"), 0);
  assert.equal(client.retryAfterMs("soon"), undefined);
  assert.equal(client.retryAfterMs(null), undefined);
});
