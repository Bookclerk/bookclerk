// Daily totals of the demo's visitors by country and by browser language,
// kept in D1 (`visitor_totals`) to decide which languages to translate first.
//
// Only totals are stored: each admitted session adds one to that UTC day's
// row for its country and one to the row for its first language. The two
// are counted apart, so no row pairs them, and nothing links a row to a
// session, an address, a cookie or a run. A language is reduced to a short
// known code first, so an unusual `Accept-Language` can neither single its
// sender out nor put text of their choosing in the table. Counting never
// delays or fails a visitor's start.

import { utcDay } from "./limits.ts";

/** Days the totals are kept, as long as the dashboard's run figures. */
export const TOTALS_DAYS = 400;

/** The country counted when Cloudflare names none: its own code for unknown. */
export const UNKNOWN_COUNTRY = "XX";

/** The language counted when the browser names none we know (ISO 639 "undetermined"). */
export const UNKNOWN_LANGUAGE = "und";

/**
 * The language a visitor is counted under: their first preference, reduced
 * to what a translation would be made for.
 *
 * That is the language code alone (`de-AT` counts as `de`), except where
 * regions read different translations: Chinese counts by script (`zh-Hans`
 * or `zh-Hant`) and Portuguese as `pt-BR` or `pt-PT` (every region but
 * Brazil). A tag without either counts as its likeliest form.
 *
 * @param languages - Tags from `acceptedLanguages`, most preferred first.
 * @returns The code; {@link UNKNOWN_LANGUAGE} without a tag, or when the
 *   first tag's language is not one the runtime has a name for.
 */
export function countedLanguage(languages: readonly string[]): string {
  const first = languages[0];
  if (first === undefined) return UNKNOWN_LANGUAGE;
  try {
    // maximize() would guess a language for `und` (`und-BR` becomes
    // Portuguese). Read from the tag, because runtimes differ on what
    // Intl.Locale calls the language of an undetermined one.
    if (first.split("-", 1)[0] === UNKNOWN_LANGUAGE) return UNKNOWN_LANGUAGE;
    const { language, script, region } = new Intl.Locale(first).maximize();
    if (language === "zh") return script === "Hant" ? "zh-Hant" : "zh-Hans";
    if (language === "pt") return region === "BR" ? "pt-BR" : "pt-PT";
    const names = new Intl.DisplayNames(["en"], { type: "language", fallback: "none" });
    return /^[a-z]{2,3}$/.test(language) && names.of(language) !== undefined
      ? language
      : UNKNOWN_LANGUAGE;
  } catch {
    // Well-formed for HTTP, but not a language tag.
    return UNKNOWN_LANGUAGE;
  }
}

/**
 * Adds one started demo to its day's totals.
 *
 * @param db - Database.
 * @param v - The country from `requestCountry`, the tags from
 *   `acceptedLanguages` and the start in Unix seconds.
 * @returns Resolves when counted, or when it failed (logged without the
 *   values); never rejects.
 */
export async function countVisitor(
  db: D1Database,
  v: { country: string | null; languages: readonly string[]; now: number },
): Promise<void> {
  try {
    const day = utcDay(v.now);
    const add = db.prepare(
      `INSERT INTO visitor_totals (day, kind, value, count) VALUES (?, ?, ?, 1)
       ON CONFLICT (day, kind, value) DO UPDATE SET count = count + 1`,
    );
    await db.batch([
      add.bind(day, "country", v.country ?? UNKNOWN_COUNTRY),
      add.bind(day, "language", countedLanguage(v.languages)),
    ]);
  } catch (err) {
    console.error(`demo visitor not counted: ${err instanceof Error ? err.name : "error"}`);
  }
}

/**
 * Deletes totals older than {@link TOTALS_DAYS} days.
 *
 * @param db - Database.
 * @param now - Current Unix seconds.
 */
export async function pruneTotals(db: D1Database, now: number): Promise<void> {
  await db
    .prepare("DELETE FROM visitor_totals WHERE day < ?")
    .bind(utcDay(now - TOTALS_DAYS * 86400))
    .run();
}
