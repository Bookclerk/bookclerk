/** Verify genre interpretation independently of the work IDs in any one catalog release. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { bookQuery } from "./book-query.ts";
import { describeTheme, recommendationText } from "./recommendation.ts";

it("turns complete genre requests into one plain semantic search only in recommendation mode", () => {
  for (const [request, cue] of [
    ["space opera", /interstellar/],
    ["EPIC space-operas", /interstellar/],
    ["Martian space opera", /Mars/],
    ["space opera set on Mars", /Mars/],
    ["military science fiction", /soldiers/],
    ["political space opera", /diplomacy/],
    ["first contact sci-fi", /alien/],
    ["alien invasion", /Earth/],
    ["cyberpunk", /hackers/],
    ["sci-fi", /technology/],
    ["epic fantasy books", /dragons/],
    ["political fantasy", /throne/],
    ["urban fantasy", /city/],
    ["sword & sorcery", /magic/],
    ["gothic horror", /mansion/],
    ["historical romance", /courtship/],
    ["murder mysteries", /detective/],
  ] as const) {
    const expansion = recommendationText(request, { recommend: true });
    assert.match(expansion, cue, request);
    assert.equal(bookQuery(expansion).meaning, expansion);
    assert.equal(recommendationText(request, undefined), request);
    assert.equal(recommendationText(request, { recommend: false }), request);
    for (const literal of [
      '"' + request + '"',
      "author:Writer " + request,
      request + " -audio",
      request + " OR comedy",
      request + " near Jupiter",
    ])
      assert.equal(recommendationText(literal, { recommend: true }), literal);
  }
});

it("retains both the subject and the chosen setting, and leaves titles and credits alone", () => {
  const mars = describeTheme("Martian space opera");
  assert.ok(mars);
  assert.equal(mars.query, describeTheme("Mars space operas")?.query);
  assert.notEqual(mars.query, describeTheme("space opera")?.query);
  assert.ok(mars.concepts.every((term) => term.test("Science fiction about settlers on Mars.")));
  assert.ok(!mars.concepts[1].test("Science fiction about the stars."));
  assert.ok(!mars.concepts[0].test("Martian geology"));
  for (const request of [
    "Space Opera by Catherynne M Valente",
    "The Martian",
    "Space Operatic",
    "Red Rising",
    "Martian Chronicles",
    "a political fantasy about elven diplomats",
    "first contact OR fantasy",
  ])
    assert.equal(describeTheme(request), undefined, request);
});

it("matches both spellings of mystery regardless of which form the reader used", () => {
  for (const word of ["mystery", "mysteries"]) {
    const idea = describeTheme("bestselling historical " + word);
    assert.ok(idea);
    assert.equal(idea.query, "a bestselling historical mystery novel");
    assert.match("A historical mystery", idea.concepts[1]);
    assert.match("Historical mysteries", idea.concepts[1]);
    assert.doesNotMatch("Mysterious history", idea.concepts[1]);
  }
});

it("separates requests for a following from short genre subjects without guessing a plot", () => {
  for (const [text, cue, kind] of [
    ["best seller nautical thriller", "nautical thriller", "sales"],
    ["bestselling folklore horror", "folklore horror", "sales"],
    ["family drama best-sellers", "family drama", "sales"],
    ["popular narrative nonfiction books", "narrative nonfiction", "popular"],
    ["popular urban fantasy", "fantasy", "popular"],
  ] as const) {
    const idea = describeTheme(text);
    assert.equal(idea?.reception, kind, text);
    const query = recommendationText(text, { recommend: true });
    assert.ok(query.includes(cue));
    assert.equal(bookQuery(query).meaning, query);
    assert.equal(recommendationText(text, undefined), text);
  }
  for (const text of [
    "Best Sellers",
    "Bestseller by Anne Writer",
    "Popular Mechanics",
    "popular the thriller",
    "best seller genre:horror",
    "best seller legal OR medical thriller",
    "best seller legal AND political thriller",
    "popular sword AND sorcery",
    "popular legal -courtroom thriller",
    'popular "nordic" thriller',
    "best seller 978 0 441 17271 9",
    "popular legal .* thriller",
    "popular fiction where a bird returns to its island",
  ])
    assert.equal(recommendationText(text, { recommend: true }), text);
});
