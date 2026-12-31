// Which page views count as a visit, and what is sent to be counted.
//
// tools/site, tools/link and tools/diagnostics-collector each hold this
// file, word for word (arrivals.test.ts in the collector compares them).
//
// A visit is a browser opening a page of this site from outside it: from
// another site, a bookmark or the address bar. Following a link within the
// site is not another visit. That is read from the request alone, from the
// Fetch Metadata headers every current browser sends, so no cookie or
// identifier is needed. Somebody who comes back later the same day counts
// again.
//
// The diagnostics Worker keeps only daily totals by country and by language
// (tools/diagnostics-collector/visits.ts). It is sent those two and the
// site's name, never the address, page, referrer or browser.

/** What is sent for one visit. */
export type VisitReport = {
  /** The site: one of the collector's `VISIT_DAILY_LIMITS`. */
  site: string;
  /** Cloudflare's country code for the request, or null. */
  country: string | null;
  /** The first tag of `Accept-Language` as sent, or null. */
  language: string | null;
};

/** Counts one visit: the collector over a service binding, or a stand-in in tests. */
export type CountVisit = (visit: VisitReport) => Promise<unknown>;

/** User agents of crawlers, link previews and automated browsers. */
const AUTOMATED_RE = /bot|crawl|spider|slurp|preview|headless|lighthouse/i;

/** Longest language tag sent. */
const MAX_TAG_CHARS = 35;

/**
 * Tells whether a request is a visit.
 *
 * @param request - The request.
 * @param response - Its answer.
 * @returns True for a browser's own page load that arrived from outside
 *   the site and got a page (or was told its copy is current); false for a
 *   link followed within the site, a prefetch, a crawler and anything that
 *   sends no Fetch Metadata.
 */
export function isArrival(request: Request, response: Response): boolean {
  if (request.method !== "GET") return false;
  const type = response.headers.get("Content-Type") ?? "";
  if (response.status !== 304 && !(response.status === 200 && type.startsWith("text/html")))
    return false;
  const { headers } = request;
  if (headers.get("Sec-Fetch-Mode") !== "navigate") return false;
  if (headers.get("Sec-Fetch-Dest") !== "document") return false;
  const from = headers.get("Sec-Fetch-Site");
  if (from !== "none" && from !== "same-site" && from !== "cross-site") return false;
  if (headers.has("Sec-Purpose")) return false;
  return !AUTOMATED_RE.test(headers.get("User-Agent") ?? "");
}

/**
 * What is sent for a visit.
 *
 * @param site - The site's name.
 * @param request - The request, with Cloudflare's `cf` properties.
 * @returns The report. The collector checks both values.
 */
export function visitReport(site: string, request: Request): VisitReport {
  const country = (request as { cf?: { country?: unknown } }).cf?.country;
  const first = request.headers.get("Accept-Language")?.split(",", 1)[0]?.split(";", 1)[0]?.trim();
  return {
    site,
    country: typeof country === "string" ? country : null,
    language: first ? first.slice(0, MAX_TAG_CHARS) : null,
  };
}

/**
 * Counts a request if it is a visit. Run it after the response
 * (`ctx.waitUntil`), so counting never delays a page.
 *
 * @param site - The site's name.
 * @param request - The request.
 * @param response - Its answer; the body is not read.
 * @param count - Where to count it; nothing is counted without one.
 * @returns Resolves when counted, skipped or failed (logged without the
 *   visit); never rejects.
 */
export async function countArrival(
  site: string,
  request: Request,
  response: Response,
  count: CountVisit | undefined,
): Promise<void> {
  try {
    if (count && isArrival(request, response)) await count(visitReport(site, request));
  } catch (err) {
    console.error(`visit not counted: ${err instanceof Error ? err.name : "error"}`);
  }
}
