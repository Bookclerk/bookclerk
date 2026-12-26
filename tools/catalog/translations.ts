// Which works of the catalog are translations of which
// (docs/adr/global-catalog.md#translations).
//
// Open Library often files a translation as a work of its own. Wikidata
// says of many editions which work they are an edition or translation of
// (P629), so an edition in another language ties its Open Library work to
// the original's. A link is made only when nothing speaks against it; a
// title never makes one. Sans-IO: entities and lookups in, links out.

import { comparedLanguage, languageCode } from "./languages.ts";
import { openLibraryWorkId } from "./ids.ts";
import type { NameEntry } from "./name-runs.ts";
import { LINK_NAME, RECORD_KINDS, recordKey, type TranslationData } from "./records.ts";
import type { WikidataEntity } from "./wikidata-dump.ts";

/**
 * Wikidata's classes for an edition or a translation of one text: version,
 * edition or translation; book edition; audiobook edition; edition of a
 * translation; first edition; reprint; translation. An item of any other
 * class (an omnibus, a volume, a guide) may hold more or less than the
 * original, so it makes no link.
 */
const EDITION_CLASSES: ReadonlySet<string> = new Set([
  "Q3331189",
  "Q57933693",
  "Q122731938",
  "Q21112633",
  "Q10898227",
  "Q1962297",
  "Q7553",
]);

/** What one Wikidata item says about a translation. */
export interface TranslationClaim {
  /** The item. */
  readonly item: string;
  /** The item of the original. */
  readonly parent: string;
  /** The original's Open Library work id. */
  readonly original: string;
  /** Codes of the original's languages. */
  readonly originalLanguages: readonly string[];
  /** Codes of the item's own languages. */
  readonly languages: readonly string[];
}

/** One translated work and its original. */
export interface TranslationLink {
  /** The translated work's id bytes. */
  readonly work: Uint8Array;
  /** The original's id bytes. */
  readonly original: Uint8Array;
  /** The item that states it; of several, the one with the smallest number. */
  readonly item: string;
}

/**
 * The codes of an entity's languages.
 *
 * @param entity - A book.
 * @param linked - Entities of the second pass, by id, for the languages' names.
 * @returns The codes, or undefined when it has no language, one with no
 *   known code, or one that is no single language ("Multilingual").
 */
function languagesOf(
  entity: WikidataEntity,
  linked: ReadonlyMap<string, WikidataEntity>,
): string[] | undefined {
  const codes: string[] = [];
  for (const qid of entity.languages ?? []) {
    const code = languageCode(linked.get(qid)?.label ?? "");
    const compared = code === undefined ? undefined : comparedLanguage(code);
    if (compared === undefined) return undefined;
    codes.push(compared);
  }
  return codes.length === 0 ? undefined : codes;
}

/**
 * What an item says about a translation.
 *
 * @param entity - A book item.
 * @param linked - Entities of the second pass, by id.
 * @returns The claim, or undefined unless the item is only an edition or
 *   translation (EDITION_CLASSES) of one work, that work has exactly one
 *   Open Library work id, and the two share no language.
 */
export function translationClaim(
  entity: WikidataEntity,
  linked: ReadonlyMap<string, WikidataEntity>,
): TranslationClaim | undefined {
  if (entity.editionOf === undefined || entity.instanceOf.length === 0) return undefined;
  if (!entity.instanceOf.every((c) => EDITION_CLASSES.has(c))) return undefined;
  const parent = linked.get(entity.editionOf);
  if (parent === undefined) return undefined;
  const works = parent.identifiers.filter((i) => i.scheme === "olid" && i.value.endsWith("W"));
  const [original] = works;
  if (original === undefined || works.length !== 1) return undefined;
  const from = languagesOf(parent, linked);
  const to = languagesOf(entity, linked);
  if (from === undefined || to === undefined || to.some((c) => from.includes(c))) return undefined;
  return {
    item: entity.qid,
    parent: parent.qid,
    original: original.value,
    originalLanguages: from,
    languages: to,
  };
}

/** What an item says of an original when it makes no claim. */
export interface TranslationDoubt {
  /** The item of the original; absent when it names several. */
  readonly parent?: string;
  /** The original's Open Library work ids. */
  readonly originals: readonly string[];
}

/**
 * What an item that makes no claim still leaves open: that it is a
 * translation of another work.
 *
 * @param entity - A book item without a translationClaim.
 * @param linked - Entities of the second pass, by id.
 * @returns The work it names, no work in particular when it names several,
 *   or undefined when it names none or shares a
 *   known language with it, and so is no translation.
 */
export function translationDoubt(
  entity: WikidataEntity,
  linked: ReadonlyMap<string, WikidataEntity>,
): TranslationDoubt | undefined {
  if (entity.editionOfSeveral === true) return { originals: [] };
  if (entity.editionOf === undefined) return undefined;
  const parent = linked.get(entity.editionOf);
  const from = parent === undefined ? undefined : languagesOf(parent, linked);
  const to = languagesOf(entity, linked);
  if (from !== undefined && to?.some((c) => from.includes(c)) === true) return undefined;
  const works = (parent?.identifiers ?? []).filter(
    (i) => i.scheme === "olid" && i.value.endsWith("W"),
  );
  return { parent: entity.editionOf, originals: works.map((i) => i.value) };
}

/**
 * The languages of one edition.
 *
 * @param recorded - The codes its record holds.
 * @param stated - Codes another source states of it.
 * @returns The record's codes that name a language, with those stated when
 *   some code names none or there is none; undefined when that takes stated
 *   codes and none are, since a language of it is then unknown.
 */
export function editionLanguages(
  recorded: readonly string[],
  stated?: ReadonlySet<string>,
): ReadonlySet<string> | undefined {
  const compared = recorded.map(comparedLanguage);
  const known = new Set(compared.filter((code) => code !== undefined));
  if (known.size > 0 && !compared.includes(undefined)) return known;
  return stated === undefined ? undefined : new Set([...known, ...stated]);
}

/** A work's claimed original, before chains are followed. */
interface Step extends TranslationLink {
  /** Codes of the original's languages. */
  readonly from: ReadonlySet<string>;
}

/** Collects claims, then settles which works they link. */
export class Translations {
  /** Claims by the translated work's record key. */
  private readonly claims = new Map<string, { work: Uint8Array; claims: TranslationClaim[] }>();

  /** Doubts about works, by record key. */
  private readonly doubts = new Map<string, TranslationDoubt[]>();

  /** Languages the claims' items state of editions, by the edition's record key. */
  readonly stated = new Map<string, Set<string>>();

  /**
   * Notes an item's claim about each work it is an edition of.
   *
   * @param claim - The claim.
   * @param works - Those works' ids.
   * @param editions - Record keys of the editions the item is.
   */
  add(claim: TranslationClaim, works: Iterable<Uint8Array>, editions: Iterable<string> = []): void {
    for (const edition of editions) {
      const codes = this.stated.get(edition) ?? new Set();
      for (const code of claim.languages) codes.add(code);
      this.stated.set(edition, codes);
    }
    for (const work of works) {
      const held = this.claims.get(recordKey(work));
      if (held === undefined) this.claims.set(recordKey(work), { work, claims: [claim] });
      else held.claims.push(claim);
    }
  }

  /**
   * Notes what an item leaves open about each work it is an edition of.
   *
   * @param doubt - The doubt.
   * @param works - Those works' ids.
   */
  doubt(doubt: TranslationDoubt, works: Iterable<Uint8Array>): void {
    for (const work of works) {
      const held = this.doubts.get(recordKey(work));
      if (held === undefined) this.doubts.set(recordKey(work), [doubt]);
      else held.push(doubt);
    }
  }

  /**
   * Finds the works some doubt ties to another original than their claims do.
   *
   * @returns Their record keys.
   */
  private async doubted(): Promise<Set<string>> {
    const out = new Set<string>();
    for (const [key, doubts] of this.doubts) {
      const claimed = new Set(this.claims.get(key)?.claims.map((c) => c.parent));
      for (const { parent, originals } of doubts) {
        if (parent !== undefined && claimed.has(parent)) continue;
        const own = await Promise.all(originals.map((olid) => openLibraryWorkId(olid)));
        // Only an item whose original is this work and no other says nothing new.
        if (own.length === 0 || own.some(({ bytes }) => recordKey(bytes) !== key)) out.add(key);
      }
    }
    return out;
  }

  /** Record keys of every work some claim is about. */
  works(): Set<string> {
    return new Set(this.claims.keys());
  }

  /** Record keys of every work some claim names as an original. */
  async originals(): Promise<Set<string>> {
    const out = new Set<string>();
    for (const { claims } of this.claims.values())
      for (const { original } of claims)
        out.add(recordKey((await openLibraryWorkId(original)).bytes));
    return out;
  }

  /**
   * The links nothing speaks against. A work that claims tie to two
   * originals (a collection), that is its own original, or that also has an
   * edition in the original's language (a second copy of the original, or a
   * mix) gets none, nor does one with an edition of unknown language or
   * whose original the catalog has no record of.
   *
   * An original is never a translation itself: a translation made from a
   * translation is linked to the first text. Works whose claims run in a
   * circle get no link, nor do those that lead to a work some claim calls
   * a translation but that gets no link itself, for any of these reasons.
   *
   * @param languages - Codes of a work's editions' languages, by record key;
   *   undefined when some edition's is unknown.
   * @param has - Whether the catalog has a work's record, by record key.
   * @returns The links, in the order of their works' keys.
   */
  async links(
    languages: (work: string) => ReadonlySet<string> | undefined,
    has: (work: string) => boolean,
  ): Promise<TranslationLink[]> {
    const steps = new Map<string, Step>();
    // Works some item calls a translation, but not surely enough to link:
    // none may stand as an original either.
    const doubtful = await this.doubted();
    for (const [key, { work, claims }] of this.claims) {
      if (doubtful.has(key)) continue;
      const originals = new Map<string, Uint8Array>();
      for (const claim of claims) {
        const { bytes } = await openLibraryWorkId(claim.original);
        originals.set(recordKey(bytes), bytes);
      }
      const [[at, original] = [key, work]] = originals;
      // Claims only about its own editions: the work is an original.
      if (originals.size === 1 && at === key) continue;
      const from = new Set(claims.flatMap((c) => c.originalLanguages));
      if (originals.size > 1 || !foreign(languages(key), from)) {
        doubtful.add(key);
        continue;
      }
      const item = claims
        .map((c) => c.item)
        .reduce((a, b) => (Number(b.slice(1)) < Number(a.slice(1)) ? b : a));
      steps.set(key, { work, original, item, from });
    }
    // The first text of each work and its languages; undefined for a work
    // that gets no link, which then leads nowhere for the works behind it.
    const ends = new Map<string, Pick<Step, "original" | "from"> | undefined>();
    const endOf = (key: string, step: Step): Pick<Step, "original" | "from"> | undefined => {
      if (ends.has(key)) return ends.get(key);
      // Holds while the works ahead are settled, so a circle ends here.
      ends.set(key, undefined);
      const at = recordKey(step.original);
      if (doubtful.has(at)) return undefined;
      const next = steps.get(at);
      const end = next === undefined ? step : endOf(at, next);
      if (end === undefined || !has(recordKey(end.original)) || !foreign(languages(key), end.from))
        return undefined;
      ends.set(key, end);
      return end;
    };
    const out: TranslationLink[] = [];
    for (const [key, step] of [...steps].sort(([a], [b]) => (a < b ? -1 : 1))) {
      const end = endOf(key, step);
      if (end !== undefined) out.push({ work: step.work, original: end.original, item: step.item });
    }
    return out;
  }
}

/**
 * Whether a work's editions are all in other languages than a text's.
 *
 * @param spoken - Codes of the editions' languages, when known.
 * @param from - Codes of the text's languages.
 * @returns False too when no edition's language is known.
 */
function foreign(spoken: ReadonlySet<string> | undefined, from: ReadonlySet<string>): boolean {
  return spoken !== undefined && spoken.size > 0 && [...from].every((code) => !spoken.has(code));
}

/**
 * The record entries of one link: one on each work.
 *
 * @param link - The link.
 * @returns The translated work's entry and the original's.
 */
export function translationEntries({ work, original, item }: TranslationLink): NameEntry[] {
  const data: TranslationData = { item, property: "P629" };
  return [
    {
      key: recordKey(work),
      name: JSON.stringify(data),
      kind: RECORD_KINDS.workTranslationOf,
      cid: original,
    },
    {
      key: recordKey(original),
      name: LINK_NAME,
      kind: RECORD_KINDS.workTranslation,
      cid: work,
    },
  ];
}
