/**
 * Unit tests for the pure planning and mapping in `people.ts`.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { MetadataPersonParams } from "@bookclerk/plugin-sdk/workerd";

import {
  MAX_HTML_CHARS,
  MAX_ROWS,
  biographyOf,
  lineOf,
  personFacts,
  personFromQuery,
  personQueryUrl,
  pictureFromQuery,
  planPerson,
  spellings,
} from "../src/people.ts";

/** A narrator with no ids and no works. */
const NARRATOR: MetadataPersonParams = {
  name: "Scott Brick",
  roles: ["narrator"],
  ids: [],
  workIdentifiers: [],
  languages: ["en-US", "de"],
};

/**
 * The SPARQL text a request asks with.
 *
 * @param params - The host's request.
 * @returns The query, or `undefined` when nothing is asked.
 */
function sparql(params: MetadataPersonParams): string | undefined {
  const url = personQueryUrl(planPerson(params));
  return url === undefined ? undefined : (new URL(url).searchParams.get("query") ?? "");
}

/** One Query Service row: how the person was found, who, and an occupation. */
type Row = [how: string, person: string, occupation?: string];

/**
 * A Query Service answer.
 *
 * @param rows - Its rows.
 * @returns The parsed body.
 */
function answer(...rows: Row[]): unknown {
  const uri = (id: string): object => ({ value: `http://www.wikidata.org/entity/${id}` });
  return {
    results: {
      bindings: rows.map(([how, p, occ]) => ({
        how: { value: how },
        p: uri(p),
        ...(occ === undefined ? {} : { occ: uri(occ) }),
      })),
    },
  };
}

test("a person is asked for by ids, works and, for narrators, name", () => {
  const all = sparql({
    ...NARRATOR,
    ids: [
      { source: "audible", value: "b001igfhw6", marketplace: "us" },
      { source: "openlibrary", value: "ol1394865a" },
      { source: "audible", value: "nope" },
      { source: "libro", value: "B000000000" },
    ],
    workIdentifiers: [
      { scheme: "openLibraryWork", value: "OL17091839W" },
      { scheme: "isbn", value: "9780316129084" },
    ],
  });
  assert.match(all ?? "", /VALUES \?v \{ "B001IGFHW6" \} \?p wdt:P4862 \?v/);
  assert.match(all ?? "", /VALUES \?v \{ "OL1394865A" \} \?p wdt:P648 \?v/);
  assert.match(all ?? "", /"OL17091839W" \} \?w wdt:P648/);
  assert.match(all ?? "", /"978-0-316-12908-4"/);
  assert.match(all ?? "", /wdt:P957/);
  assert.match(all ?? "", /"Scott Brick"@mul "Scott Brick"@en "Scott Brick"@de/);
  assert.doesNotMatch(all ?? "", /B000000000/);
});

test("an author is never asked for by name alone", () => {
  assert.equal(sparql({ ...NARRATOR, roles: ["author"] }), undefined);
  assert.equal(sparql({ ...NARRATOR, name: "x".repeat(300) }), undefined);
  assert.equal(sparql({ ...NARRATOR, name: "\uD800" }), undefined);
});

test("a name cannot leave its literal", () => {
  const asked = sparql({ ...NARRATOR, name: 'A"@en } ?p ?q ?r . \\ #\n' }) ?? "";
  assert.ok(asked.includes('"A\\"@en } ?p ?q ?r . \\\\ #"@mul'));
});

test("initials are asked for in every spacing", () => {
  assert.deepEqual(spellings("P. J. Ochlan"), ["P. J. Ochlan", "P.J. Ochlan"]);
  assert.deepEqual(spellings("P.J. Ochlan"), ["P.J. Ochlan", "P. J. Ochlan"]);
  assert.deepEqual(spellings("Scott Brick"), ["Scott Brick"]);
});

test("the most certain way that finds anyone decides", () => {
  assert.equal(personFromQuery(answer(["id", "Q1"], ["work", "Q2"], ["name", "Q3"])), "Q1");
  assert.equal(personFromQuery(answer(["work", "Q2"], ["name", "Q3", "Q20856740"])), "Q2");
  assert.equal(personFromQuery(answer(["id", "Q1"], ["id", "Q9"], ["work", "Q2"])), undefined);
  assert.equal(personFromQuery(answer(["work", "Q1"], ["work", "Q2"])), undefined);
  assert.equal(personFromQuery(answer()), undefined);
  assert.equal(personFromQuery("x"), undefined);
});

test("a name counts only when it leaves one person who reads aloud", () => {
  const audiobook = "Q20856740";
  assert.equal(
    personFromQuery(answer(["name", "Q1", audiobook], ["name", "Q2", "Q2405480"], ["name", "Q3"])),
    "Q1",
    "an audiobook narrator before a voice actor",
  );
  assert.equal(
    personFromQuery(answer(["name", "Q1", audiobook], ["name", "Q2", audiobook])),
    undefined,
    "two narrators of one name",
  );
  assert.equal(personFromQuery(answer(["name", "Q1", "Q33999"])), "Q1", "the only one, who acts");
  assert.equal(
    personFromQuery(answer(["name", "Q1", "Q33999"], ["name", "Q2", "Q36180"])),
    undefined,
    "an actor with a namesake",
  );
  assert.equal(personFromQuery(answer(["name", "Q1", "Q36180"])), undefined, "a writer");
  const full = Array.from({ length: MAX_ROWS }, (): Row => ["name", "Q1", audiobook]);
  assert.equal(personFromQuery(answer(...full)), undefined, "a full answer hides namesakes");
});

test("the preferred picture is used and deprecated ones never", () => {
  const read = (name: string): unknown =>
    JSON.parse(
      readFileSync(new URL(`../fuzz/person_entities_response/${name}`, import.meta.url), "utf8"),
    ) as unknown;
  const id = "Q12053543";
  assert.equal(personFacts(read("seed_01_ranks.json"), id, ["en"])?.picture, "Best.jpg");
  assert.deepEqual(personFacts(read("seed_00_person.json"), id, ["fr", "de"])?.articles, [
    { lang: "de", title: "Scott Brick" },
  ]);
  assert.equal(personFacts(read("seed_02_missing.json"), id, ["en"]), undefined);
  assert.equal(personFacts({}, id, ["en"]), undefined);
});

test("credits become one line of plain text", () => {
  assert.equal(lineOf('<a href="x">Ann &amp; Ben</a>\n<br/>2020', 100), "Ann & Ben 2020");
  assert.equal(lineOf("<style>.a{}</style>Ann&#8217;s", 100), "Ann\u2019s");
  assert.equal(lineOf("&nope; &#x41; &#x110000;", 100), "&nope; A");
  assert.equal(lineOf("a < b", 100), "a < b");
  assert.equal(lineOf("<b></b>", 100), undefined);
  assert.equal(lineOf("too long", 3), undefined);
  assert.equal(lineOf("x".repeat(MAX_HTML_CHARS + 1), 1e6), undefined);
  assert.equal(lineOf(7, 100), undefined);
});

test("a picture comes only from Commons' own hosts", () => {
  const picture = (info: object): unknown =>
    pictureFromQuery({ query: { pages: [{ imageinfo: [info] }] } });
  assert.deepEqual(
    picture({
      url: "https://upload.wikimedia.org/a.jpg",
      descriptionurl: "https://evil.example/File:A",
    }),
    { imageUrl: "https://upload.wikimedia.org/a.jpg", sourceName: "Wikimedia Commons" },
  );
  assert.equal(picture({ url: "http://upload.wikimedia.org/a.jpg" }), undefined);
  assert.equal(picture({ url: "https://upload.wikimedia.org.evil.example/a.jpg" }), undefined);
  assert.equal(picture({ url: "https://me@upload.wikimedia.org/a.jpg" }), undefined);
  assert.equal(pictureFromQuery({ query: {} }), undefined);
  assert.equal(pictureFromQuery({ query: { pages: [{ missing: true }] } }), undefined);
});

test("an empty introduction is no biography", () => {
  assert.equal(biographyOf("en", { title: "X", revision: "1", extract: " \n\n " }), undefined);
});
