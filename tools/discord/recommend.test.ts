// Short theme requests, candidate quality, club preferences and disclosure.
import assert from "node:assert/strict";
import { afterEach, describe, it, vi } from "vitest";

import type { BookDetails, FoundBook } from "./catalog.ts";
import { rank, relatedDeadline } from "./recommend.ts";
import { describeTheme } from "../catalog/recommendation.ts";
import { relatedBooks, shortlist, themeScores, titleMatch } from "./theme.ts";
import { emptyRouting, fakeDiscord, testEnv, type } from "./test-support/bot.ts";

/** A catalog hit, scored high enough that an accidental name match matters. */
function book(id: number, title: string, authors = "A. Writer"): FoundBook {
  return { work: "W" + String(id).padStart(26, "0"), title, authors, score: 0.9 };
}

/** A candidate with optional subjects but no presentation extras. */
function facts(...genres: string[]): BookDetails {
  return { description: "", genres, series: "", audio: false };
}

afterEach(() => vi.unstubAllGlobals());

describe("short reader themes", () => {
  it("uses both genre and setting before awards, publication order and presentation", () => {
    const idea = describeTheme("martian space opera");
    const hits = ["Further Adventures", "Home", "Suns", "Catalogue", "Colony", "Landing"].map(
      (title, i) => book(i, title, "Writer " + String(i)),
    );
    const plot =
      "The first settlers on Mars face a mutiny that could strand them far from the safety of Earth.";
    const info = {
      ...facts("Science fiction"),
      description: plot,
      cover: "attachment://cover-5.jpg",
    };
    const details = new Map<string, BookDetails>([
      [hits[0]!.work, { ...info, seriesParts: [{ name: "Colony", place: "4" }] }],
      [hits[1]!.work, { ...info, seriesParts: [{ name: "Colony", place: "1" }] }],
      [
        hits[2]!.work,
        {
          ...info,
          genres: ["Science fiction", "Hugo Award Winner"],
          description: plot.replace("Mars", "Venus"),
        },
      ],
      [
        hits[3]!.work,
        { ...info, genres: ["Mars", "Science fiction"], description: "286 pages : 23 cm" },
      ],
      [hits[4]!.work, { ...info, genres: ["Science fiction", "award:nebula_award=novel"] }],
      [hits[5]!.work, info],
    ]);
    const scores = themeScores(idea, hits, details);
    const ordered = rank(scores, details, []);
    assert.deepEqual(
      ordered.map((b) => b.title),
      ["Colony", "Home", "Landing", "Further Adventures", "Catalogue", "Suns"],
    );
    const award = hits[4]!.work;
    details.set(award, {
      ...info,
      genres: [
        "Science fiction",
        "Hugo Award Winner",
        "award:hugo_award=1996",
        "nyt:hardcover-fiction=2020-01-12",
      ],
    });
    assert.equal(
      themeScores(idea, hits, details).find((b) => b.work === award)?.score,
      ordered[0]?.score,
    );
    assert.ok(scores.every(({ score }) => score >= 0 && score <= 1));
  });

  it("keeps a genre that is also an exact title open to other writers", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const found = Array.from({ length: 25 }, (_, i) => ({
      id: book(i, "").work,
      title: i === 0 ? "Space Opera" : "Adventure " + String(i),
      authors: ["Writer " + String(i)],
      score: i === 0 ? 1 : 0.78,
    }));
    const search = vi.fn(async () => ({ ok: true, value: { books: found, meaning: true } }));
    const books = vi.fn(async (ids: readonly string[], _list?: boolean) => ({
      ok: true,
      value: ids.map((id, i) => ({
        id,
        genres: ["Science fiction", "Space opera"],
        description:
          i === 0
            ? ""
            : "A starship crew witnesses the collapse of their empire on the return voyage from another galaxy.",
        coverId: i + 1,
        editions: [{ format: "audio" }],
      })),
    }));
    const env = testEnv({
      CATALOG: { search, books, find: async () => undefined, suggest: async () => undefined },
    });
    await type("recommend", { query: "space opera" }, {}, env);
    assert.deepEqual(search.mock.calls, [["space opera", 25, { recommend: true }]]);
    assert.deepEqual(books.mock.calls, [
      [found.slice(0, 8).map((b) => b.id), true, "recommend", 10_000],
    ]);
    const visible = JSON.stringify(calls.at(-1)?.body);
    assert.match(visible, /space opera/);
    assert.doesNotMatch(visible, /Writer 0|Hugo award winning/);
    for (let i = 1; i <= 5; i++) assert.ok(visible.includes("Writer " + String(i)));
  });

  it("favors novels with a following over a cult in the plot or a film guide", () => {
    const idea = describeTheme("cult classic sci-fi");
    const hits = [
      book(0, "A Classic Sci-Fi Movie Guide"),
      book(1, "The Visitor", "Cult Classics"),
      book(2, "New Worlds"),
      book(3, "Stranger Stars"),
    ];
    const details = new Map<string, BookDetails>([
      [hits[0]!.work, facts("Classic science fiction")],
      [hits[1]!.work, { ...facts("Science fiction"), description: "A cult leader escapes." }],
      [hits[2]!.work, { ...facts("Science fiction"), description: "A groundbreaking classic." }],
      [
        hits[3]!.work,
        {
          ...facts("Science fiction"),
          description: "A novel with a cult following. Later adapted into a sci-fi movie.",
        },
      ],
    ]);
    const scores = themeScores(idea, hits, details);
    assert.deepEqual(
      rank(scores, details, []).map((b) => b.title),
      ["Stranger Stars", "New Worlds", "The Visitor", "A Classic Sci-Fi Movie Guide"],
    );
    assert.equal(themeScores(idea, hits, new Map()).at(-1)?.title, hits[0]!.title);
  });

  it("uses the resolved title of a single identifier without copying catalog operators", () => {
    const hit = { ...book(1, "Orbit"), identified: true, score: 1 };
    assert.equal(titleMatch("B000000001", [hit])?.query, "novels similar to orbit by a writer");
    assert.equal(titleMatch("B000000001", [hit, hit]), undefined);
    assert.equal(titleMatch("B000000001", [{ ...hit, title: "-" }]), undefined);
    assert.equal(
      titleMatch("B000000001", [{ ...hit, title: 'A: World OR "title:Earth"' }])?.query,
      "novels similar to a world or title earth by a writer",
    );
  });

  it("recommends from the title found for an ISBN, ASIN or catalog identifier", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const lead = { id: book(1, "").work, title: "Orbit", authors: ["Ada Writer"] };
    const find = vi.fn(async (_text: string) => ({ ok: true, value: [lead] }));
    const search = vi.fn(async () => ({ ok: true, value: { meaning: true, books: [] } }));
    const books = vi.fn(async () => ({
      ok: true,
      value: [{ ...lead, description: "An expensive orbit." }],
    }));
    const env = testEnv({
      CATALOG: { search, find, books, suggest: async () => undefined },
    });
    for (const query of ["978-0-441-17271-9", "B000000001", lead.id]) {
      await type("recommend", { query }, {}, env);
      assert.deepEqual(find.mock.calls.at(-1), [query]);
      assert.deepEqual(search.mock.calls.at(-1), [
        "novels similar to orbit by ada writer",
        25,
        { recommend: true },
      ]);
      assert.match(JSON.stringify(calls.at(-1)?.body), /An expensive orbit/);
    }
    assert.equal(calls.length, 3);
    assert.equal(find.mock.calls.length, 3);
    assert.equal(search.mock.calls.length, 3);
  });

  it("passes arbitrary reader text to the shared search untouched", async () => {
    await emptyRouting();
    fakeDiscord();
    const search = vi.fn(async () => ({ ok: true, value: { meaning: true, books: [] } }));
    const env = testEnv({
      CATALOG: {
        search,
        find: async () => ({ ok: true, value: [] }),
        books: async () => undefined,
        suggest: async () => undefined,
      },
    });
    const queries = [
      "cult classic sci-fi",
      "Ada Writer",
      "a ghost story at sea",
      "I remember a child in a seaside town who collected postcards. The mail carrier disappeared and the last postcard was addressed to the child.",
      'series:"Lost Souls" -audio',
    ];
    for (const query of queries) await type("recommend", { query }, {}, env);
    assert.deepEqual(
      search.mock.calls,
      queries.map((query) => [query, 25, { recommend: true }]),
    );
  });

  it("recognizes distinct topics across a story and its subjects without counting credits", () => {
    const hits = [
      { ...book(0, "Glaciers", "Frost Books"), score: 0.94 },
      { ...book(1, "Footprints", "Hidden Secrets"), score: 0.76 },
      { ...book(2, "The Expedition"), score: 0.74 },
    ];
    const story = {
      ...facts("Glaciers"),
      description:
        "A team returns to the ice after a decade to look for signs of a missing scientific expedition.",
      cover: "attachment://cover-4.jpg",
      formats: ["print"] as const,
    };
    const details = new Map<string, BookDetails>([
      [hits[0]!.work, { ...facts("Glaciers"), description: "114 pages : 12 cm" }],
      [hits[1]!.work, story],
      [
        hits[2]!.work,
        { ...story, description: story.description + " The glacier has a hidden secret." },
      ],
    ]);
    const query = "glaciers and hidden secrets";
    const score = (request?: string) => themeScores(undefined, hits, details, undefined, request);
    const ordered = rank(score(query), details, []);
    assert.equal(ordered[0]?.title, "The Expedition");
    assert.deepEqual(score("glaciers glaciers and hidden secrets"), score(query));
    for (const literal of [
      '"glaciers and hidden secrets"',
      "glaciers OR secrets",
      "glaciers -hidden secrets",
      "subject:glaciers hidden secrets",
      "978 0 441 17271 9",
      "Hidden Secrets",
      "The Expedition",
    ])
      assert.deepEqual(score(literal), score(), literal);
    assert.deepEqual(
      themeScores(undefined, hits, new Map(), undefined, query),
      themeScores(undefined, hits, new Map()),
    );
    const journal = book(5, "Glacier Log Book", "Gifts and Things");
    details.set(journal.work, {
      ...facts(),
      description: "Journal to keep record of hidden secrets and favorite glaciers.",
    });
    assert.deepEqual(themeScores(undefined, [journal], details, undefined, query), []);
  });

  it("recognizes a cluster of clues in prose and keeps title, author and guide matches secondary", () => {
    const hits = [
      { ...book(0, "Gardener's Letter", "Secret Pears"), score: 0.93 },
      { ...book(1, "Crossings"), score: 0.82 },
      { ...book(2, "Crossings", "A. Critic"), score: 0.86 },
      { ...book(3, "An orchard"), score: 0.82 },
    ];
    const close =
      "The gardener hides secret letters among the pears, and no one knows what happened to her.";
    const details = new Map<string, BookDetails>([
      [
        hits[0]!.work,
        {
          ...facts("New York Times bestseller"),
          description:
            "A comprehensive guide to successful fruit growing, including seasonal care and techniques.",
        },
      ],
      [hits[1]!.work, { ...facts("Fiction"), description: close }],
      [hits[2]!.work, { ...facts("Study guides"), description: close }],
      [
        hits[3]!.work,
        {
          ...facts("Fiction"),
          description:
            "A gardener " +
            "walks along a road. ".repeat(20) +
            " and finally hides a secret letter among the pears.",
        },
      ],
    ]);
    const score = (text: string) => themeScores(undefined, hits, details, undefined, text);
    const query = "Where a gardener hides a secret letter, among pears?";
    const ordered = rank(score(query), details, []);
    assert.equal(ordered[0]?.work, hits[1]!.work);
    assert.deepEqual(score(query), score("A gardener hides a secret letter among pears pears"));
    assert.deepEqual(
      score(query),
      score("I remember this: a gardener hides a secret letter among pears."),
    );
    assert.equal(
      rank(score("Study guide about a gardener hiding a secret letter among pears"), details, [])[0]
        ?.work,
      hits[2]!.work,
    );
    for (const literal of [
      "Gardener's Letter",
      "A. Critic",
      "secret letters || pear",
      "secret NOT pear",
      "secret -pear",
      '"secret letters"',
    ]) {
      assert.deepEqual(score(literal), themeScores(undefined, hits, details), literal);
    }
  });

  it("keeps guides eligible for a movie or movies without losing the adaptation clue", () => {
    const film = book(0, "Screen Stories");
    const story = { ...book(1, "The Crossing"), score: 0.85 };
    const description =
      "The coast guard finds a green suitcase on the beach after a fishing boat goes missing.";
    const details = new Map<string, BookDetails>([
      [film.work, { ...facts("Motion pictures"), description }],
      [story.work, { ...facts("Fiction"), description }],
    ]);
    const best = (text: string) =>
      rank(
        themeScores(
          undefined,
          [film, story],
          details,
          undefined,
          text + " green suitcase fishing boat",
        ),
        details,
        [],
      )[0]?.work;
    assert.equal(best(""), story.work);
    for (const request of ["movie", "movies", "adaptation", "adaptations"]) {
      assert.equal(best(request), film.work, request);
    }
  });

  it("requires plot evidence before a sales preference, and distinguishes recognition from sales", () => {
    const theme = describeTheme("best selling nautical thriller");
    assert.ok(theme);
    const hits = ["Winner", "Listed", "Unrelated", "Thin"].map((t, i) => book(i, t, "Writer " + i));
    const plot =
      "A nautical thriller about an ocean voyage. A millionaire discovers something is wrong aboard.";
    const listed = "nyt:hardcover-fiction=2025-01-11";
    const details = new Map<string, BookDetails>([
      [hits[0]!.work, { ...facts("award:hugo=novel"), description: plot }],
      [hits[1]!.work, { ...facts(listed), description: plot }],
      [
        hits[2]!.work,
        {
          ...facts(listed),
          description:
            "A broken home is repaired with the help of a carpenter, a journalist, and an island's mayor.",
        },
      ],
      [hits[3]!.work, { ...facts("Nautical thriller", listed), description: "212 pages : 12 cm" }],
    ]);
    const score = () => themeScores(theme, hits, details);
    assert.deepEqual(
      rank(score(), details, [])
        .slice(0, 2)
        .map((b) => b.title),
      ["Listed", "Winner"],
    );
    const winnerScore = () => {
      const winner = score().find((hit) => hit.work === hits[0]!.work);
      assert.ok(winner);
      return winner.score;
    };
    const awarded = winnerScore();
    details.set(hits[0]!.work, { ...facts(), description: plot });
    assert.equal(winnerScore(), awarded);
    details.set(hits[0]!.work, { ...facts(), description: "From the bestselling author. " + plot });
    assert.equal(winnerScore(), awarded);
  });

  it("keeps a new story ahead of eight spelling and punctuation variants", () => {
    const variants = ["Moon", "Moon!", "Moon?", "MOON", "Ｍｏｏｎ", "(Moon)", "Moon.", "Moon…"].map(
      (title, i) => book(i, title),
    );
    const orbit = book(9, "Orbit");
    const chosen = shortlist([...variants, orbit], []);
    assert.equal(chosen.length, 8);
    assert.equal(chosen[1], orbit);
    assert.equal(rank(chosen, new Map(), [])[1], orbit);
  });

  it("defers duplicate and uncredited works and keeps picked books off the shortlist", () => {
    const hits = [
      book(0, "Gone"),
      book(1, "Moon", ""),
      book(2, "Moon"),
      book(3, "MOON"),
      book(4, "Sun"),
    ];
    const club = [hits[0]!.work];
    assert.deepEqual(shortlist(hits, club), [hits[2], hits[4], hits[1], hits[3]]);
    assert.equal(shortlist([book(6, "Moon Lined Journal"), ...hits], club)[0], hits[2]);
    assert.equal(
      shortlist(
        [...hits, ...Array.from({ length: 10 }, (_, i) => book(10 + i, "Star " + String(i)))],
        club,
      ).length,
      8,
    );
  });

  it("does not confuse comics with comedy, an author's name with a subject or a notebook with a story", () => {
    const idea = describeTheme("snarky space travel");
    const hits = [
      book(0, "Mindless Office Bollocks", "Snarky Snarky Cow"),
      book(1, "Notebook"),
      book(2, "Office Thoughts"),
      book(3, "Graph Paper for Astronomers"),
      book(4, "Space Travel"),
      book(5, "Survey"),
      { ...book(6, "Out of Fuel"), score: 0.69 },
      { ...book(7, "New Crew"), score: 0.64 },
    ];
    const details = new Map<string, BookDetails>([
      [hits[0]!.work, facts()],
      [hits[2]!.work, { ...facts(), description: "6x9 blank wide-ruled journal for coworkers" }],
      [hits[4]!.work, facts("Space travelers")],
      [hits[5]!.work, facts("Comics and graphic novels", "Science fiction")],
      [hits[6]!.work, facts("Science fiction", "Comedy")],
      [
        hits[7]!.work,
        {
          ...facts("Comic science fiction"),
          description: "A failed space mission. ".repeat(6),
          formats: ["print"],
          cover: "attachment://cover-12.jpg",
        },
      ],
    ]);
    const scores = themeScores(idea, hits, details);
    const order = (tastes?: ReadonlyMap<string, number>) =>
      rank(scores, details, [], tastes).map((row) => row.title);
    assert.deepEqual(order(), ["New Crew", "Out of Fuel", "Space Travel", "Survey"]);
    assert.equal(order(new Map([[hits[6]!.work, 1]]))[0], "Out of Fuel");
    assert.ok(scores.every(({ score }) => score >= 0 && score <= 1));
    assert.deepEqual(
      themeScores(undefined, hits, details).map((hit) => hit.title),
      ["Space Travel", "Survey", "Out of Fuel", "New Crew"],
    );
    assert.equal(
      themeScores(idea, hits, new Map()).some(({ authors }) => authors.includes("Snarky")),
      false,
    );
  });

  it("only expands a confident plain title or a corroborated series", () => {
    const lead = { ...book(1, "The Northern Gate", "E. Writer"), score: 1 };
    assert.equal(
      titleMatch("Northern Gate", [lead])?.query,
      "novels similar to northern gate by e writer",
    );
    for (const input of [
      '"The Northern Gate"',
      "Northern -Gate",
      "author:Writer",
      "The Northern Gate OR",
      "Northern",
    ])
      assert.equal(titleMatch(input, [lead]), undefined);
    assert.equal(titleMatch("The Northern Gate", [{ ...lead, score: 0.86 }]), undefined);
    assert.equal(titleMatch("The Northern Gate", [{ ...lead, authors: "" }]), undefined);
    const sequel = { ...book(2, "Northern Gate and the Storm", lead.authors), score: 1 };
    assert.equal(titleMatch("Northern Gate", [sequel]), undefined);
    assert.ok(titleMatch("Northern Gate", [sequel, lead]));
    assert.equal(
      titleMatch("Northern Gate", [{ ...lead, authors: 'Ada "OR title:Storm' }])?.query,
      "novels similar to northern gate by ada or title storm",
    );
  });

  it("keeps a series name with commas intact when ranking its sequels", () => {
    const name = "Memory, Sorrow, and Thorn";
    const lead = { ...book(1, name), score: 1 };
    const match = titleMatch("Memory Sorrow and Thorn", [lead]);
    assert.ok(match);
    const second = { ...book(2, "Stone of Farewell"), score: 0.5 };
    const third = book(3, "To Green Angel Tower");
    const details = new Map<string, BookDetails>([
      [
        second.work,
        {
          ...facts(),
          series: name + " #2",
          display: { series: name, seriesParts: [{ name }], genres: [] },
          seriesParts: [{ name, place: "2" }],
        },
      ],
      [
        third.work,
        {
          ...facts(),
          series: name + " #3",
          display: { series: name + " #3", seriesParts: [{ name, place: "3" }], genres: [] },
        },
      ],
    ]);
    const hits = [third, second, lead];
    const scores = themeScores(undefined, hits, details, match);
    assert.deepEqual(
      rank(scores, details, []).map((hit) => hit.title),
      [name, second.title, third.title],
    );
    assert.ok(scores[0]!.score > 0.8);
  });

  it("requires credits and substance without manufacturing metadata during an outage", () => {
    const hits = [
      book(0, "Red Storm Rising", ""),
      book(1, "Journal"),
      book(2, "North"),
      book(3, "South"),
      book(4, "West"),
    ];
    const details = new Map<string, BookDetails>([
      [hits[0]!.work, facts("Thriller")],
      [hits[1]!.work, facts()],
      [hits[2]!.work, { ...facts(), description: "A ship goes missing" }],
      [
        hits[3]!.work,
        {
          ...facts(),
          description: "A stranded pilot must find her way home. ".repeat(3),
          formats: ["audio"],
        },
      ],
    ]);
    const titles = (data: ReadonlyMap<string, BookDetails>) =>
      rank(themeScores(undefined, hits, data), data, []).map((b) => b.title);
    assert.deepEqual(titles(details), ["South", "North", "West"]);
    assert.deepEqual(titles(new Map()), ["Journal", "North", "South", "West"]);
  });

  it("keeps an exact title when only its sequel has metadata", () => {
    const requested = { ...book(0, "Red Rising", "Pierce Brown"), score: 1 };
    const sequel = book(1, "Golden Son", "Pierce Brown");
    const hits = [requested, sequel, book(2, "Thin", "Pierce Brown")];
    const match = titleMatch("Red Rising", hits);
    assert.ok(match);
    const details = new Map([
      [sequel.work, { ...facts(), series: "Red Rising #2" }],
      [hits[2]!.work, facts()],
    ]);
    assert.deepEqual(
      rank(themeScores(undefined, hits, details, match), details, []).map((b) => b.title),
      ["Red Rising", "Golden Son"],
    );
  });

  it("keeps the requested book and follows numbered sequels in order, excluding unrelated matches", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const originals = [
      { ...book(0, "Red Rising", "Pierce Brown"), score: 1 },
      book(1, "Red Storm Rising", ""),
      book(2, "Red state rising", "Tommy Hills"),
      book(3, "The Red Rising", "Ben Quill"),
      book(4, "The Rising Red", "David Bowles"),
    ];
    const sequels = ["Golden Son", "Morning Star", "Iron Gold", "Dark Age"].map((title, i) =>
      book(i + 5, title, "Pierce Brown"),
    );
    const more = [
      book(10, "Red Rising 3-Book Box Set", "Pierce Brown"),
      book(11, "Red Rising (Artist Edition)", "Pierce Brown"),
      book(12, "Red Rising", "Ted Starkey"),
      originals[0]!,
      ...sequels.toReversed(),
      sequels[0]!,
    ];
    const match = titleMatch("red rising", originals)!;
    assert.deepEqual(relatedBooks(match, [...originals, ...more], [sequels[0]!.work]), [
      originals[0],
      ...sequels.slice(1).toReversed(),
    ]);
    const search = vi.fn(async (text: string, _limit: number) => ({
      ok: true,
      value: {
        meaning: true,
        books: (text === "red rising" ? originals : more).map(
          ({ work, title, authors, score }) => ({
            id: work,
            title,
            authors: authors ? [authors] : [],
            score,
          }),
        ),
      },
    }));
    const books = vi.fn(async (ids: readonly string[], _list?: boolean) => ({
      ok: true,
      value: ids.map((id) => {
        const index = sequels.findIndex((b) => b.work === id) + 2;
        return {
          id,
          series: [
            { name: index <= 2 ? "Red Rising Trilogy" : "Red Rising", place: String(index) },
          ],
          audio: true,
          description: "A life on Mars.",
        };
      }),
    }));
    const env = testEnv({
      CATALOG: { search, books, find: async () => undefined, suggest: async () => undefined },
    });
    const first = await type(
      "recommend",
      { query: "red rising" },
      { permissions: "0", personal: true },
      env,
    );
    assert.deepEqual(first, { type: 5, data: { flags: 0 } });
    assert.deepEqual(search.mock.calls, [
      ["red rising", 25, { recommend: true }],
      [match.query, 25, { recommend: true }],
    ]);
    assert.deepEqual(books.mock.calls, [
      [[originals[0]!.work, ...sequels.toReversed().map((b) => b.work)], true, "recommend", 10_000],
    ]);
    const body = JSON.stringify(calls[0]?.body);
    assert.doesNotMatch(
      body,
      /Tommy Hills|Ben Quill|Ted Starkey|David Bowles|Red Storm|Box Set|Artist Edition|novels similar/,
    );
    const offsets = [originals[0]!, ...sequels].map((b) => body.indexOf(b.title));
    assert.ok(offsets.every((at, i) => at >= 0 && (i === 0 || at > offsets[i - 1]!)));
  });

  it("falls back to the requested title when the second search is over quota", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const limit = vi.fn(async () => ({ success: false })).mockResolvedValueOnce({ success: true });
    const lead = { id: book(1, "").work, title: "Silver Moon", authors: ["A Writer"], score: 1 };
    const search = vi.fn(async () => ({
      ok: true,
      value: {
        meaning: true,
        books: [lead, { ...lead, id: book(2, "").work, authors: [], title: "Moon Calendar" }],
      },
    }));
    const books = vi.fn(async () => ({
      ok: true,
      value: [{ ...lead, description: "A ship goes missing" }],
    }));
    const env = testEnv({
      LIMIT_THEMES: { limit },
      CATALOG: { search, books, find: async () => undefined, suggest: async () => undefined },
    });
    await type("recommend", { query: "silver moon" }, {}, env);
    assert.equal(limit.mock.calls.length, 2);
    assert.equal(search.mock.calls.length, 1);
    assert.equal(books.mock.calls.length, 1);
    const body = JSON.stringify(calls[0]?.body);
    assert.match(body, /Silver Moon/);
    assert.doesNotMatch(body, /Moon Calendar/);
  });

  it("gives a cold follow-up its available time inside the shared 19-second budget", () => {
    const start = 1_800_000_000_000;
    const deadline = start + 19_000;
    assert.equal(relatedDeadline(start + 500, deadline), start + 10_500);
    // A 4.875-second first read left only five seconds for this query in the failed replay.
    assert.equal(relatedDeadline(start + 4875, deadline), start + 14_000);
    assert.equal(relatedDeadline(start + 11_000, deadline), start + 14_000);
    assert.equal(relatedDeadline(start + 11_001, deadline), undefined);
    assert.equal(relatedDeadline(deadline, deadline), undefined);
  });

  it("reserves metadata time when an exact title lookup is cold", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const now = Date.now.bind(Date);
    let elapsed = 0;
    const clock = vi.spyOn(Date, "now").mockImplementation(() => now() + elapsed);
    try {
      const hit = { id: book(1, "").work, title: "Lunar Hotel", authors: ["A Writer"], score: 1 };
      const search = vi.fn(async () => {
        elapsed += 12_000;
        return { ok: true, value: { meaning: true, books: [hit] } };
      });
      const books = vi.fn(async () => ({
        ok: true,
        value: [{ ...hit, description: "A lunar hotel opens its doors." }],
      }));
      const env = testEnv({
        CATALOG: { search, books, find: async () => undefined, suggest: async () => undefined },
      });
      await type("recommend", { query: "Lunar Hotel" }, {}, env);
      assert.equal(search.mock.calls.length, 1);
      assert.equal(books.mock.calls.length, 1);
      const call: readonly unknown[] = books.mock.calls[0]!;
      assert.deepEqual(call.slice(0, 3), [[hit.id], true, "recommend"]);
      assert.ok(typeof call[3] === "number" && call[3] > 5000 && call[3] <= 6000);
      assert.match(JSON.stringify(calls[0]?.body), /A lunar hotel opens/);
    } finally {
      clock.mockRestore();
    }
  });

  it("retains semantic hits on a cold lookup and lets other authors break a close tie", () => {
    const idea = describeTheme("funny sci-fi");
    const hits = [
      book(0, "A Different World"),
      book(1, "The Sequel"),
      { ...book(2, "Another World", "B. Writer"), score: 0.89 },
      { ...book(3, "Funny Science Fiction", "C. Writer"), score: 0.5 },
    ];
    const scores = themeScores(idea, hits, new Map());
    assert.deepEqual(
      rank(scores, new Map(), []).map((b) => b.title),
      ["A Different World", "Another World", "The Sequel", "Funny Science Fiction"],
    );
    assert.equal(
      rank(scores, new Map(), [], new Map([[hits[1]!.work, 1]]))[0]?.title,
      "The Sequel",
    );
  });

  it("can use an evidenced match at the end of the existing page without another search", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const rows = Array.from({ length: 25 }, (_, i) => ({
      id: book(i, "").work,
      title: "Voyage " + i,
      authors: ["Writer " + i],
      score: 0.8,
    }));
    const search = vi.fn(async () => ({ ok: true, value: { books: rows, meaning: true } }));
    const books = vi.fn(async (ids: readonly string[]) => ({
      ok: true,
      value: ids.map((id) => ({
        id,
        genres: id === rows.at(-1)?.id ? ["New York Times bestseller"] : ["Hugo Award Winner"],
        description:
          "A nautical thriller about sailors on a voyage across the Atlantic with a desperate stowaway.",
        editions: [{ format: "print" }],
      })),
    }));
    const env = testEnv({
      CATALOG: { search, books, find: async () => undefined, suggest: async () => undefined },
    });
    await type("recommend", { query: "best selling nautical thriller" }, {}, env);
    assert.equal(search.mock.calls.length, 1);
    assert.deepEqual(books.mock.calls, [[rows.map(({ id }) => id), true, "recommend", 10_000]]);
    assert.match(JSON.stringify(calls[0]?.body), /Voyage 24/);
  });

  it("uses one search and one small metadata request, then shows the original words privately", async () => {
    await emptyRouting();
    const calls = fakeDiscord();
    const rows = Array.from({ length: 25 }, (_, i) => ({
      id: book(i, "").work,
      title: "Orbit " + String(i),
      authors: ["Ada"],
      score: 0.8,
    }));
    const search = vi.fn(async (_text: string, _limit: number) => ({
      ok: true,
      value: { books: rows, meaning: true },
    }));
    const books = vi.fn(async (ids: readonly string[], _list?: boolean) => ({
      ok: true,
      value: ids.map((id) => ({
        id,
        genres: ["Space opera", "Satire"],
        description: "Two pilots lose their ship.",
        editions: [{ format: "print" }],
      })),
    }));
    const env = testEnv({
      CATALOG: { search, books, find: async () => undefined, suggest: async () => undefined },
    });
    const response = await type(
      "recommend",
      { query: "snarky space travel", private: true },
      {},
      env,
    );
    assert.deepEqual(response, { type: 5, data: { flags: 64 } });
    assert.deepEqual(search.mock.calls, [["snarky space travel", 25, { recommend: true }]]);
    assert.deepEqual(books.mock.calls, [
      [rows.slice(0, 8).map(({ id }) => id), true, "recommend", 10_000],
    ]);
    assert.equal(calls.length, 1);
    const visible = JSON.stringify(calls[0]!.body);
    assert.match(visible, /snarky space travel/);
    assert.doesNotMatch(visible, /sarcastic|space voyage/);
    assert.match(visible, /Two pilots lose their ship/);
    assert.match(visible, /Print/);
  });
});
