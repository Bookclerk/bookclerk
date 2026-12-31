/**
 * Daily totals of visits to Bookclerk's sites, by country and by browser
 * language, kept to decide which languages to translate first.
 *
 * The other Workers call {@link DemoRuns.visit} (demo-runs.ts) over their
 * service binding, a private Worker-to-Worker link with no public route;
 * the collector counts its own report lookup page directly. A visit is a
 * browser arriving from outside the site (arrivals.ts), or a demo started.
 *
 * Only totals are stored. Each visit adds one to that UTC day's row for its
 * site and country and one to the row for its site and language. The two are
 * counted apart, so no row pairs them, and nothing links a row to an
 * address, a cookie, a page or a time of day. A language is reduced to a
 * short known code first, so an unusual `Accept-Language` can neither
 * single its sender out nor put text of their choosing in the table.
 *
 * {@link parseVisit} is sans-IO and fuzzed in `visits.fuzz.test.ts`: the
 * country and language come from visitors' requests.
 */

import { all } from "./dashboard/db.ts";
import { isObject } from "./json.ts";

/**
 * Most visits counted per site and UTC day. Each costs two D1 row writes;
 * docs/server/diagnostics.md budgets them. Later visits that day are not
 * counted, so a flood can neither use up the database's daily writes nor
 * stop another site's counting.
 */
export const VISIT_DAILY_LIMITS = {
  website: 2000,
  demo: 500,
  "sign-in": 500,
  reports: 250,
} as const;

/** A site whose visits are counted. */
export type VisitSite = keyof typeof VISIT_DAILY_LIMITS;

/** Every counted site, in the order the dashboard lists them. */
export const VISIT_SITES = Object.keys(VISIT_DAILY_LIMITS) as readonly VisitSite[];

/** How long the totals are kept, in days, like the demo's run figures. */
export const VISIT_RETENTION_DAYS = 400;

/** The country counted when Cloudflare names none: its own code for unknown. */
export const UNKNOWN_COUNTRY = "XX";

/** The language counted when the browser names none we know (ISO 639 "undetermined"). */
export const UNKNOWN_LANGUAGE = "und";

/** A visit reduced to what is counted. */
export type Visit = {
  /** The site. */
  site: VisitSite;
  /** Two-character country code: `XX` for unknown, `T1` for Tor. */
  country: string;
  /** A code from {@link countedLanguage}. */
  language: string;
};

/** A country as Cloudflare writes it: ISO 3166-1 alpha-2, `XX` or `T1`. */
const COUNTRY_RE = /^[A-Z][A-Z0-9]$/;

/** Longest language tag read. */
const MAX_TAG_CHARS = 35;

/**
 * The language a visit is counted under: its first preference, reduced to
 * what a translation would be made for.
 *
 * That is the language code alone (`de-AT` counts as `de`), except where
 * regions read different translations: Chinese counts by script (`zh-Hans`
 * or `zh-Hant`) and Portuguese as `pt-BR` or `pt-PT` (every region but
 * Brazil). A tag without either counts as its likeliest form.
 *
 * @param tag - The visitor's first language tag, untrusted, or anything else.
 * @returns The code; {@link UNKNOWN_LANGUAGE} without a tag, or when its
 *   language is not one the runtime has a name for.
 */
export function countedLanguage(tag: unknown): string {
  if (typeof tag !== "string" || tag.length > MAX_TAG_CHARS) return UNKNOWN_LANGUAGE;
  try {
    // maximize() would guess a language for `und` (`und-BR` becomes
    // Portuguese). Read from the tag, because runtimes differ on what
    // Intl.Locale calls the language of an undetermined one.
    if (tag.split("-", 1)[0]?.toLowerCase() === UNKNOWN_LANGUAGE) return UNKNOWN_LANGUAGE;
    const { language, script, region } = new Intl.Locale(tag).maximize();
    if (language === "zh") return script === "Hant" ? "zh-Hant" : "zh-Hans";
    if (language === "pt") return region === "BR" ? "pt-BR" : "pt-PT";
    const names = new Intl.DisplayNames(["en"], { type: "language", fallback: "none" });
    return /^[a-z]{2,3}$/.test(language) && names.of(language) !== undefined
      ? language
      : UNKNOWN_LANGUAGE;
  } catch {
    return UNKNOWN_LANGUAGE;
  }
}

/** Whether `v` names a counted site. */
const isSite = (v: unknown): v is VisitSite =>
  typeof v === "string" && Object.hasOwn(VISIT_DAILY_LIMITS, v);

/**
 * Parses one visit another Worker sent.
 *
 * @param value - `{ site, country, language }`: the country from
 *   `request.cf` and the first `Accept-Language` tag, both as received.
 * @returns The visit, or null unless it is an object with exactly those keys
 *   and a known site. An unusable country or language counts as unknown.
 */
export function parseVisit(value: unknown): Visit | null {
  if (!isObject(value) || Object.keys(value).length !== 3) return null;
  if (!Object.hasOwn(value, "country") || !Object.hasOwn(value, "language")) return null;
  const { site, country, language } = value;
  if (!Object.hasOwn(value, "site") || !isSite(site)) return null;
  return {
    site,
    country: typeof country === "string" && COUNTRY_RE.test(country) ? country : UNKNOWN_COUNTRY,
    language: countedLanguage(language),
  };
}

/**
 * The UTC day of a time.
 *
 * @param nowMs - Unix ms.
 * @returns `YYYY-MM-DD`.
 */
const dayOf = (nowMs: number): string => new Date(nowMs).toISOString().slice(0, 10);

/**
 * Days whose limit a site reached, by site, so later visits that day skip the
 * database. Per isolate: another one finds out from its first refused write.
 */
const fullDays = new WeakMap<D1Database, Map<VisitSite, string>>();

/**
 * Adds one visit to its day's totals, unless its site reached its limit in
 * {@link VISIT_DAILY_LIMITS} today.
 *
 * @param db - Dashboard database.
 * @param v - The parsed visit.
 * @param nowMs - Current Unix ms.
 * @returns Whether it was counted.
 */
export async function recordVisit(db: D1Database, v: Visit, nowMs: number): Promise<boolean> {
  const day = dayOf(nowMs);
  const full = fullDays.get(db) ?? new Map<VisitSite, string>();
  if (full.get(v.site) === day) return false;
  // Both kinds of a day always add up to the same number of visits, and the
  // batch is one transaction, so either both rows grow or neither does.
  const add = db.prepare(
    `INSERT INTO visits (day, site, kind, value, count)
     SELECT ?1, ?2, ?3, ?4, 1
     WHERE (SELECT COALESCE(SUM(count), 0) FROM visits WHERE day = ?1 AND site = ?2 AND kind = ?3) < ?5
     ON CONFLICT (day, site, kind, value) DO UPDATE SET count = count + 1`,
  );
  const limit = VISIT_DAILY_LIMITS[v.site];
  const [counted] = await db.batch([
    add.bind(day, v.site, "country", v.country, limit),
    add.bind(day, v.site, "language", v.language, limit),
  ]);
  if ((counted?.meta.changes ?? 0) > 0) return true;
  full.set(v.site, day);
  fullDays.set(db, full);
  return false;
}

/**
 * Deletes totals older than {@link VISIT_RETENTION_DAYS} days.
 *
 * @param db - Dashboard database.
 * @param nowMs - Current Unix ms.
 */
export async function pruneVisits(db: D1Database, nowMs: number): Promise<void> {
  await db
    .prepare("DELETE FROM visits WHERE day < ?")
    .bind(dayOf(nowMs - VISIT_RETENTION_DAYS * 86_400_000))
    .run();
}

/** Visits counted per site. */
export type SiteCounts = Record<VisitSite, number>;

/** One country's or language's visits. */
export type VisitRow = {
  /** The code stored. */
  value: string;
  /** Its visits per site. */
  sites: SiteCounts;
  /** Its visits on all sites. */
  total: number;
};

/** What the Visitors page shows. */
export type VisitStats = {
  /** Visits by country, most first. */
  countries: VisitRow[];
  /** Visits by language, most first. */
  languages: VisitRow[];
  /** Visits per UTC day (`YYYY-MM-DD`) and site; days without any are absent. */
  days: Map<string, SiteCounts>;
};

/** No visits on any site. */
const noVisits = (): SiteCounts => ({ website: 0, demo: 0, "sign-in": 0, reports: 0 });

/**
 * Reads the totals of the last days.
 *
 * @param db - Dashboard database.
 * @param nowMs - Current Unix ms.
 * @param days - Days back, today included.
 * @returns The figures.
 */
export async function visitStats(db: D1Database, nowMs: number, days: number): Promise<VisitStats> {
  const since = dayOf(nowMs - (days - 1) * 86_400_000);
  const [byValue, byDay] = await Promise.all([
    all(
      db,
      "SELECT site, kind, value, SUM(count) AS n FROM visits WHERE day >= ? GROUP BY site, kind, value",
      since,
    ),
    all(
      db,
      "SELECT day, site, SUM(count) AS n FROM visits WHERE day >= ? AND kind = 'country' GROUP BY day, site",
      since,
    ),
  ]);
  const rows = { country: new Map<string, VisitRow>(), language: new Map<string, VisitRow>() };
  for (const r of byValue) {
    if (!isSite(r.site)) continue;
    const map = r.kind === "country" ? rows.country : rows.language;
    const value = String(r.value);
    const row = map.get(value) ?? { value, sites: noVisits(), total: 0 };
    row.sites[r.site] += Number(r.n);
    row.total += Number(r.n);
    map.set(value, row);
  }
  const perDay = new Map<string, SiteCounts>();
  for (const r of byDay) {
    if (!isSite(r.site)) continue;
    const day = String(r.day);
    const counts = perDay.get(day) ?? noVisits();
    counts[r.site] += Number(r.n);
    perDay.set(day, counts);
  }
  const ranked = (map: Map<string, VisitRow>): VisitRow[] =>
    [...map.values()].sort((a, b) => b.total - a.total || (a.value < b.value ? -1 : 1));
  return { countries: ranked(rows.country), languages: ranked(rows.language), days: perDay };
}
