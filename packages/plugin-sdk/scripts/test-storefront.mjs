#!/usr/bin/env node
/**
 * Storefront record helpers: the shared text vectors (the same expected
 * values the Rust storefront crate and the Python SDK check), plus the
 * credit, identifier and series shapes.
 */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const {
  abridgementFromFlag,
  creditsFromDisplay,
  decodeHtmlEntities,
  identifier,
  languageRank,
  normalizeIdentifier,
  normalizeLanguage,
  sampleUrl,
  seriesEntries,
  entityPageWindow,
  MAX_ENTITY_PAGE,
  splitDisplayNames,
} = await import(join(root, "../dist/storefront.js"));

const vectors = JSON.parse(
  readFileSync(join(root, "fixtures/storefront-text-vectors.json"), "utf8"),
);
const orNull = (value) => value ?? null;
for (const v of vectors.decode) assert.equal(decodeHtmlEntities(v.input), v.expected, v.input);
for (const v of vectors.split) assert.deepEqual(splitDisplayNames(v.input), v.expected, v.input);
for (const v of vectors.identifiers) {
  assert.equal(orNull(normalizeIdentifier(v.scheme, v.input)), v.expected, v.input);
}
for (const v of vectors.languages) {
  assert.equal(orNull(normalizeLanguage(v.input)), v.expected, v.input);
}
for (const v of vectors.sampleUrls) assert.equal(orNull(sampleUrl(v.input)), v.expected, v.input);
console.log("ok shared text vectors");

assert.deepEqual(creditsFromDisplay("Dick Hill &amp; Peter Giles", "narrator"), [
  { name: "Dick Hill", role: "narrator", level: "roleDefault" },
  { name: "Peter Giles", role: "narrator", level: "roleDefault" },
]);
assert.deepEqual(creditsFromDisplay(undefined, "author"), []);
assert.deepEqual(identifier("asin", " B00X ", " us "), {
  scheme: "asin",
  value: "B00X",
  marketplace: "us",
});
assert.deepEqual(identifier("isbn", "9780306406157", " "), {
  scheme: "isbn",
  value: "9780306406157",
});
assert.equal(identifier("isbn", "  "), undefined);
assert.deepEqual(seriesEntries(" Saga ", " 3 "), [{ name: "Saga", position: "3" }]);
assert.deepEqual(seriesEntries("Saga", " "), [{ name: "Saga" }]);
assert.deepEqual(seriesEntries(null, "1"), []);
assert.deepEqual(seriesEntries("Saga", null, " saga "), [{ name: "Saga", storeSeriesId: "saga" }]);
assert.equal(languageRank("english", "en"), 0);
assert.equal(languageRank(undefined, "en"), 1);
assert.equal(languageRank("spanish", "en"), 2);
assert.equal(languageRank("español", "es"), 0);
assert.equal(abridgementFromFlag(undefined), "unknown");
assert.equal(abridgementFromFlag(true), "abridged");
assert.equal(abridgementFromFlag(false), "unabridged");
console.log("ok credit, identifier, series and language shapes");

assert.deepEqual(entityPageWindow(45, 1, 20), { start: 0, end: 20, nextPage: 2 });
assert.deepEqual(entityPageWindow(45, 3, 20), { start: 40, end: 45 });
assert.deepEqual(entityPageWindow(45, 0, 0), { start: 0, end: 20, nextPage: 2 });
assert.deepEqual(entityPageWindow(45, 9, 20), { start: 45, end: 45 });
assert.equal(entityPageWindow(500, 1, 10_000).end, MAX_ENTITY_PAGE);
