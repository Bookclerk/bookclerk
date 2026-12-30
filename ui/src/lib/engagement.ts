/**
 * Names for the campaigns and runs of the engagement report.
 *
 * @module
 */

/** What each campaign the library runs is called. */
const CAMPAIGNS: ReadonlyMap<string, string> = new Map([
  ["follow_new_title", "New from a follow"],
  ["new_books", "New in the library"],
  ["discover", "Discover shelves"],
]);

/**
 * What a campaign is called on the page.
 *
 * @param campaign - The campaign's id.
 * @param surface - Where it was shown.
 * @returns Its name; the id for one this app does not know.
 */
export function campaignName(campaign: string, surface: "email" | "discover"): string {
  const name = CAMPAIGNS.get(campaign) ?? campaign;
  return surface === "email" ? `${name}, by email` : name;
}

/**
 * The week a run covers, in words.
 *
 * @param run - The run's id, an ISO week such as `2026-w52`.
 * @param locale - The locale to write the date in; the browser's when left
 *   out.
 * @returns `Week of December 21, 2026`, or the id when it is no ISO week.
 */
export function runWeek(run: string, locale?: string): string {
  const match = /^(\d{4})-w(\d{2})$/.exec(run);
  const year = Number(match?.[1]);
  const week = Number(match?.[2]);
  if (!match || week < 1 || week > 53) return run;
  // January 4 is always in week 1; weeks start on Monday.
  const fourth = new Date(Date.UTC(year, 0, 4));
  const monday = fourth.getUTCDate() - ((fourth.getUTCDay() + 6) % 7) + (week - 1) * 7;
  const start = new Date(Date.UTC(year, 0, monday));
  const date = start.toLocaleDateString(locale, { dateStyle: "long", timeZone: "UTC" });
  return `Week of ${date}`;
}
