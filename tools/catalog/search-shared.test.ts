/** Shared reader contracts used by both book and podcast releases. */
import assert from "node:assert/strict";
import { it } from "vitest";
import { BOOK_READS, readTerm, weighSets, type ReadSet } from "./search.ts";
import { bookTerms, parseSearchLine, WordIndex, writeSearchSet } from "./search-build.ts";
import { SearchRows, rowBytes, writeSearchRow, type SearchFile } from "./search-files.ts";
import { guessLanguages, languageByte, votedLanguage } from "./search-languages.ts";
import { namePairs, podcastTerms, wordPairs } from "./search-terms.ts";
import { keyBytes } from "./records.ts";
import { DIMS, keyOf, REVISION, vectorOf } from "./test-support/search-set.ts";

it("keeps language tags and name pairs stable without guessing at a tie", () => {
  const en = languageByte("en-US");
  const es = languageByte(" es-MX");
  assert.ok(en && es && en !== es);
  assert.equal(languageByte("yue"), languageByte("zh"));
  assert.equal(languageByte("unknown"), 0);
  assert.deepEqual(guessLanguages("日本語の本"), [languageByte("ja")]);
  assert.deepEqual(guessLanguages("¿Qué es el español?"), [es]);
  assert.deepEqual(guessLanguages("1984"), []);
  assert.deepEqual(
    votedLanguage([
      { language: en, fit: 1 },
      { language: es, fit: 1 },
    ]),
    [],
  );
  assert.deepEqual(
    votedLanguage([
      { language: en, fit: 0.5 },
      { language: en, fit: 0.5 },
      { language: es, fit: 0.25 },
    ]),
    [en],
  );
  assert.deepEqual(votedLanguage([{ language: 0, fit: 1 }]), []);
  assert.deepEqual(namePairs("with Ursula K. Le and Frank Herbert"), [
    "+ursula k",
    "+ursula le",
    "+k le",
    "+frank herbert",
  ]);
  assert.deepEqual(wordPairs("near 本 water"), []);
});

it("recovers marks and unit vectors from the specified row of a range", () => {
  const stride = rowBytes(DIMS);
  const values = new Uint8Array(stride * 3);
  const vector = new Int8Array(DIMS);
  vector.set([3, 4]);
  writeSearchRow(
    {
      id: keyBytes(keyOf(1)),
      vector,
      title: "Historia",
      authors: [],
      language: languageByte("es"),
      recommended: 107,
    },
    values.subarray(2 * stride),
  );
  const rows = new SearchRows(5, values.subarray(stride), DIMS);
  assert.deepEqual(rows.marks(1), { language: languageByte("es"), recommended: 107 });
  assert.deepEqual(rows.vector(1), vectorOf({ 0: 3, 1: 4 }));
  assert.equal(rows.vector(-1), undefined);
  assert.equal(rows.vector(2), undefined);
});

it("matches an indexed series and uses language only to break otherwise equal lexical scores", async () => {
  const work = parseSearchLine(
    JSON.stringify({
      id: keyOf(1),
      title: "Harbor",
      authors: [],
      description: "",
      genres: [],
      series: ["Shoreline"],
      names: { editions: 5, series: [["Coast", 3]], titles: [["Harbor", 5]] },
    }),
  );
  assert.ok(bookTerms(work).weighed?.has("=shoreline"));
  const words = new WordIndex();
  const works = ["en", "es", "es", "es", "es", "es"].map((tag, i) => {
    words.add({ terms: ["historia"] });
    return {
      key: keyOf(i + 1),
      title: "Historia " + String(i),
      authors: [],
      language: languageByte(tag),
    };
  });
  const set = build(works, words);
  for (const text of ["historia", "historia en español"]) {
    const { candidates } = await weighSets(text, 6, Promise.resolve(undefined), [set], BOOK_READS, {
      terms: podcastTerms,
      wordShare: () => 1,
      languages: guessLanguages,
    });
    assert.equal(candidates.length, 6);
    assert.deepEqual(
      candidates.map(({ rows, at }) => rows.marks(at).language),
      ["es", "es", "es", "es", "es", "en"].map(languageByte),
    );
  }
});

it("keeps absolute offsets across the 1 MiB posting flush and term table growth", async () => {
  const terms = Array.from({ length: 44000 }, (_, i) => "term" + i);
  const words = new WordIndex();
  const works = Array.from({ length: 13 }, (_, i) => {
    words.add({ terms });
    return { key: keyOf(i), title: "Volume " + i, authors: [] };
  });
  const set = build(works, words);
  assert.equal(set.manifest.sizes.postings, terms.length * works.length * 2);
  const crossing = Math.floor((1 << 20) / (works.length * 2));
  for (const i of [0, crossing - 1, crossing, crossing + 1, terms.length - 1]) {
    assert.deepEqual(
      await readTerm(set, terms[i]!),
      works.map((_, index) => index),
    );
  }
  assert.deepEqual(await readTerm(set, "absent"), []);
});

/** Append emitted file pieces in writer order, exactly as the offline release does. */
function build(works: Parameters<typeof writeSearchSet>[0]["works"], words: WordIndex): ReadSet {
  const parts = new Map<SearchFile, Uint8Array[]>();
  const pieces = writeSearchSet({
    works,
    words,
    vectors: { dims: DIMS, bytes: new Int8Array(works.length * DIMS).fill(1) },
    generation: "fixture",
    model: "tiny",
    revision: REVISION,
    commonShare: 1,
  });
  let part = pieces.next();
  while (!part.done) {
    const { file, bytes } = part.value;
    parts.set(file, [...(parts.get(file) ?? []), bytes]);
    part = pieces.next();
  }
  const files = new Map([...parts].map(([key, values]) => [key, Buffer.concat(values)]));
  return {
    manifest: part.value,
    centers: async () => undefined,
    read: async (file, offset, length) => files.get(file)!.subarray(offset, offset + length),
  };
}
