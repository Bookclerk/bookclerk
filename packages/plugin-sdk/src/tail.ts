/**
 * Tail items: the body of an observability destination's `tail` batch.
 *
 * A tail consumer (a destination the library's `tail_consumers` names)
 * receives every finished unit of work, a request, job, event delivery,
 * scheduled pass or plugin call, with the logs and exceptions recorded while
 * it ran, after redaction. The body is a JSON array of {@link TailItem};
 * {@link parseTailItems} reads and checks it. The shapes follow
 * Cloudflare's `TailItem` and match the Rust (`bookclerk_plugin_sdk::tail`)
 * and Python (`bookclerk_plugin_sdk.workerd.parse_tail_items`) SDKs, which
 * the shared fixture `tail-items.json` checks.
 */

import { MAX_OBSERVABILITY_BATCH_BYTES } from "./abi.js";

/** The kinds of work a tail item describes. */
export type TailEventKind = "request" | "job" | "event" | "scheduled" | "pluginCall";

/** How a unit of work ended, in Cloudflare's words. */
export type TailOutcome = "ok" | "exception" | "exceededDeadline" | "canceled";

/** A plain JSON value, as log fields carry them. */
export type TailValue =
  string | number | boolean | null | TailValue[] | { [key: string]: TailValue };

/** What started a unit of work; only the fields its kind has are set. */
export interface TailEvent {
  /** The kind of work. */
  kind: TailEventKind;
  /** The HTTP method of a request. */
  method?: string;
  /** The matched route template of a request (never the raw path). */
  route?: string;
  /** The HTTP status a request answered. */
  status?: number;
  /** The kind of a job. */
  jobKind?: string;
  /** The type of a delivered event. */
  eventType?: string;
  /** The service a pass belongs to. */
  service?: string;
  /** The plugin a delivery or call went to. */
  plugin?: string;
  /** The plugin method a call ran (Cloudflare's `rpcMethod`). */
  rpcMethod?: string;
}

/** One log line of a tail item. */
export interface TailLog {
  /** When it was logged, in milliseconds since the Unix epoch. */
  timestamp: number;
  /** `TRACE`, `DEBUG`, `INFO`, `WARN` or `ERROR`. */
  level: string;
  /** The message, after redaction. */
  message: string;
  /** The line's structured fields, after redaction. */
  fields: Record<string, TailValue>;
}

/** One error of a tail item. */
export interface TailException {
  /** When it happened, in milliseconds since the Unix epoch. */
  timestamp: number;
  /** The error's kind (`error.type`), or `Error` when it has none. */
  name: string;
  /** The error's message, after redaction. */
  message: string;
}

/** One finished unit of work and what it logged. */
export interface TailItem {
  /** Who ran it: `bookclerkd` for the host, or the plugin's key. */
  scriptName: string;
  /** What started it. */
  event: TailEvent;
  /** When it started, in milliseconds since the Unix epoch. */
  eventTimestamp: number;
  /** How long it ran, in milliseconds. */
  wallTimeMs: number;
  /** How it ended. */
  outcome: TailOutcome;
  /** The log lines recorded while it ran, oldest first. */
  logs: TailLog[];
  /** The errors it ended with or logged at `ERROR`, oldest first. */
  exceptions: TailException[];
  /** The W3C trace id, 32 lower-case hex digits. */
  traceId: string;
  /** The span id of the unit of work, 16 lower-case hex digits. */
  spanId: string;
  /** `true` when logs were dropped to keep the item within its caps. */
  truncated: boolean;
}

/** `scriptName` of work the host itself ran (requests, jobs, passes). */
export const TAIL_HOST_SCRIPT_NAME = "bookclerkd";

/** Most log lines one tail item carries. */
export const MAX_TAIL_ITEM_LOGS = 1000;

/** The event kinds, as the host spells them. */
const KINDS: ReadonlySet<string> = new Set(["request", "job", "event", "scheduled", "pluginCall"]);

/** The outcomes, as the host spells them. */
const OUTCOMES: ReadonlySet<string> = new Set(["ok", "exception", "exceededDeadline", "canceled"]);

/** The optional text fields of an event. */
const EVENT_TEXT = [
  "method",
  "route",
  "jobKind",
  "eventType",
  "service",
  "plugin",
  "rpcMethod",
] as const;

/** Reads UTF-8 with replacement, as the other SDKs do. */
const UTF8 = new TextDecoder("utf-8", { ignoreBOM: true });

/**
 * Whether `value` is a plain JSON object.
 *
 * @param value - Any parsed JSON value.
 * @returns `true` for an object that is not an array or `null`.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Whether `value` is a whole number from 0 to 2^53 - 1.
 *
 * @param value - Any parsed JSON value.
 * @returns `true` for a safe non-negative integer.
 */
function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/**
 * Reads and checks a `tail` batch body.
 *
 * @param body - The batch body: a UTF-8 JSON array of tail items.
 * @returns The items, in order, with `logs`, `exceptions`, `fields` and
 *   `truncated` filled in when the host left them out.
 * @throws Error (`tail: ...`) when the body is larger than a batch, is
 *   not a JSON array, or an item lacks a field or has one of the wrong type.
 */
export function parseTailItems(body: Uint8Array): TailItem[] {
  if (body.length > MAX_OBSERVABILITY_BATCH_BYTES) {
    throw new Error("tail: the body is larger than a batch may be");
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(UTF8.decode(body));
  } catch {
    throw new Error("tail: the body is not JSON");
  }
  if (!Array.isArray(parsed)) throw new Error("tail: the body is not an array");
  return parsed.map((item, index) => parseItem(item, index));
}

/**
 * Checks one item's shape.
 *
 * @param value - The parsed item.
 * @param index - Its place in the batch, for the error.
 * @returns The item.
 * @throws Error when a field is missing or has the wrong type.
 */
function parseItem(value: unknown, index: number): TailItem {
  const bad = (field: string): Error => new Error(`tail: item ${index} has a bad \`${field}\``);
  if (!isObject(value)) throw bad("item");
  const text = (field: string): string => {
    const got = value[field];
    if (typeof got !== "string") throw bad(field);
    return got;
  };
  const count = (field: string): number => {
    const got = value[field];
    if (!isCount(got)) throw bad(field);
    return got;
  };
  const event = value["event"];
  if (!isObject(event) || typeof event["kind"] !== "string" || !KINDS.has(event["kind"])) {
    throw bad("event");
  }
  const parsedEvent: TailEvent = { kind: event["kind"] as TailEventKind };
  for (const field of EVENT_TEXT) {
    const got = event[field];
    if (got === undefined || got === null) continue;
    if (typeof got !== "string") throw bad(`event.${field}`);
    parsedEvent[field] = got;
  }
  const status = event["status"];
  if (status !== undefined && status !== null) {
    if (!isCount(status) || status > 65535) throw bad("event.status");
    parsedEvent.status = status;
  }
  const outcome = value["outcome"];
  if (typeof outcome !== "string" || !OUTCOMES.has(outcome)) throw bad("outcome");
  const logs = value["logs"] === undefined ? [] : value["logs"];
  if (!Array.isArray(logs)) throw bad("logs");
  const exceptions = value["exceptions"] === undefined ? [] : value["exceptions"];
  if (!Array.isArray(exceptions)) throw bad("exceptions");
  const truncated = value["truncated"] === undefined ? false : value["truncated"];
  if (typeof truncated !== "boolean") throw bad("truncated");
  return {
    scriptName: text("scriptName"),
    event: parsedEvent,
    eventTimestamp: count("eventTimestamp"),
    wallTimeMs: count("wallTimeMs"),
    outcome: outcome as TailOutcome,
    logs: logs.map((line: unknown) => {
      if (
        !isObject(line) ||
        !isCount(line["timestamp"]) ||
        typeof line["level"] !== "string" ||
        typeof line["message"] !== "string"
      ) {
        throw bad("logs");
      }
      const fields = line["fields"] === undefined ? {} : line["fields"];
      if (!isObject(fields)) throw bad("logs");
      return {
        timestamp: line["timestamp"],
        level: line["level"],
        message: line["message"],
        fields: fields as Record<string, TailValue>,
      };
    }),
    exceptions: exceptions.map((error: unknown) => {
      if (
        !isObject(error) ||
        !isCount(error["timestamp"]) ||
        typeof error["name"] !== "string" ||
        typeof error["message"] !== "string"
      ) {
        throw bad("exceptions");
      }
      return { timestamp: error["timestamp"], name: error["name"], message: error["message"] };
    }),
    traceId: text("traceId"),
    spanId: text("spanId"),
    truncated,
  };
}
