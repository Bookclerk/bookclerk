/** Round-trip publication, filtering, evidence updates and the cross-language conformance corpus. */
import type { RecordAnswer } from "./records.ts";
import { reverseLinks } from "./scripts/field-links.ts";
import assert from "node:assert/strict";
import { hash } from "node:crypto";
import { URL } from "node:url";
import { readFileSync } from "node:fs";
import { it, vi } from "vitest";
import { formatId } from "./ids.ts";
import { ENTRY, FieldMaps, parseFields } from "./field-search.ts";
import { buildFields, updateFields } from "./scripts/field-pack.ts";
import { FieldDocument, workDocument } from "./scripts/field-documents.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { unifiedSearch, verifiedFields, type BookSources } from "./unified-search.ts";
import { REVISION, searchSet, vectorOf } from "./test-support/search-set.ts";
import { searchBooks, CenterCache } from "./search.ts";
import { bookQuery } from "./book-query.ts";
import { describeTheme } from "./recommendation.ts";

/** Stable ids identical to the binary fixture's row keys. */
function id(n: number, kind: "edition" | "work" = "work") {
  const bytes = new Uint8Array(16);
  new DataView(bytes.buffer).setUint32(12, n);
  return formatId({ kind, bytes });
}

/** Basic public name projection. */
function doc(n: number, title: string, author: string) {
  const d = new FieldDocument("work", id(n), title);
  d.add("title", title);
  d.add("author", author);
  d.add("identifier", id(n));
  return d;
}

/** The same small collection as the Rust library fixture. */
function shelf() {
  const dune = doc(1, "Dune", "Frank Herbert");
  dune.add("isbn", "9780441172719");
  dune.add("subject", "Ecology");
  dune.add("genre", "Science fiction");
  dune.add("language", "eng");
  dune.add("position", "1.5");
  dune.add("description", "a desert planet");
  const eye = doc(2, "The Eye of the World", "Robert Jordan");
  eye.add("narrator", "Michael Kramer");
  eye.add("series", "The Wheel of Time");
  eye.add("position", "1");
  eye.add("publisher", "Orbit");
  eye.add("media", "audio");
  const hobbit = doc(3, "The Hobbit", "J.R.R. Tolkien");
  hobbit.add("genre", "Fantasy");
  hobbit.add("position", "123");
  return [
    dune,
    eye,
    hobbit,
    doc(4, "Small Gods", "Terry Pratchett"),
    doc(5, "Small Town Gods", "Ann"),
    doc(6, "Fantasy Abridged", "Ann"),
    doc(7, "Foundation", "Isaac Asimov"),
    doc(8, "Dragons", "Ann"),
    doc(9, "Les Misérables", "Victor Hugo"),
    doc(10, "東京旅行", "Ann"),
    doc(11, "旅程の終わり", "Ann"),
    doc(12, "Spider-Man", "Ann"),
    doc(13, "L'Étranger", "Camus"),
  ];
}

/** Service without a semantic generation. */
function source(files: Map<string, Uint8Array>): BookSources {
  return {
    fields: "base",
    maps: new FieldMaps(),
    read: memoryRanges(files),
    vector: async () => undefined,
    retrieve: undefined,
  };
}

it("expands whole combinations in either order and preserves narrower instructions", () => {
  for (const key of [
    "Snarky space",
    "sarcastic SPACE travel",
    "space opera satire",
    "snarky sci-fi",
  ])
    assert.match(describeTheme(key)?.query ?? "", /sarcastic .*space voyage/);
  for (const key of [
    "funny sci-fi",
    "humorous sci fi",
    "science fiction comedy",
    "witty scifi",
    "funny sci‑fi",
  ])
    assert.match(describeTheme(key)?.query ?? "", /comic space voyage/);
  assert.match(describeTheme("cosy mysteries")?.query ?? "", /sleuth/);
  assert.match(describeTheme("romantasy")?.query ?? "", /magic/);
  assert.equal(describeTheme("fantasy romance")?.query, describeTheme("romantasy")?.query);
  for (const key of [
    "cult classic sci-fi",
    "Cult-Classics Sci Fi",
    "science fiction cult classics",
    "cult scifi classics",
  ]) {
    assert.equal(
      describeTheme(key)?.query,
      "a cult classic science fiction novel exploring alien worlds and dystopian technology",
    );
  }
  assert.match(
    describeTheme("science fiction classics")?.query ?? "",
    /^a classic science fiction/,
  );
  for (const prompt of [
    "Dune",
    "Red Rising",
    "Cult Classic",
    "Frank Herbert",
    "Neuromancer",
    "9780441172719",
    "B000000001",
    "cult leader sci-fi",
    "cult classic movies",
    "cult classic sci-fi -horror",
    "cult classic sci-fi author:Herbert",
    '"cult classic sci-fi"',
    "cult classic science fiction OR fantasy",
    "survival on Mars",
    "outer space",
    "cozy horror",
    "funny sci-fi -author:Adams",
    'genre:"science fiction" genre:humorous',
    '"snarky space"',
    "space OR funny",
    "funny sci-fi near Jupiter",
    "funny sci-fi -audio",
    "not a cozy mystery",
  ])
    assert.equal(describeTheme(prompt), undefined, prompt);
});

it("preserves field filters and field-only titles even in recommendation mode", async () => {
  const files = new Map<string, Uint8Array>();
  const item = doc(1, "Cult Classic Sci-Fi", "M. Writer");
  item.add("media", "print");
  await buildFields(memoryBucket(files), "work", "base", [item]);
  const sources = source(files);
  const text = "cult classic sci-fi";
  const options = { recommend: true };
  const exact = await unifiedSearch(text, 1, [], sources, options);
  assert.equal(exact?.books[0]?.title, "Cult Classic Sci-Fi");
  const queries: string[] = [];
  sources.retrieve = async (words) => {
    queries.push(words);
    return { books: [], meaning: false };
  };
  const absent = await unifiedSearch(text, 1, ["media\0audio"], sources, options);
  assert.deepEqual(absent?.books, []);
  assert.deepEqual(queries, [text]);
});

it("answers the same public fixtures as the local library even without a model", async () => {
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", shelf());
  const sources = source(files);
  const shared = readFileSync(new URL("corpus/book_query/shared.tsv", import.meta.url), "utf8");
  for (const line of shared.trim().split("\n")) {
    const [query, expected] = line.split("\t");
    const answer = await unifiedSearch(query!, 10, [], sources);
    const titles = answer?.books.map((b) => b.title).sort();
    assert.deepEqual(titles, expected === "-" ? [] : expected!.split("|"), query);
  }
});

it("leaves review quotes and punctuation in pasted prose while reserving space for conditions", () => {
  const prose =
    '"A triumph" - The Times. title: DARE you, OR will you NOT, enter -the- maze? ' +
    "A boy wakes in a lift. ".repeat(8).trim();
  const plain = bookQuery(prose);
  assert.equal(plain.meaning, prose);
  assert.equal(plain.or, false);
  assert.equal(plain.arms[0]?.words.length, 32);
  assert.deepEqual(plain.arms[0]?.excluded, []);
  assert.deepEqual(plain.arms[0]?.required, []);
  const mixed = bookQuery(`A journey -author:Herbert ${prose}`);
  assert.equal(mixed.meaning, `A journey ${prose}`);
  assert.deepEqual(mixed.arms[0]?.excluded, [
    { field: "author", words: ["herbert"], together: false },
  ]);
  for (const query of [
    `author:"Frank Herbert" ${prose} -abridged`,
    `NOT abridged ${prose} author:"Frank Herbert"`,
  ]) {
    const parsed = bookQuery(query);
    assert.equal(parsed.meaning, prose);
    assert.equal(parsed.arms[0]?.words.length, 29);
    assert.deepEqual(parsed.arms[0]?.required, [
      { field: "author", words: ["frank", "herbert"], together: true },
    ]);
    assert.deepEqual(parsed.arms[0]?.excluded, [
      { field: undefined, words: ["abridged"], together: false },
    ]);
  }
});

it("skips ranking only when an entire sibling list fits the caller's page", async () => {
  const files = new Map<string, Uint8Array>();
  const rows = [1, 2, 3].map((n) => doc(n, "Volume " + n, "Reader"));
  for (const row of rows) row.add("series", "Outer Worlds");
  await buildFields(memoryBucket(files), "work", "base", rows);
  const sources = source(files);
  let calls = 0;
  sources.retrieve = async () => {
    calls++;
    return { meaning: false, books: [] };
  };
  const text = 'series:"Outer Worlds"';
  const options = { siblings: true };
  const complete = await unifiedSearch(text, 25, [], sources, options);
  assert.deepEqual(complete?.books.map((b) => b.id).sort(), [id(1), id(2), id(3)]);
  assert.equal(calls, 0);
  await unifiedSearch(text, 25, [], sources);
  await unifiedSearch(text, 2, [], sources, options);
  await unifiedSearch('title:"Volume"', 25, [], sources, options);
  assert.equal(calls, 3);
});

it("skips unrelated title reads for field-only conditions and bounds extra candidates", async () => {
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", [
    doc(1, "Dune", "Frank Herbert"),
    doc(2, "Herbert", "A. Writer"),
  ]);
  const sources = source(files);
  const limits: number[] = [];
  sources.retrieve = async (_text, limit) => {
    limits.push(limit);
    return {
      meaning: false,
      books: [{ id: id(2), title: "Herbert", authors: ["A. Writer"], score: 1 }],
    };
  };
  const author = await unifiedSearch("author:herbert", 10, [], sources);
  assert.deepEqual(
    author?.books.map((b) => b.title),
    ["Dune"],
  );
  assert.deepEqual(limits, []);
  await unifiedSearch('title:"Dune"', 10, [], sources);
  await unifiedSearch('series:"The Wheel of Time"', 10, [], sources);
  const hard = await unifiedSearch("Dune author:herbert", 10, [], sources);
  assert.deepEqual(
    hard?.books.map((b) => b.title),
    ["Dune"],
  );
  assert.deepEqual(limits, [5, 5, 10]);
});

it("keeps the lexical branches of a mixed OR without a field projection or a vector", async () => {
  const { files, manifest } = searchSet([
    { n: 1, title: "The Hobbit", authors: ["J.R.R. Tolkien"], near: { 0: 1 } },
    { n: 2, title: "Dune", authors: ["Frank Herbert"], near: { 1: 1 } },
    { n: 3, title: "Herbert", authors: ["A. Writer"], near: { 2: 1 } },
    ...Array.from({ length: 64 }, (_, n) => ({
      n: 10 + n,
      title: "Volume " + n,
      near: { [4 + (n % 10)]: 1 },
    })),
  ]);
  const readRange = memoryRanges(files);
  const sources: BookSources = {
    fields: undefined,
    maps: new FieldMaps(),
    read: readRange,
    vector: async () => assert.fail("OR must be lexical"),
    retrieve: (text, limit, vector) =>
      searchBooks(text, limit, vector, { manifest, centers: new CenterCache(), readRange }),
  };
  for (const query of ["tolkien OR author:herbert", "author:herbert OR tolkien"]) {
    const result = await unifiedSearch(query, 10, [], sources);
    assert.deepEqual(result?.books.map((book) => book.title).sort(), ["Dune", "The Hobbit"]);
  }
});

it("fills an author prefix even with exact credits, without admitting title matches", async () => {
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", [
    doc(1, "Green", "A. Herb"),
    doc(2, "Dune", "Frank Herbert"),
    doc(3, "Herbert", "A. Writer"),
  ]);
  const result = await unifiedSearch("author:herb", 10, [], source(files));
  assert.deepEqual(result?.books.map((book) => book.title).sort(), ["Dune", "Green"]);
});

it("fills short pages for positional names without relaxing fields, phrases or filters", async () => {
  const files = new Map<string, Uint8Array>();
  const exact = doc(1, "Voices", "S. K.");
  const longer = doc(2, "Spoken", "M. K.");
  const other = doc(3, "Michael", "Michaela");
  const print = doc(4, "Poems", "R. K.");
  for (const field of ["narrator", "translator", "publisher", "series"] as const) {
    exact.add(field, "Michael Kramer");
    longer.add(field, "Michaela Jones");
    print.add(field, "Michaela Brown");
  }
  for (const row of [exact, longer, other]) row.add("media", "audio");
  print.add("media", "print");
  await buildFields(memoryBucket(files), "work", "base", [exact, longer, other, print]);
  const titles = async (text: string) =>
    (await unifiedSearch(text, 10, [], source(files)))?.books.map((book) => book.title).sort();
  assert.deepEqual(await titles("narrator:michael"), ["Poems", "Spoken", "Voices"]);
  for (const field of ["narrator", "translator", "publisher", "series"])
    assert.deepEqual(await titles(field + ":michael media:audio"), ["Spoken", "Voices"], field);
  assert.deepEqual(await titles('narrator:"Michael Kramer"'), ["Voices"]);
});

it("matches bare format and language terms alongside a word without relying on new postings", async () => {
  const files = new Map<string, Uint8Array>();
  const joint = doc(2, "Papers", "Janet");
  joint.add("media", "ebook");
  joint.add("language", "English");
  assert.ok(!joint.keys.has("~ebook"));
  await buildFields(memoryBucket(files), "work", "base", [
    doc(1, "Ebook", "Alex"),
    joint,
    doc(3, "English", "George"),
  ]);
  const titles = async (text: string) =>
    (await unifiedSearch(text, 10, [], source(files)))?.books.map((book) => book.title).sort();
  assert.deepEqual(await titles("ebook"), ["Ebook", "Papers"]);
  assert.deepEqual(await titles("English"), ["English", "Papers"]);
  assert.deepEqual(await titles("papers english ebook"), ["Papers"]);
});

it("fills a short lexical page with names mixed with language or format evidence", async () => {
  const files = new Map<string, Uint8Array>();
  const both = doc(1, "Voices", "Erin");
  both.add("media", "audio");
  both.add("language", "eng");
  const name = doc(2, "English", "Luca");
  name.add("media", "audio");
  const reverse = doc(3, "Audio", "Morgan");
  reverse.add("language", "eng");
  const distractor = doc(4, "English Grammar", "Max");
  distractor.add("media", "print");
  await buildFields(memoryBucket(files), "work", "base", [both, name, reverse, distractor]);
  const matches = async (q: string, filters: string[] = []) =>
    (await unifiedSearch(q, 10, filters, source(files)))?.books.map((b) => b.title).sort();
  assert.deepEqual(await matches("English audio"), ["Audio", "English", "Voices"]);
  assert.deepEqual(await matches("audio English -author:Luca"), ["Audio", "Voices"]);
  assert.deepEqual(await matches("English audio", ["media\0audio"]), ["English", "Voices"]);
});

it("enforces predicates before allowing a semantic hit, without crossing editions", async () => {
  const { files, manifest } = searchSet([
    { n: 1, title: "Dune", authors: ["Frank Herbert"], near: { 0: 1 } },
    { n: 2, title: "A Match", authors: ["A. Smith"], near: { 0: 1 } },
    ...Array.from({ length: 64 }, (_, n) => ({
      n: 10 + n,
      title: "Volume " + n,
      near: { [4 + (n % 10)]: 1 },
    })),
  ]);
  const make = (n: number, audio: string) =>
    workDocument({
      work: {
        type: "work",
        id: id(n),
        data: { title: n === 1 ? "Dune" : "A Match", authors: ["P"], subjects: [] },
        resolved: { genres: [{ source: "openlibrary", value: "science fiction" }] },
      },
      names: new Map([["P", n === 1 ? "Frank Herbert" : "A. Smith"]]),
      editions: [
        ["audio", audio],
        ["print", "eng"],
      ].map(([media, language], i) => ({
        type: "edition",
        id: id(n * 10 + i, "edition"),
        data: {
          title: "Other title",
          authors: [],
          work: id(n),
          media: media as "audio" | "print",
          languages: [language!],
          publishers: [],
          series: [],
          inSeries: [],
          covers: [],
          identifiers: [["asin", "B00000000" + n]],
        },
      })),
    });
  const store = memoryBucket(files);
  await buildFields(store, "work", "base", [make(1, "fre"), make(2, "eng")]);
  const readRange = memoryRanges(files);
  const vectors: string[] = [];
  const sources: BookSources = {
    ...source(files),
    vector: async (text) => {
      vectors.push(text);
      return { revision: REVISION, vector: vectorOf({ 0: 1 }) };
    },
    retrieve: (text, limit, vector) =>
      searchBooks(text, limit, vector, { manifest, centers: new CenterCache(), readRange }),
  };
  const filters = parseFields(
    JSON.stringify({
      collection: "work",
      fields: { media: "audio", genre: "science fiction", language: "English" },
    }),
  )!;
  const page = await verifiedFields(filters, "base", readRange, sources.maps);
  assert.deepEqual(page?.results, [{ id: id(2), title: "A Match" }]);
  assert.equal(page?.next, null);
  const rejected = await verifiedFields({ ...filters, limit: 1 }, "base", readRange, sources.maps);
  assert.deepEqual(rejected?.results, []);
  assert.equal(rejected?.next, "base:1");
  const second = await verifiedFields(
    { ...filters, limit: 1, cursor: "base:1" },
    "base",
    readRange,
    sources.maps,
  );
  assert.deepEqual(second?.results, page?.results);
  const found = await unifiedSearch(
    "political intrigue on another planet",
    10,
    filters.terms,
    sources,
  );
  assert.deepEqual(
    found?.books.map((b) => b.title),
    ["A Match"],
  );
  assert.equal(found?.meaning, true);
  assert.deepEqual(
    (await unifiedSearch("mystery -author:herbert", 10, [], sources))?.books.map((b) => b.title),
    ["A Match"],
  );
  assert.deepEqual(
    (await unifiedSearch("B000000001", 10, [], sources))?.books.map((b) => b.title),
    ["Dune"],
  );
  assert.deepEqual(
    (await unifiedSearch('title:"Other title" author:Herbert', 10, [], sources))?.books.map(
      (b) => b.title,
    ),
    ["Dune"],
  );
  assert.deepEqual(vectors, ["political intrigue on another planet", "mystery"]);
  const prose = "a mystery on a far away planet ".repeat(5).trim();
  for (const [query, expected] of [
    [`author:herbert ${prose}`, "Dune"],
    [`${prose} -author:herbert`, "A Match"],
    [`${prose} NOT author:herbert`, "A Match"],
    [`${prose} -herbert`, "A Match"],
  ] as const) {
    const result = await unifiedSearch(query, 10, [], sources);
    assert.deepEqual(
      result?.books.map((b) => b.title),
      [expected],
      query,
    );
    assert.equal(result?.meaning, true);
    assert.equal(vectors.at(-1), prose);
  }
  const update = await updateFields(store, "work", "base", "next", [id(2), make(1, "eng")]);
  sources.fields = update;
  const newPage = await verifiedFields(filters, update, readRange, sources.maps);
  assert.deepEqual(newPage?.results, [{ id: id(1), title: "Dune" }]);
  const changed = await unifiedSearch(
    "political intrigue on another planet",
    10,
    filters.terms,
    sources,
  );
  assert.deepEqual(
    changed?.books.map((b) => b.title),
    [],
  );
  assert.deepEqual(
    (await unifiedSearch("author:herbert", 10, filters.terms, sources))?.books.map((b) => b.title),
    ["Dune"],
  );
  const correction = [...files.keys()].find((k) => k.includes("corrections/"))!;
  files.delete(correction);
  await assert.rejects(unifiedSearch("author:herbert", 10, filters.terms, sources), /missing/);
});

it("resolves roles and ordinals by public ID and cleans its scratch after each join", async () => {
  const id = (kind: "person" | "series" | "work" | "edition", n: number) =>
    formatId({ kind, bytes: Uint8Array.of(n, ...Array<number>(15).fill(0)) });
  const first = id("person", 1),
    second = id("person", 2),
    series = id("series", 3);
  const edition: RecordAnswer = {
    type: "edition",
    id: id("edition", 2),
    data: {
      title: "Blue",
      authors: [first],
      translators: [second],
      recording: { seconds: 100, narrators: [{ id: first, name: "Jane" }] },
      media: "audio",
      publishers: [],
      inSeries: [],
      series: [],
      identifiers: [],
      covers: [],
      languages: ["eng"],
    },
  };
  const work: RecordAnswer = {
    type: "work",
    id: id("work", 1),
    resolved: {
      series: [{ source: "wikidata", value: { id: series, place: "2.5", name: "Sky" } }],
    },
  };
  const files = new Map<string, Uint8Array>();
  const store = memoryBucket(files);
  /** Test rows in snapshot order.
   * @yields One complete public record.
   */
  async function* records(...items: RecordAnswer[]) {
    yield* items;
  }
  /** Collect one ordered stream for comparison. */
  async function collect(source: AsyncIterable<FieldDocument>) {
    const values: FieldDocument[] = [];
    for await (const value of source) values.push(value);
    return values;
  }
  const people = await collect(
    reverseLinks(
      "person",
      records(work, edition),
      records({ type: "person", id: first }, { type: "person", id: second }),
      store,
    ),
  );
  assert.ok(people[0]?.keys.has("role\0author"));
  assert.ok(people[0]?.keys.has("role\0narrator"));
  assert.ok(!people[0]?.keys.has("role\0translator"));
  assert.ok(people[1]?.keys.has("role\0translator"));
  const sets = await collect(
    reverseLinks(
      "series",
      records(work, edition),
      records({ type: "series", id: series, works: [work.id] }),
      store,
    ),
  );
  assert.ok(sets[0]?.keys.has("position\0" + "2.5"));
  assert.ok(sets[0]?.keys.has("related\0" + work.id.toLowerCase()));
  assert.equal(files.size, 0);
});

it("does not pair audio identifiers with a different print edition's metadata", async () => {
  const book = workDocument({
    work: {
      type: "work",
      id: id(1),
      data: { title: "A Tale", authors: [], subjects: [] },
      audio: [{ id: id(2, "edition"), identifiers: [["isbn13", "9780441172719"]] }],
    },
    editions: [
      {
        type: "edition",
        id: id(1, "edition"),
        data: {
          work: id(1),
          title: "A Tale",
          media: "print",
          authors: [],
          publishers: [],
          inSeries: [],
          series: [],
          identifiers: [],
          covers: [],
          languages: ["eng"],
        },
      },
    ],
    names: new Map(),
  });
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", [book]);
  const sources = source(files);
  const filtered = async (media: string) =>
    (await unifiedSearch("978-0-441-17271-9", 10, ["media\0" + media], sources))?.books;
  assert.equal((await filtered("audio"))?.[0]?.id, id(1));
  assert.deepEqual(await filtered("print"), []);
  for (const condition of ["media:print", "language:eng"]) {
    const result = await unifiedSearch(`isbn:9780441172719 ${condition}`, 10, [], sources);
    assert.deepEqual(result?.books, [], condition);
  }
});

it("prefers exact identifiers across alternatives, even for a work known only through an edition", async () => {
  const person = formatId({ kind: "person", bytes: new Uint8Array(16) });
  const work = workDocument({
    work: { type: "work", id: id(5) },
    editions: [
      {
        type: "edition",
        id: id(6, "edition"),
        data: {
          work: id(5),
          title: "The Last Planet",
          authors: [person],
          languages: ["eng"],
          publishers: [],
          series: [],
          inSeries: [],
          covers: [],
          identifiers: [
            ["isbn13", "9780441172719"],
            ["asin", "B000000002"],
          ],
        },
      },
    ],
    names: new Map([[person, "Ada"]]),
  });
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", [doc(1, "Dune", "Frank Herbert"), work]);
  for (const text of [
    "Dune OR 978-0-441-17271-9",
    "Dune OR isbn:9780441172719",
    "Dune OR 978-0-441-17271-9 language:eng",
    "Dune OR author:Ada isbn:9780441172719",
    "Dune OR asin:B000000002 language:eng",
    "Dune OR isbn:9780441172719 Ada",
  ]) {
    const result = await unifiedSearch(text, 10, [], source(files));
    assert.deepEqual(
      result?.books.map((b) => b.title),
      ["The Last Planet", "Dune"],
      text,
    );
    assert.equal(result?.books[0]?.score, 1, text);
    assert.deepEqual(result?.books[0]?.authors, ["Ada"]);
  }
  for (const text of [
    "Dune OR isbn:9780441172719 language:fre",
    "Dune OR asin:B000000002 -author:Ada",
  ]) {
    const result = await unifiedSearch(text, 10, [], source(files));
    assert.deepEqual(
      result?.books.map((b) => b.title),
      ["Dune"],
      text,
    );
  }
  const excluded = await unifiedSearch(
    "Dune OR author:Ada -asin:B000000001",
    10,
    [],
    source(files),
  );
  assert.deepEqual(
    excluded?.books.map((b) => b.title),
    ["Dune", "The Last Planet"],
  );
  assert.deepEqual(
    (await unifiedSearch("planet -9780441172719", 10, [], source(files)))?.books,
    [],
  );
});

it("cannot discard a mandatory predicate when a word is too long", async () => {
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", [doc(1, "Dune", "Frank Herbert")]);
  const sources = source(files);
  sources.retrieve = async () => {
    throw new Error("unexpected unqualified search");
  };
  for (const query of [
    "planet " + "space ".repeat(33) + '-author:"Herbert ' + "x".repeat(41) + '"',
    "planet " + "author:herbert ".repeat(32) + "-ann",
    'planet -title:"' + "planet ".repeat(33) + '"',
  ])
    assert.deepEqual((await unifiedSearch(query, 10, [], sources))?.books, []);
  for (const condition of ["author:", "-author:", '"']) {
    const query = "Dune " + condition + "x".repeat(41);
    assert.deepEqual((await unifiedSearch(query, 10, [], sources))?.books, []);
  }
  for (const word of ["x".repeat(41), "ß".repeat(21)]) {
    for (const prefix of ['author:"Herbert ', '-author:"Smith ', '"Dune '])
      assert.deepEqual(
        (await unifiedSearch("Dune " + prefix + word + '"', 10, [], sources))?.books,
        [],
      );
    const fields = { author: "Herbert " + word };
    assert.equal(parseFields(JSON.stringify({ collection: "work", fields })), undefined);
  }
});

it("keeps complete descriptive results without broad metadata expansion unless proof is needed", async () => {
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", [doc(1, "A Tale", "A. Writer")]);
  const sources = source(files);
  const result = {
    books: [{ id: id(1), title: "A Tale", authors: ["A. Writer"], score: 0.77 }],
    meaning: true,
  };
  sources.retrieve = async () => result;
  const read = sources.read;
  let requests = 0;
  sources.read = (...args) => {
    requests++;
    return read(...args);
  };
  const query = "a murder mystery set aboard a spaceship";
  assert.equal(await unifiedSearch(query, 1, [], sources), result);
  assert.equal(requests, 0);
  for (const [text, filters] of [
    [query, ["media\0audio"]],
    [query + " -author:writer", []],
    [query + " author:smith", []],
  ] as const) {
    assert.deepEqual((await unifiedSearch(text, 1, filters, sources))?.books, []);
    assert.ok(requests > 0);
    requests = 0;
  }
  sources.maps = new FieldMaps();
  sources.retrieve = async () => ({ ...result, meaning: false });
  await unifiedSearch(query, 1, [], sources);
  assert.ok(requests > 0);
  sources.retrieve = async () => result;
  sources.fields = await updateFields(memoryBucket(files), "work", "base", "removed", [id(1)]);
  assert.deepEqual((await unifiedSearch(query, 1, [], sources))?.books, []);
});

it("checks complete three-word names before skipping broad probes on a full semantic page", async () => {
  const files = new Map<string, Uint8Array>();
  const words = "lighthouse keeper grief";
  const book = doc(1, "The Lighthouse", "Alex West");
  const incidental = doc(4, "Small Desert", "Maya");
  incidental.add("description", "a small desert planet");
  await buildFields(memoryBucket(files), "work", "base", [
    book,
    doc(3, "Silver Moon Sailor", "Sam"),
    incidental,
  ]);
  const sources = source(files);
  const read = sources.read;
  let displays = 0;
  sources.read = (...args) => {
    if (args[0].includes("/rows-")) displays++;
    return read(...args);
  };
  const hit = { id: id(2), title: "The Long Night", authors: ["Iris Lane"], score: 0.7 };
  let meaning = true;
  sources.retrieve = async () => ({ books: [hit], meaning });
  const complete = await unifiedSearch(words, 1, [], sources);
  assert.equal(complete?.books[0]?.id, hit.id);
  assert.equal(displays, 0);
  // A short semantic list, a two-term name or missing inference must
  // still consider the partial lexical match.
  for (const [text, limit, semantic] of [
    [words, 2, true],
    ["lighthouse grief", 1, true],
    ["lighthouse keeper english", 1, true],
    [words, 1, false],
  ] as const) {
    displays = 0;
    meaning = semantic;
    await unifiedSearch(text, limit, [], sources);
    assert.ok(displays > 0, text);
  }
  meaning = true;
  const partial = await unifiedSearch("small desert planet", 1, [], sources);
  assert.equal(partial?.books[0]?.id, hit.id);
  const exact = await unifiedSearch("lighthouse alex west", 1, [], sources);
  assert.equal(exact?.books[0]?.id, id(1));
  for (const terms of ["silver moon sailro", "silver mono sailor", "silvre moon sailor"]) {
    const typo = await unifiedSearch(terms, 1, [], sources);
    assert.equal(typo?.books[0]?.id, id(3), terms);
  }
});

it("does not let a rejected word pair suppress the repair of another title", async () => {
  const search = async (partial: boolean) => {
    const files = new Map<string, Uint8Array>();
    await buildFields(memoryBucket(files), "work", "base", [
      doc(1, "Silver Moon Sailor", "Sam"),
      ...(partial ? [doc(2, "Silver Mono", "Bob")] : []),
    ]);
    const sources = source(files);
    sources.retrieve = async () => ({
      books: [{ id: id(3), title: "The Long Night", authors: ["Iris Lane"], score: 0.7 }],
      meaning: true,
    });
    return unifiedSearch("silver mono sailor", 1, [], sources);
  };
  const expected = await search(false);
  assert.equal(expected?.books[0]?.id, id(1));
  assert.deepEqual(await search(true), expected);
});

it("suppresses changed and deleted semantic-only hits before limiting and fails closed on unreadable updates", async () => {
  const files = new Map<string, Uint8Array>();
  const store = memoryBucket(files);
  const rows = [doc(1, "Deleted", "A."), doc(2, "Replaced", "B."), doc(3, "Kept", "C.")];
  await buildFields(store, "work", "long", rows);
  const sources = source(files);
  const release = await updateFields(store, "work", "long", "removed", [
    id(1),
    doc(2, "Changed", "B."),
  ]);
  sources.fields = release;
  let calls = 0;
  sources.retrieve = async (_text, limit) => {
    calls++;
    return {
      books: rows
        .slice(0, limit)
        .map(({ id, title }) => ({ id, title, authors: ["Author"], score: 1 })),
      meaning: true,
    };
  };
  const word = "x".repeat(100);
  const answer = await unifiedSearch(word, 1, [], sources);
  assert.equal(answer?.meaning, true);
  assert.deepEqual(
    answer?.books.map((b) => b.id),
    [id(3)],
  );
  for (const text of [word + " -author:smith", word + " NOT abridged", '-"' + word + '"'])
    assert.deepEqual((await unifiedSearch(text, 1, [], sources))?.books, []);
  assert.deepEqual((await unifiedSearch(word, 1, ["media\\0audio"], sources))?.books, []);
  assert.equal(calls, 1);
  sources.fields = { ...release, update: "missing" };
  await assert.rejects(unifiedSearch(word, 1, [], sources), /missing/);
  sources.fields = { ...release, update: "cut" };
  sources.read = async () => new Uint8Array(release.bytes - 1);
  await assert.rejects(unifiedSearch(word, 1, [], sources), /short update/);
});

it("probes a name separately when broad postings exhaust both pages on unprovable editions", async () => {
  const files = new Map<string, Uint8Array>();
  const rows = Array.from({ length: 9 }, (_, i) => {
    const row = doc(i + 1, "Volume " + i, "J.R.R. Tolkien");
    row.add("author", "J. R. R. Tolkien");
    row.parts.push({});
    row.add("language", "eng");
    row.add("media", "print");
    row.parts.push({});
    row.add("language", i === 8 ? "eng" : "fre");
    row.add("media", "audio");
    return row;
  });
  await buildFields(memoryBucket(files), "work", "base", rows);
  // Split one continuous span into nine valid blocks. The first eight
  // all match as works, but only the ninth is an English audio edition.
  const key = hash("sha256", "media\0audio", "buffer");
  const index = key.readUInt16BE(0);
  const root = "fields/v1/work/base/";
  const path = root + (index >>> 4).toString(16).padStart(3, "0") + ".idx";
  const original = Buffer.from(files.get(path)!);
  assert.equal(original.length, ENTRY);
  const spans = Buffer.concat(
    rows.map((_, i) => {
      const item = Buffer.from(original);
      item.writeUInt32BE(i, 16);
      item.writeUInt32BE(i, 20);
      item.writeUInt16BE(4, 34);
      return item;
    }),
  );
  files.set(path, spans);
  const sizes = Buffer.from(files.get(root + "sizes.bin")!);
  sizes.writeUInt32BE(spans.length, index * 12 + 4);
  for (let n = index & ~15; n < (index & ~15) + 16; n++) {
    if (n > index) sizes.writeUInt32BE(spans.length, n * 12);
    sizes.writeUInt32BE(spans.length, n * 12 + 8);
  }
  files.set(root + "sizes.bin", sizes);
  const sources = source(files);
  const filters = parseFields(
    JSON.stringify({ collection: "work", fields: { language: "English", media: "audio" } }),
  )!;
  for (const [text, terms] of [
    ["JRR Tolkien", filters.terms],
    ["JRR Tolkien language:English media:audio", []],
  ] as const) {
    const result = await unifiedSearch(text, 10, terms, sources);
    assert.deepEqual(
      result?.books.map((b) => b.id),
      [id(9)],
    );
  }
});

it("finds filtered descriptions and plots outside the routed semantic page without mixing editions", async () => {
  const files = new Map<string, Uint8Array>();
  const story = (n: number, field: "plot" | "description", words: string) => {
    const item = doc(n, "Volume " + n, "A. Writer");
    item.add(field, words);
    item.add("genre", "science fiction");
    item.parts.push({});
    item.add("media", "audio");
    item.add("language", n === 3 ? "fre" : "eng");
    item.parts.push({});
    item.add("media", "print");
    item.add("language", "eng");
    return item;
  };
  const q = "political intrigue on another planet";
  const rows = [
    story(1, "description", q),
    story(2, "plot", "Political machinations on a distant planet"),
    story(3, "plot", q),
    story(4, "description", "A detective walks his dog."),
  ];
  await buildFields(memoryBucket(files), "work", "base", rows);
  const sources = source(files);
  const filters = parseFields(
    JSON.stringify({
      collection: "work",
      fields: { language: "English", media: "audio", genre: "science fiction" },
    }),
  )!;
  for (const semantic of [false, true]) {
    sources.retrieve = semantic
      ? async () => ({
          meaning: true,
          books: [{ id: id(3), title: "Wrong edition", authors: [], score: 1 }],
        })
      : undefined;
    const found = await unifiedSearch(q, 10, filters.terms, sources);
    assert.equal(found?.meaning, semantic);
    assert.deepEqual(
      found?.books.map((b) => b.id),
      [id(1), id(2)],
    );
    const excluded = await unifiedSearch(q + " -title:Volume", 10, filters.terms, sources);
    assert.deepEqual(excluded?.books, []);
  }
});

it("places complete author credits after exact titles and before incidental mentions", async () => {
  const files = new Map<string, Uint8Array>();
  const separate = doc(4, "Notes", "Frank");
  separate.add("author", "Herbert");
  await buildFields(memoryBucket(files), "work", "base", [
    doc(1, "Dune", "Frank Herbert"),
    doc(2, "Frank Herbert", "A. Writer"),
    doc(3, "The Secrets of Frank Herbert", "B. Writer"),
    separate,
  ]);
  const sources = source(files);
  sources.retrieve = async () => ({
    meaning: true,
    books: [
      { id: id(3), title: "The Secrets of Frank Herbert", authors: ["B. Writer"], score: 0.99 },
      { id: id(4), title: "Notes", authors: ["Frank", "Herbert"], score: 0.98 },
    ],
  });
  const found = await unifiedSearch("Frank Herbert", 10, [], sources);
  assert.deepEqual(
    found?.books.map((b) => b.title),
    ["Frank Herbert", "Dune", "The Secrets of Frank Herbert", "Notes"],
  );
});

it("skips both retrieval and embedding only for an absent mandatory base key", async () => {
  const files = new Map<string, Uint8Array>();
  const bucket = memoryBucket(files);
  await buildFields(bucket, "work", "base", shelf());
  const sources = source(files);
  const calls: string[] = [];
  sources.retrieve = async () => {
    calls.push("retrieve");
    return { books: [], meaning: false };
  };
  sources.vector = async () => {
    calls.push("vector");
    return undefined;
  };
  const filter = ["title\0mountains"];
  assert.deepEqual(await unifiedSearch("journey to a world", 10, filter, sources), {
    books: [],
    meaning: false,
  });
  assert.equal(calls.length, 0);
  const positive = await unifiedSearch("Dune", 10, ["author\0herbert"], sources);
  assert.equal(positive?.books[0]?.id, id(1));
  assert.ok(calls.includes("retrieve"));
  calls.length = 0;
  sources.fields = await updateFields(bucket, "work", "base", "new-title", [
    doc(2, "Mountains", "Climber"),
  ]);
  const added = await unifiedSearch("mountains", 10, filter, sources);
  assert.equal(added?.books[0]?.id, id(2));
  assert.ok(calls.includes("retrieve"));
  sources.fields = "base";
  sources.maps = new FieldMaps();
  sources.read = async () => {
    throw new Error("unavailable");
  };
  await assert.rejects(unifiedSearch("travel", 10, filter, sources), /unavailable/);
});

it("reserves the metadata budget for ISBN matches when a ranked service is available", async () => {
  const files = new Map<string, Uint8Array>();
  const isbn = "9780441172719";
  // Leave less than one directory entry free. This plan proves the title
  // from the ISBN candidates and never needs the title directory.
  const rows = Array.from({ length: 30 }, (_, i) => {
    const title = "Mountains " + i;
    const row = new FieldDocument("work", id(i + 1), title);
    row.add("title", title);
    row.add("identifier", row.id);
    row.add("isbn", isbn);
    row.add("description", "x".repeat(252_993));
    return row;
  });
  await buildFields(memoryBucket(files), "work", "base", rows);
  const sources = source(files);
  const read = sources.read;
  let remaining = 8 * 1024 * 1024;
  sources.read = async (...args) => {
    remaining -= args[2];
    return read(...args);
  };
  sources.retrieve = async () => assert.fail("ISBN search should only read metadata");
  const found = await unifiedSearch(isbn, rows.length, ["title\0mountains"], sources);
  assert.equal(found?.books.length, rows.length);
  assert.ok(remaining >= 0 && remaining < ENTRY);
});

it("shares six slots with ranked reads and starts title metadata before the ranking finishes", async () => {
  const files = new Map<string, Uint8Array>();
  await buildFields(memoryBucket(files), "work", "base", shelf());
  const sources = source(files);
  const read = sources.read;
  let active = 0,
    peak = 0,
    metadata = false;
  sources.read = async (...args) => {
    peak = Math.max(peak, ++active);
    try {
      await Promise.resolve();
      if (args[0] === "routing") return new Uint8Array(1);
      metadata = true;
      return await read(...args);
    } finally {
      active--;
    }
  };
  sources.retrieve = async (_text, _n, _vector, shared) => {
    await Promise.all(Array.from({ length: 15 }, (_, i) => shared("routing", i, 1, 15)));
    assert.equal(metadata, true);
    return { meaning: false, books: [] };
  };
  const result = await unifiedSearch('series:"The Wheel of Time"', 10, [], sources);
  assert.equal(peak, 6);
  assert.equal(result?.books[0]?.id, id(2));
});

it("joins nearby evidence ranges, skips intervening rows and validates every requested ID", async () => {
  const files = new Map<string, Uint8Array>();
  const rows = [1, 2, 3, 4].map((n) => doc(n, "Book " + n, n === 2 ? "Other" : "Reader"));
  await buildFields(memoryBucket(files), "work", "base", rows);
  const sources = source(files);
  const read = sources.read;
  let proofs = 0;
  let damage = "none";
  sources.read = async (...args) => {
    const bytes = await read(...args);
    if (!args[0].includes("evidence-")) return bytes;
    proofs++;
    if (damage === "short") return bytes.slice(0, -1);
    if (damage === "id") {
      const text = new TextDecoder().decode(bytes);
      return new TextEncoder().encode(text.replace(id(4), id(9)));
    }
    return bytes;
  };
  const query = parseFields(
    JSON.stringify({ collection: "work", fields: { author: "Reader", title: "Book" } }),
  )!;
  const run = () => verifiedFields(query, "base", sources.read, sources.maps);
  assert.deepEqual(
    (await run())?.results.map((x) => x.id),
    [id(1), id(3), id(4)],
  );
  assert.equal(proofs, 1);
  for (damage of ["id", "short"]) await assert.rejects(run(), /invalid work evidence/);
});

it("leaves capacity for ordinary reads and stops queued plot probes at timeout", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let release!: () => void;
  const stalled = new Promise<void>((resolve) => (release = resolve));
  let reads = 0;
  let ranked = false;
  const book = { id: id(3), title: "The Valley", authors: ["Writer"], score: 0.5 };
  try {
    const result = unifiedSearch(
      "three strangers enter a flooded valley carrying a mysterious box",
      2,
      [],
      {
        ...source(new Map()),
        fields: undefined,
        vector: async () => ({ revision: REVISION, vector: vectorOf({ 0: 1 }) }),
        read: async (path) => {
          if (path === "plots") {
            reads++;
            await stalled;
          }
          return new Uint8Array(1);
        },
        retrieve: async (_text, _limit, _vector, read) => {
          await new Promise((resolve) => setTimeout(resolve, 1));
          await read("routing", 0, 1);
          ranked = true;
          return { books: [book], meaning: true };
        },
        plot: async (_v, read) => {
          await Promise.all(Array.from({ length: 7 }, (_, i) => read("plots", i, 1)));
          return [];
        },
      },
    );
    await vi.advanceTimersByTimeAsync(5);
    assert.equal(reads, 3);
    assert.equal(ranked, true);
    await vi.advanceTimersByTimeAsync(2600);
    assert.deepEqual((await result)?.books, [book]);
    release();
    await vi.advanceTimersByTimeAsync(1);
    assert.equal(reads, 3);
  } finally {
    release();
    vi.useRealTimers();
  }
});

it("shares one query embedding with synopsis retrieval for unstructured plots only", async () => {
  const story = "three strangers enter a flooded valley carrying a mysterious box";
  const book = { id: id(3), title: "Clock Tower", authors: ["Mary Smith"], score: 0.5 };
  const alternative = { ...book, id: id(4), title: "Lost Valley", score: 0.7 };
  const vector = { revision: REVISION, vector: vectorOf({ 0: 1 }) };
  let embeds = 0,
    plots = 0;
  const access: BookSources = {
    ...source(new Map()),
    fields: undefined,
    vector: async () => {
      embeds++;
      return vector;
    },
    retrieve: async (_text, _limit, embedding) => ({ books: [book], meaning: !!(await embedding) }),
    plot: async (v) => {
      assert.equal(v, vector);
      plots++;
      return [alternative];
    },
  };
  const result = await unifiedSearch(story, 2, [], access);
  assert.deepEqual(result?.books, [alternative, book]);
  assert.equal(embeds, 1);
  assert.equal(plots, 1);
  for (const query of [
    "Clock Tower",
    "science fiction",
    "9780345539786",
    "a sentence with many words OR a different one",
  ])
    await unifiedSearch(query, 2, [], access);
  await unifiedSearch(story, 2, ["language\0eng"], access);
  await unifiedSearch("funny sci-fi", 2, [], access, { recommend: true });
  assert.equal(plots, 1);
  // The intent comes from the caller. A reader typing exactly the same
  // words still gets the full description search.
  const expanded = "novels similar to the sunken towers by mary smith";
  const byCredit = await unifiedSearch(expanded, 2, [], access, { related: true });
  assert.deepEqual(byCredit?.books, [book]);
  assert.equal(plots, 1);
  const byReader = await unifiedSearch(expanded, 2, [], access, { recommend: true });
  assert.deepEqual(byReader?.books, [alternative, book]);
  assert.equal(plots, 2);
  const original = await unifiedSearch(story, 2, [], {
    ...access,
    plot: async () => {
      throw Error("unavailable");
    },
  });
  assert.deepEqual(original?.books, [book]);
});
