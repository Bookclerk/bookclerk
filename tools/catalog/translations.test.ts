// Translation links: which Wikidata claims make one, and which do not.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { formatId, openLibraryWorkId } from "./ids.ts";
import { comparedLanguage, languageCode } from "./languages.ts";
import { recordAnswers, recordKey } from "./records.ts";
import {
  editionLanguages,
  translationClaim,
  translationDoubt,
  translationEntries,
  Translations,
  type TranslationClaim,
  type TranslationLink,
} from "./translations.ts";
import type { WikidataEntity } from "./wikidata-dump.ts";

/**
 * An entity with only the fields a test sets.
 *
 * @param qid - Its id.
 * @param fields - The fields set.
 * @returns The entity.
 */
function entity(qid: string, fields: Partial<WikidataEntity> = {}): WikidataEntity {
  return {
    qid,
    instanceOf: [],
    identifiers: [],
    authors: [],
    series: [],
    genres: [],
    awards: [],
    viaf: [],
    isni: [],
    pseudonyms: [],
    ...fields,
  };
}

const french = entity("Q150", { label: "French" });
const english = entity("Q1860", { label: "English" });
const british = entity("Q7979", { label: "British English" });
const odd = entity("Q9", { label: "A language no table lists" });
const several = entity("Q20923490", { label: "Multilingual" });
const original = entity("Q191838", {
  identifiers: [{ scheme: "olid", value: "OL1W" }],
  languages: ["Q150"],
});
const linked = new Map([french, english, british, odd, several, original].map((e) => [e.qid, e]));
const edition = entity("Q500", {
  instanceOf: ["Q3331189"],
  editionOf: "Q191838",
  languages: ["Q1860"],
});

/**
 * The id bytes of an Open Library work.
 *
 * @param n - Its number.
 * @returns The 16 bytes.
 */
async function work(n: number): Promise<Uint8Array> {
  return (await openLibraryWorkId(`OL${n}W`)).bytes;
}

/**
 * Settles claims given as [translated work, original work, item number,
 * the original's language].
 *
 * @param claims - The claims; originals are French by default.
 * @param languages - Codes of each work's editions' languages, English by default.
 * @param missing - A work the catalog has no record of.
 * @returns The links.
 */
async function settle(
  claims: readonly (readonly [number, number, number, string?])[],
  languages: Readonly<Record<number, readonly string[]>> = {},
  missing?: number,
): Promise<TranslationLink[]> {
  const all = new Translations();
  const spoken = new Map<string, Set<string>>();
  for (const [translated, from, item, language] of claims) {
    const claim: TranslationClaim = {
      item: `Q${item}`,
      parent: `Q${from}000`,
      original: `OL${from}W`,
      originalLanguages: [language ?? "fre"],
      languages: ["eng"],
    };
    const id = await work(translated);
    all.add(claim, [id]);
    spoken.set(recordKey(id), new Set(languages[translated] ?? ["eng"]));
  }
  const absent = missing === undefined ? undefined : recordKey(await work(missing));
  return all.links(
    (key) => spoken.get(key),
    (key) => key !== absent,
  );
}

describe("translation claims", () => {
  it("reads an edition in another language than its work", () => {
    assert.deepEqual(translationClaim(edition, linked), {
      item: "Q500",
      parent: "Q191838",
      original: "OL1W",
      originalLanguages: ["fre"],
      languages: ["eng"],
    });
  });

  it("makes none of anything less certain", () => {
    const none = (fields: Partial<WikidataEntity>, over: WikidataEntity[] = []): void => {
      const all = new Map([...linked, ...over.map((e) => [e.qid, e] as const)]);
      assert.equal(translationClaim({ ...edition, ...fields }, all), undefined);
    };
    // An omnibus or another kind of book, even one that is also an edition.
    none({ instanceOf: ["Q3331189", "Q13137339"] });
    none({ instanceOf: ["Q7725634"] });
    none({ instanceOf: [] });
    // The original's own language, or one that is not known.
    none({ languages: ["Q150"] });
    none({ languages: ["Q1860", "Q150"] });
    none({ languages: ["Q9"] });
    none({ languages: [] });
    none({ languages: ["Q20923490"] });
    none({}, [{ ...original, languages: ["Q20923490"] }]);
    none({}, [{ ...original, languages: [] }]);
    none({ languages: ["Q7979"] }, [{ ...original, languages: ["Q1860"] }]);
    // No original, or one that Open Library has twice or not at all.
    none({ editionOf: "Q404" });
    none({}, [{ ...original, identifiers: [] }]);
    none({}, [
      {
        ...original,
        identifiers: [
          { scheme: "olid", value: "OL1W" },
          { scheme: "olid", value: "OL2W" },
        ],
      },
    ]);
  });

  it("takes an edition's stated language only when its record names none", () => {
    const stated = new Set(["ger"]);
    assert.deepEqual(editionLanguages(["eng", "cmn"], stated), new Set(["eng", "chi"]));
    // A code that names a language stays beside the stated ones.
    for (const [recorded, known] of [
      [[], []],
      [["und"], []],
      [["eng", "mul"], ["eng"]],
    ] as const) {
      assert.deepEqual(editionLanguages(recorded, stated), new Set([...known, "ger"]));
      assert.equal(editionLanguages(recorded), undefined);
    }
    const all = new Translations();
    const claim = translationClaim(edition, linked);
    assert.ok(claim !== undefined);
    all.add(claim, [], ["aa"]);
    assert.deepEqual(all.stated, new Map([["aa", new Set(["eng"])]]));
  });

  it("knows the variants of a language as one", () => {
    assert.equal(languageCode("British English"), languageCode("English"));
    assert.equal(languageCode("Klingon"), undefined);
    assert.equal(comparedLanguage("cmn"), languageCode("Mandarin"));
    assert.equal(comparedLanguage("fre"), "fre");
    assert.equal(comparedLanguage("und"), undefined);
  });
});

describe("translation doubts", () => {
  it("doubts an item that may translate another work", () => {
    const parent = { parent: "Q191838", originals: ["OL1W"] };
    assert.deepEqual(translationDoubt({ ...edition, languages: [] }, linked), parent);
    assert.deepEqual(translationDoubt({ ...edition, instanceOf: ["Q13137339"] }, linked), parent);
    assert.deepEqual(translationDoubt({ ...edition, editionOf: "Q404" }, linked), {
      parent: "Q404",
      originals: [],
    });
    // Several originals: it says nothing of any one of them.
    const { editionOf: _, ...collection } = edition;
    assert.equal(translationClaim({ ...collection, editionOfSeveral: true }, linked), undefined);
    assert.deepEqual(translationDoubt({ ...collection, editionOfSeveral: true }, linked), {
      originals: [],
    });
    // The original's own language, or no original named: no translation.
    assert.equal(translationDoubt({ ...edition, languages: ["Q150"] }, linked), undefined);
    assert.equal(translationDoubt(original, linked), undefined);
  });

  it("links no work that is doubted, nor one to it", async () => {
    const claim = translationClaim(edition, linked);
    assert.ok(claim !== undefined);
    const linksWith = async (about: number, parent: string | undefined, originals: string[]) => {
      const all = new Translations();
      all.add(claim, [await work(2)]);
      all.doubt({ ...(parent === undefined ? {} : { parent }), originals }, [await work(about)]);
      return (
        await all.links(
          () => new Set(["eng"]),
          () => true,
        )
      ).length;
    };
    assert.equal(await linksWith(2, "Q7", ["OL9W"]), 0);
    assert.equal(await linksWith(1, "Q7", []), 0);
    assert.equal(await linksWith(2, undefined, []), 0);
    // An original with two works, one of them the translation itself.
    assert.equal(await linksWith(2, "Q7", ["OL2W", "OL3W"]), 0);
    assert.equal(await linksWith(2, "Q7", ["OL2W"]), 1);
    // An unsure item of the same original, or of the work's own, says nothing new.
    assert.equal(await linksWith(2, "Q191838", ["OL1W"]), 1);
    assert.equal(await linksWith(1, "Q191838", ["OL1W"]), 1);
  });
});

describe("translation links", () => {
  it("names the works and originals whose records it needs", async () => {
    const claim = translationClaim(edition, linked);
    assert.ok(claim !== undefined);
    const all = new Translations();
    all.add(claim, [await work(2)]);
    assert.deepEqual(all.works(), new Set([recordKey(await work(2))]));
    assert.deepEqual(await all.originals(), new Set([recordKey(await work(1))]));
  });

  it("links a work to its original once, by the item with the smallest number", async () => {
    const links = await settle([
      [2, 1, 1000],
      [2, 1, 90],
    ]);
    assert.deepEqual(links, [{ work: await work(2), original: await work(1), item: "Q90" }]);
    const entries = links.flatMap(translationEntries);
    const answers = new Map(recordAnswers(entries).map((a) => [a.id, a]));
    const from = formatId({ kind: "work", bytes: await work(1) });
    const to = formatId({ kind: "work", bytes: await work(2) });
    assert.deepEqual(answers.get(to), {
      id: to,
      type: "work",
      translationOf: { id: from, item: "Q90", property: "P629" },
    });
    assert.deepEqual(answers.get(from), { id: from, type: "work", translations: [to] });
  });

  it("links nothing when claims or editions disagree", async () => {
    // Two originals: a collection.
    const two = await settle([
      [2, 1, 10],
      [2, 3, 11],
    ]);
    assert.deepEqual(two, []);
    // An edition in the original's language, or none with a known language.
    assert.deepEqual(await settle([[2, 1, 10]], { 2: ["eng", "fre"] }), []);
    assert.deepEqual(await settle([[2, 1, 10]], { 2: [] }), []);
    // An original the catalog has no record of.
    assert.deepEqual(await settle([[2, 1, 10]], {}, 1), []);
    // The translation already sits in the original's work.
    assert.deepEqual(await settle([[1, 1, 10]]), []);
  });

  it("follows a chain to the first text and leaves circles alone", async () => {
    const chain = await settle([
      [3, 2, 10],
      [2, 1, 11],
    ]);
    assert.deepEqual(
      new Map(chain.map((l) => [recordKey(l.work), recordKey(l.original)])),
      new Map([
        [recordKey(await work(3)), recordKey(await work(1))],
        [recordKey(await work(2)), recordKey(await work(1))],
      ]),
    );
    const circle = await settle([
      [1, 2, 10],
      [2, 1, 11],
      [3, 1, 12],
    ]);
    assert.deepEqual(circle, []);
  });

  it("takes no work as an original that may be a translation itself", async () => {
    const circle = [
      [1, 2, 10],
      [2, 1, 11],
    ] as const;
    // Each way the second work's own claim can fail.
    assert.deepEqual(await settle(circle, { 2: [] }), []);
    assert.deepEqual(await settle(circle, { 2: ["fre"] }), []);
    const torn = await settle([
      [3, 2, 10],
      [2, 1, 11],
      [2, 4, 12],
    ]);
    assert.deepEqual(torn, []);
    // A work refused only for the far end of its chain leads nowhere either.
    const far = await settle(
      [
        [1, 2, 10, "eng"],
        [2, 3, 11, "fre"],
        [3, 4, 12, "eng"],
      ],
      { 1: ["ger"], 2: ["eng"], 3: ["fre"] },
    );
    assert.deepEqual(far, [{ work: await work(3), original: await work(4), item: "Q12" }]);
    // Claims about an original's own editions leave it an original.
    const held = await settle([
      [2, 1, 10],
      [1, 1, 11],
    ]);
    assert.deepEqual(held, [{ work: await work(2), original: await work(1), item: "Q10" }]);
  });
});
