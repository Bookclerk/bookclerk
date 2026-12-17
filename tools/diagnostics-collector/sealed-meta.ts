/**
 * What a workflow says about a sealed report, and what GitHub says about the
 * advisories a fuzz triage report backs (docs/adr/sealed-report-lifetimes.md).
 * Sans-IO, so the fuzz tests drive the same code the Worker runs.
 *
 * - `parseSealedMeta` reads the `X-Sealed-Meta` header of an upload: whether
 *   the report needs a maintainer, whether it retires the reports its job
 *   consumed, and the fuzz crash signatures it holds.
 * - `decodeAdvisoryPage` reads one page of
 *   `GET /repos/{owner}/{repo}/security-advisories`.
 * - `nextPageUrl` follows that listing's `Link` header.
 * - `trackRecords` decides, from those advisories, until when a triage
 *   report is kept.
 */

import { isRecordLike } from "./json.ts";

/** Longest `X-Sealed-Meta` header accepted, characters. */
export const MAX_META_CHARS = 8192;

/** Most crash signatures one report may name. */
export const MAX_SIGNATURES = 64;

/** A fuzz crash signature: 64 lowercase hex digits (fuzz-crash-triage.py). */
export const SIGNATURE = /^[0-9a-f]{64}$/;

/** A GitHub security advisory ID, as GitHub writes it. */
export const GHSA_ID = /^GHSA(?:-[23456789cfghjmpqrvwx]{4}){3}$/;

/** The body marker fuzz-crash-triage.py writes for each signature. */
const MARKER = /<!-- fuzz-crash-signature: ([0-9a-f]{64}) -->/g;

/** Longest advisory description searched for markers, characters. */
export const MAX_DESCRIPTION_CHARS = 65_536;

/** Advisory states the repository advisories API lists. */
export const ADVISORY_STATES = ["triage", "draft", "published", "closed"] as const;

/** One advisory state. */
export type AdvisoryState = (typeof ADVISORY_STATES)[number];

/** What an upload says about its report. */
export type SealedMeta = {
  /**
   * True when the report holds something a maintainer has to act on. A
   * report that does not is not kept (and, for a kind kept latest-only,
   * retires the earlier reports it would have replaced).
   */
  actionable: boolean;
  /**
   * False when the job did not finish with the reports its kind consumes
   * (a triage whose reproduce step failed), which are then kept: they hold
   * the inputs a retry needs. True when absent.
   */
  retires: boolean;
  /** Fuzz crash signatures the report holds, unique, at most `MAX_SIGNATURES`. */
  signatures: string[];
};

/** The meta of an upload that sends no header: kept, with no signatures. */
export const DEFAULT_META: Readonly<SealedMeta> = Object.freeze({
  actionable: true,
  retires: true,
  signatures: [],
});

/**
 * Reads an upload's `X-Sealed-Meta` header.
 *
 * @param text - The header value, or null when it is absent.
 * @returns `DEFAULT_META` when absent; otherwise the meta when the value is
 *   at most `MAX_META_CHARS` characters of a JSON object whose only keys
 *   are a boolean `actionable` (required), an optional boolean `retires`
 *   (true when absent) and an optional `signatures`, an
 *   array of at most `MAX_SIGNATURES` distinct `SIGNATURE` strings; else
 *   null (the upload is refused).
 */
export function parseSealedMeta(text: unknown): SealedMeta | null {
  if (text === null || text === undefined) return { ...DEFAULT_META, signatures: [] };
  if (typeof text !== "string" || text.length > MAX_META_CHARS) return null;
  let doc: unknown;
  try {
    doc = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isRecordLike(doc) || Array.isArray(doc)) return null;
  for (const key of Object.keys(doc)) {
    if (key !== "actionable" && key !== "retires" && key !== "signatures") return null;
  }
  const actionable = doc.actionable;
  if (typeof actionable !== "boolean") return null;
  const retires = doc.retires === undefined ? true : doc.retires;
  if (typeof retires !== "boolean") return null;
  const raw = doc.signatures === undefined ? [] : doc.signatures;
  if (!Array.isArray(raw) || raw.length > MAX_SIGNATURES) return null;
  const signatures: string[] = [];
  for (const s of raw) {
    if (typeof s !== "string" || !SIGNATURE.test(s) || signatures.includes(s)) return null;
    signatures.push(s);
  }
  return { actionable, retires, signatures };
}

/** One repository advisory, as far as report lifetimes need it. */
export type AdvisoryRecord = {
  /** Its GHSA ID. */
  ghsa: string;
  /** Its state. */
  state: AdvisoryState;
  /**
   * When it was closed or published (Unix ms), or null while it is still a
   * draft or in triage, or when GitHub gave no readable time.
   */
  endedAt: number | null;
  /** Crash signatures marked in its description. */
  signatures: string[];
};

/**
 * Reads one page of `GET /repos/{owner}/{repo}/security-advisories`.
 *
 * @param data - Parsed body.
 * @returns The advisories with a `GHSA_ID`, a known `state` and a string
 *   description of at most `MAX_DESCRIPTION_CHARS` characters (others are
 *   skipped). `endedAt` is `closed_at` for a closed advisory and
 *   `published_at` for a published one; signatures are unique, in order of
 *   first appearance. A body that is not an array reads as no advisories.
 */
export function decodeAdvisoryPage(data: unknown): AdvisoryRecord[] {
  if (!Array.isArray(data)) return [];
  const out: AdvisoryRecord[] = [];
  for (const a of data) {
    if (!isRecordLike(a) || Array.isArray(a)) continue;
    const ghsa = a.ghsa_id;
    const state = a.state;
    const description = a.description;
    if (typeof ghsa !== "string" || !GHSA_ID.test(ghsa)) continue;
    if (typeof state !== "string" || !(ADVISORY_STATES as readonly string[]).includes(state))
      continue;
    if (typeof description !== "string" || description.length > MAX_DESCRIPTION_CHARS) continue;
    const signatures: string[] = [];
    for (const m of description.matchAll(MARKER)) {
      const s = m[1] ?? "";
      if (!signatures.includes(s)) signatures.push(s);
    }
    const field = state === "closed" ? a.closed_at : state === "published" ? a.published_at : null;
    const ended = typeof field === "string" ? Date.parse(field) : NaN;
    out.push({
      ghsa,
      state: state as AdvisoryState,
      endedAt: Number.isFinite(ended) ? ended : null,
      signatures,
    });
  }
  return out;
}

/**
 * The next page of a GitHub listing, from its `Link` header.
 *
 * @param header - The header, or null.
 * @param apiPrefix - The URL every page must start with (the listing's own
 *   path on the API origin), so a header cannot send the Worker elsewhere.
 * @returns The `rel="next"` URL when it starts with `apiPrefix`, else null.
 */
export function nextPageUrl(header: string | null, apiPrefix: string): string | null {
  if (!header || header.length > 4096) return null;
  for (const part of header.split(",")) {
    const m = /^\s*<([^<>\s]+)>\s*;\s*rel="next"\s*$/.exec(part);
    const url = m?.[1];
    if (url && url.startsWith(apiPrefix) && /^[\x21-\x7e]+$/.test(url)) return url;
  }
  return null;
}

/** One advisory a triage report backs, for the dashboard. */
export type ReportRecord = {
  /** GHSA ID. */
  ghsa: string;
  /** Its state when last checked. */
  state: AdvisoryState;
};

/**
 * Decides until when a fuzz triage report is kept, from the advisories its
 * crash signatures were filed under.
 *
 * The report is needed while any of its crashes is still being worked on.
 * Once every signature it holds is on at least one advisory and every such
 * advisory is closed or published, it is kept `graceMs` past the latest of
 * those ends, and never past its kind's own expiry.
 *
 * @param signatures - The report's signatures.
 * @param advisories - Every advisory read (a complete listing).
 * @param capAt - The latest the report may be kept: its upload time plus
 *   its kind's lifetime, Unix ms. Deciding from the cap rather than the
 *   current expiry lets a reopened advisory restore the time a closure had
 *   cut short.
 * @param graceMs - How long a report outlives its last advisory.
 * @returns The advisories that name any of the signatures (sorted by GHSA
 *   ID, each once) and the new expiry: `capAt` unless every signature
 *   is on an advisory and all of those have an `endedAt`, else the smaller
 *   of `capAt` and the latest `endedAt` plus `graceMs`. With no
 *   signatures the report is left as is.
 */
export function trackRecords(
  signatures: readonly string[],
  advisories: readonly AdvisoryRecord[],
  capAt: number,
  graceMs: number,
): { records: ReportRecord[]; expiresAt: number } {
  const byId = new Map<string, AdvisoryRecord>();
  let allEnded = signatures.length > 0;
  let latest = -Infinity;
  for (const sig of signatures) {
    const on = advisories.filter((a) => a.signatures.includes(sig));
    if (on.length === 0) allEnded = false;
    for (const a of on) {
      byId.set(a.ghsa, a);
      if (a.endedAt === null) allEnded = false;
      else latest = Math.max(latest, a.endedAt);
    }
  }
  const records = [...byId.values()]
    .sort((x, y) => (x.ghsa < y.ghsa ? -1 : x.ghsa > y.ghsa ? 1 : 0))
    .map((a) => ({ ghsa: a.ghsa, state: a.state }));
  return {
    records,
    expiresAt: allEnded ? Math.min(capAt, latest + graceMs) : capAt,
  };
}

/**
 * Reads the `records` column back (written by the cron from `trackRecords`).
 *
 * @param text - Column value.
 * @returns The records, or an empty list for anything unreadable.
 */
export function parseRecords(text: unknown): ReportRecord[] {
  if (typeof text !== "string" || text.length > MAX_META_CHARS * 4) return [];
  let doc: unknown;
  try {
    doc = JSON.parse(text);
  } catch {
    return [];
  }
  if (!Array.isArray(doc)) return [];
  const out: ReportRecord[] = [];
  for (const r of doc) {
    if (!isRecordLike(r) || Array.isArray(r)) continue;
    const { ghsa, state } = r;
    if (typeof ghsa !== "string" || !GHSA_ID.test(ghsa)) continue;
    if (typeof state !== "string" || !(ADVISORY_STATES as readonly string[]).includes(state))
      continue;
    out.push({ ghsa, state: state as AdvisoryState });
  }
  return out;
}
