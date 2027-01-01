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
