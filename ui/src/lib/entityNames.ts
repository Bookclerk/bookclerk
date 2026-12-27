/**
 * Matching a name as a store prints it to the author, narrator or series
 * the library knows, whose name another store may have spelled.
 *
 * @module
 */
import type { EntityLink } from "@/lib/api";

/**
 * The words of a name, in lower case and without accents and punctuation.
 *
 * @param name - The name as shown.
 * @returns Its words; `J.R.R. Tolkien` is `j`, `r`, `r`, `tolkien`.
 */
function wordsOf(name: string): string[] {
  return name
    .normalize("NFKD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/['’]/g, "")
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean);
}

/**
 * The entity a printed name is: the one spelled the same but for case,
 * accents, spaces and punctuation, else the only one that also differs in
 * middle initials (`Philip K. Dick` and `Philip Dick`), which the library
 * keeps as one person.
 *
 * @param links - The names a book links.
 * @param name - The name as printed.
 * @returns The entity, or undefined when none is it.
 */
export function namedEntity(links: readonly EntityLink[], name: string): EntityLink | undefined {
  const whole = (text: string) => wordsOf(text).join("");
  const short = (text: string) =>
    wordsOf(text)
      .filter((word, i, all) => i === 0 || i === all.length - 1 || word.length > 1)
      .join("");
  const key = whole(name);
  if (!key) return undefined;
  const same = links.find((link) => whole(link.name) === key);
  if (same) return same;
  const near = links.filter((link) => short(link.name) === short(name));
  return near.length === 1 ? near[0] : undefined;
}
