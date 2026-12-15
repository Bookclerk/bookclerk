/**
 * Splunk HEC settings and answers, without I/O.
 *
 * @module
 */

import type { NetworkGrant, ObservabilityOutcome } from "@bookclerk/plugin-sdk/workerd";
import {
  SettingsError,
  approvedDestination,
  endpointUrl,
} from "@bookclerk/cloud-telemetry/destination";
import { clip, failureMessage, httpOutcome, type Answer } from "@bookclerk/cloud-telemetry/http";

/** The event endpoint's path, used when the URL names none. */
export const EVENT_PATH = "/services/collector/event";

/** What the instance's settings say, as read from `env`. */
export interface Settings {
  /** `url`. */
  url: string | undefined;
  /** `token` (a secret). */
  token: string | undefined;
  /** `index`. */
  index: string | undefined;
  /** `source`. */
  source: string | undefined;
  /** `sourcetype`. */
  sourcetype: string | undefined;
  /** `host`. */
  host: string | undefined;
}

/** Where and how to send. */
export interface Target {
  /** The event endpoint. */
  url: string;
  /** Request headers. */
  headers: [string, string][];
  /** The events' metadata. */
  event: { index?: string; source?: string; sourcetype?: string; host?: string };
}

/**
 * A setting's trimmed value, or `undefined` when empty.
 *
 * @param value - The value.
 * @returns The trimmed value.
 */
function optional(value: string | undefined): string | undefined {
  const text = (value ?? "").trim();
  return text === "" ? undefined : text;
}

/**
 * Plans the send from the settings.
 *
 * @param settings - The settings.
 * @param network - `env.NETWORK`.
 * @param userAgent - The `User-Agent` to send.
 * @returns The target.
 * @throws {SettingsError} When a setting cannot work.
 */
export function resolveTarget(
  settings: Settings,
  network: NetworkGrant | undefined,
  userAgent: string,
): Target {
  approvedDestination(network, "url");
  const url = endpointUrl(settings.url ?? "", "url", EVENT_PATH);
  const token = (settings.token ?? "").trim();
  if (token === "") throw new SettingsError("set token, the collector token");
  if (!/^[\x21-\x7e]+$/.test(token)) throw new SettingsError("token must be printable ASCII");
  const event: Target["event"] = {};
  const index = optional(settings.index);
  if (index !== undefined) event.index = index;
  const source = optional(settings.source);
  if (source !== undefined) event.source = source;
  const sourcetype = optional(settings.sourcetype);
  if (sourcetype !== undefined) event.sourcetype = sourcetype;
  const host = optional(settings.host);
  if (host !== undefined) event.host = host;
  return {
    url,
    headers: [
      ["user-agent", userAgent],
      ["authorization", `Splunk ${token}`],
    ],
    event,
  };
}

/** HEC status codes worth a retry: server busy (9), shutting down (23). */
const BUSY_CODES: ReadonlySet<number> = new Set([9, 23]);

/** What a HEC answer body says. */
export interface HecReply {
  /** HEC's status code; 0 for success. */
  code: number | undefined;
  /** HEC's text. */
  text: string | undefined;
  /** The index (from 0) of the first event HEC could not read. */
  invalidEvent: number | undefined;
}

/**
 * Reads a HEC answer body: `{"text": ..., "code": ...,
 * "invalid-event-number": ...}`.
 *
 * @param bytes - The body (at most the read limit).
 * @returns What it says; every field `undefined` when it is not such an
 *   object.
 */
export function parseHecReply(bytes: Uint8Array): HecReply {
  const none: HecReply = { code: undefined, text: undefined, invalidEvent: undefined };
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes));
  } catch {
    return none;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return none;
  const fields = parsed as Record<string, unknown>;
  const whole = (value: unknown): number | undefined =>
    typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
  return {
    code: whole(fields["code"]),
    text: typeof fields["text"] === "string" ? fields["text"] : undefined,
    invalidEvent: whole(fields["invalid-event-number"]),
  };
}

/**
 * Judges a HEC answer for a batch of `count` events.
 *
 * `2xx` took the batch. A `400` naming the first event it could not read
 * took the events before it (HEC stops at that event), so it is a partial
 * success when that event is neither the first nor past the batch. HEC's busy codes and the
 * statuses worth a retry are retried; anything else failed.
 *
 * @param answer - The answer.
 * @param count - Events in the batch.
 * @param nowMs - The current time in Unix milliseconds.
 * @returns The outcome.
 */
export function hecOutcome(
  answer: Answer,
  count: number,
  nowMs: number = Date.now(),
): ObservabilityOutcome {
  const reply = answer.complete ? parseHecReply(answer.bytes) : parseHecReply(new Uint8Array());
  const invalid = reply.invalidEvent;
  if (answer.status === 400 && invalid !== undefined && invalid > 0 && invalid < count) {
    return {
      kind: "partial",
      value: {
        rejectedRecords: count - invalid,
        message: clip(`HTTP 400: ${reply.text ?? "invalid event"} (event ${invalid})`),
      },
    };
  }
  if (reply.code !== undefined && BUSY_CODES.has(reply.code) && answer.status >= 400) {
    // Read as a 503, whatever the status: HEC asks to come back later.
    const busy = httpOutcome({ ...answer, status: 503 }, nowMs);
    if (busy.kind === "retry") {
      return { kind: "retry", value: { ...busy.value, message: failureMessage(answer) } };
    }
  }
  return httpOutcome(answer, nowMs);
}
