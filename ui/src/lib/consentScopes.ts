/**
 * What an Administrator may tick on the list of consent scopes, and what
 * their choice means: which events a plugin receives and sends, and whether
 * it learns who they are about.
 */

import type { ConsentScope } from "@/lib/api";

/** What the stored grant says about scopes; absent before the first approval. */
export interface EarlierScopes {
  /** Scopes the grant approves. */
  scopes?: readonly string[];
  /** Scopes an Administrator turned down. */
  refusedScopes?: readonly string[];
}

/**
 * The scopes ticked when the form opens: everything the plugin asks for,
 * except the optional ones turned down before.
 *
 * @param rows - The requested scopes.
 * @param earlier - The stored grant, when there is one.
 * @returns Scope names to tick.
 */
export function seedScopes(rows: readonly ConsentScope[], earlier?: EarlierScopes): string[] {
  const refused = new Set(earlier?.refusedScopes ?? []);
  const kept = rows.filter((row) => row.required || !refused.has(row.scope));
  const names = new Set(kept.map((row) => row.scope));
  return kept
    .filter((row) => row.extends === undefined || names.has(row.extends))
    .map((row) => row.scope);
}

/**
 * Whether a scope's tick cannot be taken away: the plugin needs it, and it
 * does not have it yet, so the way to turn it down is not to accept.
 *
 * @param row - The requested scope.
 * @param earlier - The stored grant, when there is one.
 * @returns True when the row is ticked and locked.
 */
export function scopeLocked(row: ConsentScope, earlier?: EarlierScopes): boolean {
  return row.required && !(earlier?.scopes ?? []).includes(row.scope);
}

/**
 * Ticks or unticks one scope. Who an event is about means nothing without
 * the event, so unticking a scope unticks what extends it, and ticking one
 * that extends another ticks both.
 *
 * @param rows - The requested scopes.
 * @param selected - Scope names ticked now.
 * @param scope - The scope that was clicked.
 * @param on - Whether it is now ticked.
 * @returns The new ticked names, in the order of `rows`.
 */
export function toggleScope(
  rows: readonly ConsentScope[],
  selected: readonly string[],
  scope: string,
  on: boolean,
): string[] {
  const next = new Set(selected);
  if (on) {
    next.add(scope);
    const base = rows.find((row) => row.scope === scope)?.extends;
    if (base !== undefined) next.add(base);
  } else {
    next.delete(scope);
    for (const row of rows) if (row.extends === scope) next.delete(row.scope);
  }
  return rows.filter((row) => next.has(row.scope)).map((row) => row.scope);
}

/**
 * The scopes the plugin cannot run without that are not ticked. Accepting
 * the form then turns the plugin off.
 *
 * @param rows - The requested scopes.
 * @param selected - Scope names ticked now.
 * @returns Those rows.
 */
export function missingRequired(
  rows: readonly ConsentScope[],
  selected: readonly string[],
): ConsentScope[] {
  return rows.filter((row) => row.required && !selected.includes(row.scope));
}

/** Short names of the host's areas, for the one-line summary. */
const AREA_NAMES: Readonly<Record<string, string>> = {
  "library.books": "book details",
  "library.downloads": "downloads",
  "library.holdings": "who holds which book",
  "library.fingerprints": "audio fingerprints",
  "library.listings": "store listings",
  "library.vectors": "what recordings say, as numbers",
  "activity.wishlist": "the wishlist",
  "activity.follows": "follows",
  "activity.progress": "reading progress",
  "activity.ratings": "ratings",
  "activity.reviews": "reviews",
};

/**
 * The short name of what a scope that names nobody is about.
 *
 * @param scope - The scope's name.
 * @returns The area in words, or the plugin event's type.
 */
function areaName(scope: string): string {
  const area = scope.replace(/:(?:read|write)$/, "").replace(/@.*$/, "");
  return AREA_NAMES[area] ?? area.replace(/^plugins\./, "");
}

/**
 * Joins names as prose: "a", "a and b" or "a, b and c".
 *
 * @param items - The names; repeats are dropped.
 * @returns The list, empty for none.
 */
function listed(items: readonly string[]): string {
  const unique = [...new Set(items)];
  if (unique.length < 2) return unique.join("");
  return `${unique.slice(0, -1).join(", ")} and ${unique[unique.length - 1]}`;
}

/**
 * One line that says what the ticked scopes allow, such as "Learns about
 * downloads and reading progress, and who it was. Sends price_dropped".
 *
 * @param rows - The requested scopes.
 * @param selected - Scope names ticked now.
 * @returns The summary, or a line saying nothing is allowed.
 */
export function consentScopesSummary(
  rows: readonly ConsentScope[],
  selected: readonly string[],
): string {
  const ticked = rows.filter((row) => selected.includes(row.scope));
  const events = ticked.filter((row) => row.extends === undefined);
  const reads = events.filter((row) => row.scope.endsWith(":read"));
  const writes = events.filter((row) => row.scope.endsWith(":write"));
  const parts: string[] = [];
  if (reads.length > 0) {
    const who = ticked.some((row) => row.extends !== undefined) ? ", and who it was" : "";
    parts.push(`Learns about ${listed(reads.map((row) => areaName(row.scope)))}${who}`);
  }
  if (writes.length > 0) {
    parts.push(`Sends ${listed(writes.map((row) => areaName(row.scope)))} to other plugins`);
  }
  return parts.length > 0 ? parts.join(". ") : "Learns and sends nothing";
}
