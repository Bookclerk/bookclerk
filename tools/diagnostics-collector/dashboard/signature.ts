/**
 * Report summaries for the dashboard index: level counts, what tripped the
 * report's trigger, and a signature that groups reports with the same
 * failure.
 *
 * A client sends a report because something tripped a trigger: a burst of
 * slow responses, warnings or errors, a crash, a failed job. The summary is
 * read from the events of that trigger's own kind (`trippingEvents`), so a
 * routine warning logged at startup does not name a report about slow
 * covers. Everything else at WARN or ERROR is kept as context.
 *
 * Input is a stored report (the enriched `/submit` object), so every field is
 * untrusted. `summarizeReport` never throws: missing or odd fields become
 * empty values, and strings are bounded before they reach the index.
 */

import { asObject, isObject, type JsonObject } from "../json.ts";

/** Longest normalized message kept in a signature, in characters. */
export const MAX_NORMALIZED_CHARS = 200;

/** Longest signature label stored in the index, in characters. */
export const MAX_LABEL_CHARS = 160;

/** Longest platform field (OS, arch, distro, version, trigger) stored. */
export const MAX_FIELD_CHARS = 64;

/** Longest event target used in a signature, in characters. */
export const MAX_TARGET_CHARS = 96;

/** Longest HTTP route kept from an event, in characters. */
export const MAX_ROUTE_CHARS = 96;

/** Longest report title stored in the index, in characters. */
export const MAX_TITLE_CHARS = 240;

/** Most groups kept of the tripping events, and of the context. */
export const MAX_GROUPS = 5;

/**
 * Version of the summary's rules, stored on each index row. The cron
 * summarizes rows with an older one again (`resummarizeSlice`). A change to
 * the rules raises it, and a migration points the partial index
 * `reports_resummarize` at the version before.
 */
export const SUMMARY_VERSION = 2;

/**
 * Span before the last tripping event that counts as the burst, in
 * milliseconds: the client's default burst window. Reports do not say which
 * window tripped, and older bursts in the same log are context.
 */
const BURST_WINDOW_MS = 60_000;

/** Target of slow-response warnings (`SLOW_TARGET` in the client). */
const SLOW_TARGET = "bookclerk::slow";

/** Target of the event the client's panic hook logs. */
const PANIC_TARGET = "bookclerk::panic";

/** Event fields that name the HTTP route, in the order they are tried. */
const ROUTE_FIELDS = ["route", "http.request.route"];

/** An install key: 64 lowercase hex characters (checkin.ts). */
const INSTALL_KEY_RE = /^[0-9a-f]{64}$/;

/**
 * A structured field of an event. Clients send fields as `[name, value]`
 * pairs; anything else is ignored.
 *
 * @param ev - The event.
 * @param name - Field name.
 * @returns The first value under that name, or undefined.
 */
function eventField(ev: JsonObject, name: string): unknown {
  if (!Array.isArray(ev.fields)) return undefined;
  for (const pair of ev.fields) {
    if (Array.isArray(pair) && pair.length === 2 && pair[0] === name) return pair[1];
  }
  return undefined;
}

/**
 * The HTTP route an event names, from its `route` field or the request
 * span's copy of it.
 *
 * @param ev - The event.
 * @returns At most {@link MAX_ROUTE_CHARS} characters, or "" for none.
 */
function eventRoute(ev: JsonObject): string {
  for (const name of ROUTE_FIELDS) {
    const route = field(eventField(ev, name), MAX_ROUTE_CHARS);
    if (route) return route;
  }
  return "";
}

/**
 * The `latency_ms` an event reports.
 *
 * @param ev - The event.
 * @returns A non-negative safe integer, or null when the event has none.
 */
function eventLatency(ev: JsonObject): number | null {
  const raw = eventField(ev, "latency_ms");
  const n =
    typeof raw === "number"
      ? raw
      : typeof raw === "string" && /^\d{1,15}$/.test(raw)
        ? Number(raw)
        : NaN;
  return Number.isSafeInteger(n) && n >= 0 ? n : null;
}

/**
 * Normalizes a log message so the same failure on different machines reads
 * the same: UUIDs, long hex runs, paths, URLs, quoted strings and numbers are
 * replaced with placeholders, and whitespace is collapsed. A URL's scheme is
 * bounded, so text such as `a.a.a.` cannot make the search quadratic.
 *
 * @param message - Event message (already redacted on the client).
 * @returns At most `MAX_NORMALIZED_CHARS` characters.
 */
export function normalizeMessage(message: string): string {
  return String(message)
    .slice(0, 4 * MAX_NORMALIZED_CHARS)
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi, "<id>")
    .replace(/\b[a-z][a-z0-9+.-]{0,30}:\/\/\S+/gi, "<url>")
    .replace(/(?:[A-Za-z]:\\|\\\\)[^\s"'`]*/g, "<path>")
    .replace(/(?:^|(?<=[\s("'=:]))(?:~|\.{1,2})?\/[^\s"'`)]+/g, "<path>")
    .replace(/"[^"]*"|'[^']*'|`[^`]*`/g, "<str>")
    .replace(/\b(?:0x[0-9a-f]+|(?=[0-9a-f]*[a-f])[0-9a-f]{8,})\b/gi, "<hex>")
    .replace(/\d+(?:\.\d+)*/g, "<n>")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, MAX_NORMALIZED_CHARS);
}

/**
 * Lowercase hex of the first 8 bytes of SHA-256 over a string.
 *
 * @param text - Input.
 * @returns 16 hex characters.
 */
async function shortHash(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(digest).slice(0, 8)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

/**
 * Bounded single-line text from an untrusted field.
 *
 * @param value - Field value.
 * @param max - Longest result.
 * @returns The text, or an empty string when not a string.
 */
function field(value: unknown, max: number): string {
  if (typeof value !== "string") return "";
  return value
    .replace(/[\u0000-\u001f\u007f]+/g, " ")
    .trim()
    .slice(0, max);
}

/**
 * An event's level as the summary reads it.
 *
 * @param ev - One stored event (untrusted).
 * @returns "error", "warn", or null for anything else.
 */
export function problemLevel(ev: unknown): "error" | "warn" | null {
  if (!isObject(ev) || typeof ev.level !== "string") return null;
  const level = ev.level.trim().toUpperCase();
  if (level === "ERROR") return "error";
  return level === "WARN" || level === "WARNING" ? "warn" : null;
}

/**
 * What a report's summary is read from:
 * - `slow`: the slow responses of a slow burst;
 * - `errors`: the errors of an error burst;
 * - `warnings`: the warnings of a warning burst;
 * - `crash`: the panic;
 * - `job`: the error of a failed job;
 * - `command`: the error of a failed command;
 * - `first`: the first error, else the first warning, for reports sent by
 *   hand, triggers this version does not know, and reports that hold no
 *   event of their trigger's kind.
 */
export type TriggerBasis = "slow" | "errors" | "warnings" | "crash" | "job" | "command" | "first";

/** Every {@link TriggerBasis}, for reading a stored summary back. */
const BASES: readonly TriggerBasis[] = [
  "slow",
  "errors",
  "warnings",
  "crash",
  "job",
  "command",
  "first",
];

/**
 * The events a report's trigger counted, as positions in `events`.
 *
 * @param trigger - The report's trigger (untrusted).
 * @param events - The report's events (untrusted).
 * @returns What the summary is read from, and the positions in ascending
 *   order; none when the report holds no error or warning.
 */
export function trippingEvents(
  trigger: unknown,
  events: readonly unknown[],
): { basis: TriggerBasis; at: number[] } {
  const where = (keep: (ev: JsonObject, level: "error" | "warn") => boolean): number[] =>
    events.flatMap((ev, i) => {
      const level = problemLevel(ev);
      return level !== null && isObject(ev) && keep(ev, level) ? [i] : [];
    });
  const isSlow = (ev: JsonObject): boolean => ev.target === SLOW_TARGET;
  const lastError = (): number[] => where((_, level) => level === "error").slice(-1);
  let basis: TriggerBasis = "first";
  let at: number[] = [];
  switch (trigger) {
    case "slow_burst":
      basis = "slow";
      at = burst(
        events,
        where((ev, level) => level === "warn" && isSlow(ev)),
      );
      break;
    case "error_burst":
      basis = "errors";
      at = burst(
        events,
        where((_, level) => level === "error"),
      );
      break;
    case "warn_burst":
      basis = "warnings";
      at = burst(
        events,
        where((ev, level) => level === "warn" && !isSlow(ev)),
      );
      break;
    case "crash":
      basis = "crash";
      at = where((ev, level) => level === "error" && ev.target === PANIC_TARGET).slice(-1);
      if (at.length === 0) at = lastError();
      break;
    case "job_failed":
      basis = "job";
      at = lastError();
      break;
    case "cli_error":
      basis = "command";
      at = lastError();
      break;
  }
  if (at.length > 0) return { basis, at };
  const firstError = where((_, level) => level === "error").slice(0, 1);
  return {
    basis: "first",
    at: firstError.length > 0 ? firstError : where(() => true).slice(0, 1),
  };
}

/**
 * Narrows events of one kind to the burst that tripped the trigger: those
 * within {@link BURST_WINDOW_MS} of the last one in the log. The log is in
 * order, but its times are the client's wall clock: an event from before the
 * clock was set back can carry a later time and is left out too. Events
 * without a usable time stay.
 *
 * @param events - The report's events.
 * @param at - Positions of the events of the trigger's kind.
 * @returns The positions in the burst.
 */
function burst(events: readonly unknown[], at: number[]): number[] {
  const timeOf = (i: number): number | null => {
    const ts = asObject(events[i]).ts_unix_ms;
    return typeof ts === "number" && Number.isSafeInteger(ts) ? ts : null;
  };
  const last = at.map(timeOf).findLast((ts) => ts !== null) ?? null;
  if (last === null) return at;
  return at.filter((i) => {
    const ts = timeOf(i);
    return ts === null || Math.abs(ts - last) <= BURST_WINDOW_MS;
  });
}

/** Events of one report that share a signature. */
export type EventGroup = {
  /** Their signature, 16 hex characters. */
  signature: string;
  /** Readable signature, `target · message`, then ` · route` when they name one. */
  label: string;
  /** The HTTP route they name, or "". */
  route: string;
  /** How many events. */
  count: number;
  /** Slowest `latency_ms` among them, or null for none. */
  peakLatencyMs: number | null;
};

/** What tripped a report, and what else it logged at WARN or ERROR. */
export type TriggerSummary = {
  /** What the summary is read from. */
  basis: TriggerBasis;
  /** Tripping events in the report. */
  events: number;
  /** Their most frequent groups, at most {@link MAX_GROUPS}. */
  groups: EventGroup[];
  /** ERROR events besides them. */
  otherErrors: number;
  /** WARN events besides them. */
  otherWarnings: number;
  /** The most frequent groups of those, at most {@link MAX_GROUPS}, errors first. */
  context: EventGroup[];
};

/** A signature before hashing, with the parts its label is made of. */
type SignatureText = {
  /** Target, normalized message, cause and route, one per line. */
  text: string;
  /** The same parts for people, bounded. */
  label: string;
  /** The HTTP route the event names, or "". */
  route: string;
};

/**
 * Signature texts already made, by event: one report's events are read
 * several times (grouped, then picked for triage), and normalizing a message
 * is the costly part.
 */
const signatureTexts = new WeakMap<JsonObject, SignatureText>();

/**
 * What tells two failures apart when the event's message is a fixed line of
 * the client's own: the error of a failed job, and where a panic happened.
 *
 * @param ev - The event.
 * @returns The normalized text, or "" for every other event.
 */
function eventCause(ev: JsonObject): string {
  let raw: unknown = null;
  if (ev.message === "job failed") raw = eventField(ev, "error");
  else if (ev.target === PANIC_TARGET) raw = eventField(ev, "location");
  return typeof raw === "string" ? normalizeMessage(raw) : "";
}

/**
 * The text a signature is the hash of. Without a cause or a route it is what
 * it always was, so existing signatures (and the issues tracking them) stay
 * the same.
 *
 * @param ev - The event.
 * @returns The text, with the same parts for its label.
 */
function signatureText(ev: JsonObject): SignatureText {
  const made = signatureTexts.get(ev);
  if (made) return made;
  const target = field(ev.target, MAX_TARGET_CHARS) || "unknown";
  const message = normalizeMessage(typeof ev.message === "string" ? ev.message : "");
  const cause = eventCause(ev);
  const route = eventRoute(ev);
  const parts = [target, message, ...(cause ? [cause] : []), ...(route ? [route] : [])];
  const text = {
    text: parts.join("\n"),
    label: parts.join(" · ").slice(0, MAX_LABEL_CHARS),
    route,
  };
  signatureTexts.set(ev, text);
  return text;
}

/**
 * Text that names the signature an event has, before hashing: two events
 * share a signature exactly when these are equal.
 *
 * @param ev - One stored event (untrusted).
 * @returns The text.
 */
export function eventKey(ev: unknown): string {
  return signatureText(asObject(ev)).text;
}

/**
 * Groups events by signature, the most frequent first; among equally
 * frequent ones the group with the higher summed latency, then the earlier.
 *
 * @param events - The report's events.
 * @param at - Positions of the events to group.
 * @returns At most {@link MAX_GROUPS} groups.
 */
async function groupEvents(
  events: readonly unknown[],
  at: readonly number[],
): Promise<EventGroup[]> {
  const byText = new Map<string, Omit<EventGroup, "signature"> & { totalMs: number }>();
  for (const i of at) {
    const ev = asObject(events[i]);
    const { text, label, route } = signatureText(ev);
    const latency = eventLatency(ev);
    const group = byText.get(text) ?? { label, route, count: 0, peakLatencyMs: null, totalMs: 0 };
    group.count += 1;
    if (latency !== null) {
      group.totalMs += latency;
      group.peakLatencyMs = Math.max(group.peakLatencyMs ?? 0, latency);
    }
    byText.set(text, group);
  }
  const top = [...byText]
    .sort(([, a], [, b]) => b.count - a.count || b.totalMs - a.totalMs)
    .slice(0, MAX_GROUPS);
  return Promise.all(
    top.map(async ([text, { label, route, count, peakLatencyMs }]) => ({
      signature: await shortHash(text),
      label,
      route,
      count,
      peakLatencyMs,
    })),
  );
}

/**
 * What tripped a report, from its trigger and events.
 *
 * @param trigger - The report's trigger (untrusted).
 * @param events - The report's events (untrusted).
 * @returns The summary; without any error or warning it counts nothing.
 */
export async function summarizeTrigger(
  trigger: unknown,
  events: readonly unknown[],
): Promise<TriggerSummary> {
  const { basis, at } = trippingEvents(trigger, events);
  const tripping = new Set(at);
  const others = { error: [] as number[], warn: [] as number[] };
  events.forEach((ev, i) => {
    const level = problemLevel(ev);
    if (level !== null && !tripping.has(i)) others[level].push(i);
  });
  const [groups, errors, warnings] = await Promise.all([
    groupEvents(events, at),
    groupEvents(events, others.error),
    groupEvents(events, others.warn),
  ]);
  return {
    basis,
    events: at.length,
    groups,
    otherErrors: others.error.length,
    otherWarnings: others.warn.length,
    context: [...errors, ...warnings].slice(0, MAX_GROUPS),
  };
}

/**
 * A duration in a title.
 *
 * @param ms - Milliseconds.
 * @returns For example `850 ms` or `4.1 s`.
 */
function duration(ms: number): string {
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
}

/**
 * A report's title: what tripped it, and what most of that was.
 *
 * @param t - The report's trigger summary.
 * @returns At most {@link MAX_TITLE_CHARS} characters, or "" for a report
 *   without errors and warnings.
 */
export function reportTitle(t: TriggerSummary): string {
  const top = t.groups[0];
  if (!top) return "";
  const named = (one: string, many: string): string => {
    const n = `${t.events} ${t.events === 1 ? one : many}`;
    if (top.count === t.events) return `${n}: ${top.label}`;
    const share = top.count * 2 > t.events ? "mostly" : "most often";
    return `${n}, ${share} ${top.label} (${top.count})`;
  };
  const title = (): string => {
    switch (t.basis) {
      case "slow": {
        const n = `${t.events} slow ${t.events === 1 ? "response" : "responses"}`;
        const peak = top.peakLatencyMs === null ? "" : `up to ${duration(top.peakLatencyMs)}`;
        if (!top.route) return peak ? `${n}, ${peak}` : n;
        if (top.count === t.events) return `${n} on ${top.route}${peak ? `, ${peak}` : ""}`;
        const share = top.count * 2 > t.events ? "mostly" : "most often";
        return `${n}, ${share} ${top.route} (${top.count}${peak ? `, ${peak}` : ""})`;
      }
      case "errors":
        return named("error", "errors");
      case "warnings":
        return named("warning", "warnings");
      case "crash":
        return `Crash: ${top.label}`;
      case "job":
        return `Job failed: ${top.label}`;
      case "command":
        return `Command failed: ${top.label}`;
      case "first":
        return top.label;
    }
  };
  return title().slice(0, MAX_TITLE_CHARS);
}

/**
 * Reads a trigger summary back from its index column.
 *
 * @param raw - The stored JSON, or null for a row not summarized yet.
 * @returns The summary, or null when there is none or it does not parse.
 */
export function storedTriggerSummary(raw: string | null | undefined): TriggerSummary | null {
  if (!raw) return null;
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return null;
  }
  const d = asObject(data);
  const basis = BASES.find((b) => b === d.basis);
  if (!basis || !Array.isArray(d.groups) || !Array.isArray(d.context)) return null;
  const text = (v: unknown, max: number): string => (typeof v === "string" ? v.slice(0, max) : "");
  const count = (v: unknown): number =>
    typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : 0;
  const groups = (list: unknown[]): EventGroup[] =>
    list.slice(0, MAX_GROUPS).map((entry) => {
      const g = asObject(entry);
      return {
        signature: text(g.signature, 16),
        label: text(g.label, MAX_LABEL_CHARS),
        route: text(g.route, MAX_ROUTE_CHARS),
        count: count(g.count),
        peakLatencyMs: typeof g.peakLatencyMs === "number" ? count(g.peakLatencyMs) : null,
      };
    });
  return {
    basis,
    events: count(d.events),
    groups: groups(d.groups),
    otherErrors: count(d.otherErrors),
    otherWarnings: count(d.otherWarnings),
    context: groups(d.context),
  };
}

/**
 * Index row for one stored report.
 *
 * The signature is that of the most frequent group among the events that
 * tripped the report ({@link trippingEvents}), and is null when the report
 * has no error or warning. It covers the events' target, normalized message
 * and, when they name one, their HTTP route, so slow responses on different
 * routes group apart.
 *
 * @param stored - The enriched object `/submit` wrote to B2.
 * @returns The fields the index keeps; counts are non-negative integers.
 */
export async function summarizeReport(stored: unknown): Promise<{
  version: string;
  os: string;
  arch: string;
  distro: string;
  trigger: string;
  events: number;
  errors: number;
  warnings: number;
  signature: string | null;
  signatureLabel: string | null;
  title: string;
  tripped: TriggerSummary;
  route: string;
  peakLatencyMs: number | null;
  installKey: string;
  deployment: string;
  rustc: string;
  buildCommit: string;
}> {
  const s = asObject(stored);
  const p = asObject(s.payload);
  const events = Array.isArray(p.events) ? p.events : [];
  let errors = 0;
  let warnings = 0;
  let peakLatencyMs: number | null = null;
  for (const ev of events) {
    if (!isObject(ev)) continue;
    const latency = eventLatency(ev);
    if (latency !== null && (peakLatencyMs === null || latency > peakLatencyMs)) {
      peakLatencyMs = latency;
    }
    const level = problemLevel(ev);
    if (level === "error") errors += 1;
    else if (level === "warn") warnings += 1;
  }
  const trigger = field(p.trigger, MAX_FIELD_CHARS);
  const tripped = await summarizeTrigger(trigger, events);
  const top = tripped.groups[0];
  const key =
    typeof s.install_key === "string" && INSTALL_KEY_RE.test(s.install_key) ? s.install_key : "";
  return {
    version: field(p.version, MAX_FIELD_CHARS),
    os: field(p.os, MAX_FIELD_CHARS),
    arch: field(p.arch, MAX_FIELD_CHARS),
    distro: field(p.distro, MAX_FIELD_CHARS),
    trigger,
    events: events.length,
    errors,
    warnings,
    signature: top?.signature ?? null,
    signatureLabel: top?.label ?? null,
    title: reportTitle(tripped),
    tripped,
    route: top?.route ?? "",
    peakLatencyMs,
    installKey: key,
    deployment: p.deployment === "demo" ? "demo" : "",
    rustc: [field(p.rustc_release, MAX_FIELD_CHARS), field(p.rustc_channel, MAX_FIELD_CHARS)]
      .filter((part) => part !== "")
      .join(" "),
    buildCommit:
      typeof p.build_commit === "string" && /^[0-9a-f]{7,40}$/.test(p.build_commit)
        ? p.build_commit
        : "",
  };
}
