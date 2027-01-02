/** Public catalog reads made in each round. */
export const PUBLIC_CASES = [
  "title",
  "author",
  "series",
  "theme",
  "recommend",
  "autocomplete",
  "isbn",
  "asin",
  "asin-known",
  "explicit",
  "field-author",
  "field-series",
  "exclude",
] as const;

/** Fixed public podcast checks, enabled for the upgraded catalog binding. */
export const PODCAST_CASES = [
  "podcast-search",
  "episode-search",
  "podcast-show",
  "feed-show",
  "podcast-episode",
] as const;

/** Single-run theme checks, synthetic private cases, identifier controls and failures. */
export const CONTROLS = [
  "book",
  "series-book",
  "series-name",
  "cult",
  "opera",
  "martian",
  "related",
  "snarky",
  "funny",
  "linked",
  "offline",
  "pending",
  "private-field",
  "library-timeout",
  "library",
  "routing-error",
  "routing-timeout",
  "limit-timeout",
  "catalog-error",
  "timeout",
  "suggest-timeout",
  "asin-control",
  "isbn-control",
  "unsigned",
] as const;

/** The only requests accepted by a remote replay. */
export const CASES = [...PUBLIC_CASES, ...PODCAST_CASES, ...CONTROLS] as const;

/** One fixed synthetic interaction. */
export type ReplayCase = (typeof CASES)[number];

/** Only single-run fixtures with a fixed, public book selection may report enrichment counts. */
export function shelfProbe(name: ReplayCase): boolean {
  return [
    "series-book",
    "series-name",
    "related",
    "cult",
    "opera",
    "martian",
    "snarky",
    "funny",
  ].includes(name);
}

/** Numeric observations returned to the runner, never responses or identities. */
export interface Observation {
  /** Whether the expected route, privacy checks and rendered answer matched. */
  readonly ok: boolean;
  /** Whether the global identifier resulted in a well-formed empty lookup. */
  readonly miss: boolean;
  /** How the command handled an explicit not_loaded ranked response, if any. */
  readonly unloaded: "none" | "titles" | "unavailable" | "unexpected";
  /** Whether a forbidden service call was attempted. */
  readonly blocked: boolean;
  /** Whether ranked search actually used a semantic vector. */
  readonly meaning: boolean;
  /** Number of attempted catalog calls. */
  readonly calls: number;
  /** Completed read timings in order, only for the fixed shelf probes. */
  readonly steps?: readonly number[];
  /** Unique public works returned in the detail batch, absent when the call never completed. */
  readonly details?: number;
  /** Those works with a recognized cover, before ranking the five displayed cards. */
  readonly covers?: number;
  /** Actionable cards passing cover, format and summary checks in a verified menu. */
  readonly complete?: number;
  /** Verified cards with text evidence for the requested setting. */
  readonly relevant?: number;
  /** Time awaiting the catalog service, milliseconds. */
  readonly catalogMs: number;
  /** Time to produce the initial reply in the preview isolate. */
  readonly ackMs: number;
  /** End-to-end time in that isolate, including deferred work. */
  readonly totalMs: number;
}
