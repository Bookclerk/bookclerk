import type { PersonAbout, PersonCredit } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";

/** One part of the credit line under a biography. */
export interface CreditPart {
  /** What the credit is for, such as `Biography and picture`. */
  what: string;
  /** Who it is from, such as `Audible`. */
  from: string;
  /** The page it is from, when there is one to open. */
  url?: string;
  /** The person credited besides the source, such as a photographer. */
  by?: string;
  /** The licence's short name, such as `CC BY-SA 4.0`. */
  licence?: string;
  /** The licence's own text, for a Creative Commons licence. */
  licenceUrl?: string;
}

/**
 * A licence's name as people write it, with the page of its text.
 *
 * @param licence - The licence as the source gave it, such as `CC-BY-SA-4.0`
 *   or `Public domain`.
 * @returns The name, and the address of a Creative Commons licence's text.
 */
export function licenceLabel(licence: string): { name: string; url?: string } {
  const cc = /^CC[ -](BY(?:-NC)?(?:-SA|-ND)?)[ -](\d\.\d)$/i.exec(licence.trim());
  if (cc) {
    const [, terms = "", version = ""] = cc;
    return {
      name: `CC ${terms.toUpperCase()} ${version}`,
      url: `https://creativecommons.org/licenses/${terms.toLowerCase()}/${version}/`,
    };
  }
  if (/^CC0([ -]1\.0)?$/i.test(licence.trim())) {
    return { name: "CC0", url: "https://creativecommons.org/publicdomain/zero/1.0/" };
  }
  return { name: licence.trim() };
}

/**
 * The credit of one source.
 *
 * @param what - What came from it.
 * @param source - The source, as the page read it.
 * @returns The credit, ready to show.
 */
function part(what: string, source: PersonCredit): CreditPart {
  const licence = source.licence ? licenceLabel(source.licence) : null;
  return {
    what,
    from: source.name ?? storeLabel(source.provider),
    url: source.url,
    by: source.credit,
    licence: licence?.name,
    licenceUrl: licence?.url,
  };
}

/**
 * The credits a person's page owes: one for the biography and one for the
 * picture, or a single one when both are the same source's.
 *
 * @param about - The biography and picture shown.
 * @returns The credits in reading order; empty when nothing needs one.
 */
export function creditParts(about: PersonAbout): CreditPart[] {
  const biography = about.biography?.source;
  const picture = about.picture?.source;
  const parts: CreditPart[] = [];
  if (biography) parts.push(part("Biography", biography));
  if (picture) parts.push(part("Picture", picture));
  const [first, second] = parts;
  if (
    first &&
    second &&
    biography?.provider === picture?.provider &&
    first.from === second.from &&
    first.licence === second.licence &&
    !second.by
  ) {
    return [{ ...first, what: "Biography and picture", url: first.url ?? second.url }];
  }
  return parts;
}

/**
 * The letters that stand in for a missing picture.
 *
 * @param name - The person's name.
 * @returns The first letters of the first and last word, such as `HW`.
 */
export function initials(name: string): string {
  const words = name.split(/\s+/).filter((word) => /^\p{L}/u.test(word));
  const letter = (word?: string) => (word ? ([...word][0] ?? "").toLocaleUpperCase() : "");
  return letter(words[0]) + (words.length > 1 ? letter(words[words.length - 1]) : "");
}
