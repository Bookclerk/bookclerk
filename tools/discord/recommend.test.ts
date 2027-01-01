// Short theme requests, candidate quality, club preferences and disclosure.
import assert from "node:assert/strict";
import { afterEach, describe, it, vi } from "vitest";

import type { BookDetails, FoundBook } from "./catalog.ts";
import { rank } from "./recommend.ts";
import { describeTheme, shortlist, themeScores } from "./theme.ts";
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
    for (const prompt of [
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
    assert.deepEqual(themeScores(undefined, hits, details), hits);
    assert.equal(
      themeScores(idea, hits, new Map()).some(({ authors }) => authors.includes("Snarky")),
      false,
    );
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
    const response = await type("recommend", { theme: "snarky space travel" }, {}, env);
    assert.deepEqual(response, { type: 5, data: { flags: 64 } });
    assert.deepEqual(search.mock.calls, [[describeTheme("snarky space travel")?.query, 25]]);
    assert.deepEqual(books.mock.calls, [[rows.slice(0, 8).map(({ id }) => id), true]]);
    assert.equal(calls.length, 1);
    const visible = JSON.stringify(calls[0]!.body);
    assert.match(visible, /snarky space travel/);
    assert.doesNotMatch(visible, /sarcastic|space voyage/);
    assert.match(visible, /Two pilots lose their ship/);
    assert.match(visible, /Print/);
  });
});
