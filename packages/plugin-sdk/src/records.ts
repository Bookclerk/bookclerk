/**
 * Helpers for observability destinations that take logs in the `records`
 * encoding (`[observability] encoding = "records"`) and speak a protocol
 * other than OTLP: Loki's push API, Splunk's HTTP Event Collector, syslog
 * (RFC 5424) and GELF.
 *
 * A `records` batch body is one JSON document: a `resource` object of the
 * host's resource attributes and a `records` array, each record mirroring
 * the OTLP log data model with plain JSON values. {@link parseRecords}
 * reads it; the format helpers turn it into each protocol's shape. They
 * are pure and match the Rust (`bookclerk_plugin_sdk::records`) and Python
 * (`bookclerk_plugin_sdk.workerd`) helpers, which the shared fixture
 * `records-formats.json` checks.
 */

import { MAX_OBSERVABILITY_BATCH_BYTES } from "./abi.js";

/** A plain JSON value, as attributes and bodies carry them. */
export type RecordValue =
  | string
  | number
  | boolean
  | null
  | RecordValue[]
  | { [key: string]: RecordValue };

/** One log record of a `records` batch. */
export interface LogRecordEntry {
  /** When the event happened, in nanoseconds since the Unix epoch, as decimal text. */
  timeUnixNano: string;
  /** When the host saw it, in nanoseconds since the Unix epoch, as decimal text. */
  observedTimeUnixNano: string;
  /** OTel severity number: 1-4 TRACE, 5-8 DEBUG, 9-12 INFO, 13-16 WARN, 17-20 ERROR, 21-24 FATAL; 0 unset. */
  severityNumber: number;
  /** Severity as the source spelled it (`INFO`); may be empty. */
  severityText: string;
  /** The message: usually a string. */
  body: RecordValue;
  /** The record's attributes. */
  attributes: Record<string, RecordValue>;
  /** Trace id as lower-case hex, when the record has one. */
  traceId?: string;
  /** Span id as lower-case hex, when the record has one. */
  spanId?: string;
  /** Instrumentation scope (the source's module). */
  scope: string;
  /** The event the record names, when it names one. */
  eventName?: string;
}

/** A parsed `records` batch body. */
export interface RecordsDocument {
  /** The host's resource attributes (`service.name`, `service.version`, ...). */
  resource: Record<string, RecordValue>;
  /** The batch's records, in order. */
  records: LogRecordEntry[];
}

/** Reads UTF-8 with replacement, as the other SDKs do. */
const UTF8 = new TextDecoder("utf-8", { ignoreBOM: true });

/** The largest time a record carries: 2^64 - 1 nanoseconds. */
const MAX_U64 = (1n << 64n) - 1n;

/** Encodes UTF-8. */
const ENCODER = new TextEncoder();

/**
 * Parses a `records` batch body.
 *
 * @param body - The batch's `body`, at most `maxObservabilityBatchBytes`.
 * @returns The document.
 * @throws Error when the body is larger than the ABI allows or is not a
 *   records document.
 */
export function parseRecords(body: Uint8Array): RecordsDocument {
  if (body.length > MAX_OBSERVABILITY_BATCH_BYTES) {
    throw new Error("records: the body is larger than a batch may be");
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(UTF8.decode(body));
  } catch {
    throw new Error("records: the body is not JSON");
  }
  if (!isObject(parsed)) throw new Error("records: the body is not an object");
  const resource = parsed["resource"];
  const records = parsed["records"];
  if (!isObject(resource)) throw new Error("records: `resource` is not an object");
  if (!Array.isArray(records)) throw new Error("records: `records` is not an array");
  return {
    resource: resource as Record<string, RecordValue>,
    records: records.map((record, index) => parseRecord(record, index)),
  };
}

/**
 * Checks one record's shape.
 *
 * @param value - The parsed record.
 * @param index - Its place in the batch, for the error.
 * @returns The record.
 * @throws Error when a field is missing or has the wrong type.
 */
function parseRecord(value: unknown, index: number): LogRecordEntry {
  const bad = (field: string): Error => new Error(`records: record ${index} has a bad \`${field}\``);
  if (!isObject(value)) throw bad("record");
  for (const field of ["timeUnixNano", "observedTimeUnixNano"]) {
    const time = value[field];
    if (typeof time !== "string" || !/^[0-9]{1,20}$/.test(time) || BigInt(time) > MAX_U64) {
      throw bad(field);
    }
  }
  if (typeof value["severityNumber"] !== "number" || !Number.isInteger(value["severityNumber"])) {
    throw bad("severityNumber");
  }
  if (typeof value["severityText"] !== "string") throw bad("severityText");
  if (!isObject(value["attributes"])) throw bad("attributes");
  if (typeof value["scope"] !== "string") throw bad("scope");
  for (const field of ["traceId", "spanId", "eventName"]) {
    if (value[field] !== undefined && typeof value[field] !== "string") throw bad(field);
  }
  if (!("body" in value)) throw bad("body");
  return value as unknown as LogRecordEntry;
}

/**
 * Says whether a value is a plain object.
 *
 * @param value - Any value.
 * @returns `true` for a non-null, non-array object.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * A value as text: a string as it is, `true`/`false`, a number in its
 * shortest form, arrays and objects as compact JSON.
 *
 * @param value - The value.
 * @returns The text, or `null` for a JSON `null`.
 */
export function valueText(value: RecordValue): string | null {
  if (value === null) return null;
  if (typeof value === "string") return value;
  if (typeof value === "boolean" || typeof value === "number") return String(value);
  return JSON.stringify(value);
}

/**
 * The text of a record's body; an absent body is empty.
 *
 * @param record - The record.
 * @returns The message text.
 */
export function bodyText(record: LogRecordEntry): string {
  return valueText(record.body) ?? "";
}

/**
 * The syslog severity (RFC 5424, 0 emergency to 7 debug) of an OTel
 * severity number.
 *
 * @param severityNumber - The OTel severity number.
 * @returns 7 for TRACE and DEBUG, 6 for INFO or unset, 4 for WARN, 3 for
 *   ERROR, 2 for FATAL.
 */
export function syslogSeverity(severityNumber: number): number {
  if (severityNumber >= 21) return 2;
  if (severityNumber >= 17) return 3;
  if (severityNumber >= 13) return 4;
  if (severityNumber >= 9 || severityNumber <= 0) return 6;
  return 7;
}

/**
 * The lower-case level name of a record: its severity text, else the name
 * of its severity number's range.
 *
 * @param record - The record.
 * @returns `trace`, `debug`, `info`, `warn`, `error`, `fatal`, the
 *   record's own text, or `unknown`.
 */
export function levelName(record: LogRecordEntry): string {
  if (record.severityText !== "") return record.severityText.toLowerCase();
  const n = record.severityNumber;
  if (n >= 21) return "fatal";
  if (n >= 17) return "error";
  if (n >= 13) return "warn";
  if (n >= 9) return "info";
  if (n >= 5) return "debug";
  if (n >= 1) return "trace";
  return "unknown";
}

/**
 * A record's time in nanoseconds: its own time, else when the host saw it.
 *
 * @param record - The record.
 * @returns Nanoseconds since the Unix epoch; `0n` when neither is set.
 */
export function recordTime(record: LogRecordEntry): bigint {
  const time = BigInt(record.timeUnixNano);
  return time === 0n ? BigInt(record.observedTimeUnixNano) : time;
}

/**
 * Seconds since the Unix epoch with millisecond precision, as Splunk HEC
 * and GELF take a timestamp.
 *
 * @param nanos - Nanoseconds since the Unix epoch.
 * @returns Seconds, with three decimals at most.
 */
export function epochSeconds(nanos: bigint): number {
  return Number(nanos / 1_000_000n) / 1000;
}

/**
 * The text of a resource attribute, when it is set and not empty.
 *
 * @param resource - The resource attributes.
 * @param key - The attribute.
 * @returns Its text, or `undefined`.
 */
function resourceText(resource: Record<string, RecordValue>, key: string): string | undefined {
  const value = resource[key];
  if (value === undefined) return undefined;
  const text = valueText(value);
  return text === null || text === "" ? undefined : text;
}

/**
 * A name made safe for a Loki label or structured metadata key: every
 * character (code point) outside `[A-Za-z0-9_]` becomes `_`, and a leading digit gets a
 * `_` before it.
 *
 * @param name - The attribute name.
 * @returns The label name; `_` for an empty name.
 */
export function lokiLabelName(name: string): string {
  let out = name.replace(/[^A-Za-z0-9_]/gu, "_");
  if (out === "" || /^[0-9]/.test(out)) out = `_${out}`;
  return out;
}

/** Options for {@link lokiPush}. */
export interface LokiOptions {
  /**
   * Attribute names to send as stream labels besides `service_name` and
   * `level`: each is looked up on the record, then on the resource. Keep
   * them few: each distinct value starts a stream.
   */
  labels?: readonly string[];
  /**
   * Whether to send the other attributes, the trace and span ids and the
   * scope as structured metadata (Loki 3 and later). Default `true`; with
   * `false` they are left out.
   */
  structuredMetadata?: boolean;
}

/** One Loki stream entry: time in nanoseconds, line and structured metadata. */
export type LokiValue = [string, string] | [string, string, Record<string, string>];

/** A Loki push request body (`POST /loki/api/v1/push`, JSON). */
export interface LokiPush {
  /** The streams, in order of their first record. */
  streams: { stream: Record<string, string>; values: LokiValue[] }[];
}

/**
 * Turns a records document into a Loki push request.
 *
 * Each record becomes one line (its body text) in the stream of its
 * labels: `service_name` from the resource, `level` from the record, and
 * any of `options.labels` the record or resource carries. The record's
 * other attributes, `trace_id`, `span_id` and `scope_name` go into
 * structured metadata, names made safe by {@link lokiLabelName}.
 *
 * @param doc - The parsed batch.
 * @param options - Labels and structured metadata.
 * @returns The push body; `JSON.stringify` it.
 */
export function lokiPush(doc: RecordsDocument, options: LokiOptions = {}): LokiPush {
  const extra = options.labels ?? [];
  const withMetadata = options.structuredMetadata ?? true;
  const streams = new Map<string, LokiPush["streams"][number]>();
  const service = resourceText(doc.resource, "service.name");
  for (const record of doc.records) {
    const labels: Record<string, string> = {};
    if (service !== undefined) labels["service_name"] = service;
    labels["level"] = levelName(record);
    const promoted = new Set<string>();
    for (const name of extra) {
      const value = record.attributes[name] ?? doc.resource[name];
      const text = value === undefined ? null : valueText(value);
      if (text === null || text === "") continue;
      labels[lokiLabelName(name)] = text;
      promoted.add(name);
    }
    const key = JSON.stringify(Object.entries(labels).sort(([a], [b]) => (a < b ? -1 : 1)));
    let stream = streams.get(key);
    if (stream === undefined) {
      stream = { stream: labels, values: [] };
      streams.set(key, stream);
    }
    const time = recordTime(record).toString();
    const line = bodyText(record);
    if (!withMetadata) {
      stream.values.push([time, line]);
      continue;
    }
    const metadata: Record<string, string> = {};
    for (const [name, value] of Object.entries(record.attributes)) {
      if (promoted.has(name)) continue;
      const text = valueText(value);
      if (text !== null) metadata[lokiLabelName(name)] = text;
    }
    if (record.traceId !== undefined) metadata["trace_id"] = record.traceId;
    if (record.spanId !== undefined) metadata["span_id"] = record.spanId;
    metadata["scope_name"] = record.scope;
    stream.values.push([time, line, metadata]);
  }
  return { streams: [...streams.values()] };
}

/** Options for {@link hecEvents}. */
export interface HecOptions {
  /** The index to write to; the token's default when absent. */
  index?: string;
  /** `host`; default the resource's `host.name`, else `service.instance.id`. */
  host?: string;
  /** `source`; default the resource's `service.name`. */
  source?: string;
  /** `sourcetype`; default `bookclerk:log`. */
  sourcetype?: string;
}

/** One Splunk HEC event (`POST /services/collector/event`). */
export interface HecEvent {
  /** Seconds since the Unix epoch, millisecond precision. */
  time: number;
  /** The host the event came from, when known. */
  host?: string;
  /** The event's source, when known. */
  source?: string;
  /** The event's source type. */
  sourcetype: string;
  /** The index, when chosen. */
  index?: string;
  /** The record's body text. */
  event: string;
  /** Indexed fields: severity, ids, scope and the record's attributes, as text. */
  fields: Record<string, string>;
}

/**
 * Turns a records document into Splunk HEC events, one per record.
 *
 * `fields` carries `severity` (the level name), `trace_id`, `span_id`,
 * `scope` and every attribute that is not `null`, each as text.
 *
 * @param doc - The parsed batch.
 * @param options - Index, host, source and source type.
 * @returns The events; send them `JSON.stringify`-ed and joined with
 *   newlines (see {@link hecBody}).
 */
export function hecEvents(doc: RecordsDocument, options: HecOptions = {}): HecEvent[] {
  const host =
    options.host ??
    resourceText(doc.resource, "host.name") ??
    resourceText(doc.resource, "service.instance.id");
  const source = options.source ?? resourceText(doc.resource, "service.name");
  const sourcetype = options.sourcetype ?? "bookclerk:log";
  return doc.records.map((record) => {
    const fields: Record<string, string> = {};
    for (const [name, value] of Object.entries(record.attributes)) {
      const text = valueText(value);
      if (text !== null) fields[name] = text;
    }
    fields["severity"] = levelName(record);
    if (record.traceId !== undefined) fields["trace_id"] = record.traceId;
    if (record.spanId !== undefined) fields["span_id"] = record.spanId;
    fields["scope"] = record.scope;
    const event: HecEvent = {
      time: epochSeconds(recordTime(record)),
      sourcetype,
      event: bodyText(record),
      fields,
    };
    if (host !== undefined) event.host = host;
    if (source !== undefined) event.source = source;
    if (options.index !== undefined) event.index = options.index;
    return event;
  });
}

/**
 * Joins HEC events into one request body, one JSON object per line.
 *
 * @param events - The events.
 * @returns The body.
 */
export function hecBody(events: readonly HecEvent[]): string {
  return events.map((event) => JSON.stringify(event)).join("\n");
}

/** Options for {@link syslogLine}. */
export interface SyslogOptions {
  /** Facility, 0 to 23; default 1 (user-level). */
  facility?: number;
  /** HOSTNAME; default the resource's `host.name`, else `service.instance.id`. */
  hostname?: string;
  /** APP-NAME; default the resource's `service.name`. */
  appName?: string;
  /** MSGID; default `-`. */
  msgid?: string;
  /** SD-ID of the structured data element; default `bookclerk@32473`. */
  structuredDataId?: string;
  /** Whether MSG starts with a byte order mark, marking it UTF-8; default `false`. */
  bom?: boolean;
  /** Longest message in bytes; default 8192, at least 480. */
  maxBytes?: number;
}

/** Default `SyslogOptions.maxBytes`, what RFC 5425 receivers should take. */
export const SYSLOG_DEFAULT_MAX_BYTES = 8192;

/** Smallest `SyslogOptions.maxBytes`: room for the header. */
export const SYSLOG_MIN_MAX_BYTES = 480;

/** Default SD-ID (32473 is the private enterprise number for documentation). */
export const SYSLOG_DEFAULT_SD_ID = "bookclerk@32473";

/**
 * Text cut to printable US-ASCII (33-126) and `max` characters, or `-`.
 *
 * @param text - The text.
 * @param max - Longest result.
 * @returns The header field.
 */
function headerField(text: string | undefined, max: number): string {
  const kept = (text ?? "").replace(/[^\x21-\x7e]/gu, "").slice(0, max);
  return kept === "" ? "-" : kept;
}

/**
 * An SD-NAME: printable US-ASCII except `=`, space, `]` and `"`, at most
 * 32 characters; others become `_`.
 *
 * @param name - The name.
 * @returns The SD-NAME; `_` for an empty name.
 */
export function syslogSdName(name: string): string {
  const out = name.replace(/[^\x21-\x7e]|[= \]"]/gu, "_").slice(0, 32);
  return out === "" ? "_" : out;
}

/**
 * Escapes a PARAM-VALUE: `"`, `\` and `]` get a backslash.
 *
 * @param value - The value.
 * @returns The escaped value.
 */
function sdValue(value: string): string {
  return value.replace(/["\\\]]/g, (c) => `\\${c}`);
}

/**
 * An RFC 3339 UTC time with microseconds, as RFC 5424 takes it.
 *
 * @param nanos - Nanoseconds since the Unix epoch.
 * @returns `YYYY-MM-DDTHH:MM:SS.ffffffZ`.
 */
export function syslogTimestamp(nanos: bigint): string {
  const millis = nanos / 1_000_000n;
  const micros = (nanos / 1000n) % 1_000_000n;
  const iso = new Date(Number(millis)).toISOString();
  return `${iso.slice(0, 19)}.${micros.toString().padStart(6, "0")}Z`;
}

/**
 * Formats one record as an RFC 5424 syslog message.
 *
 * `<PRI>1 TIMESTAMP HOSTNAME APP-NAME - MSGID [SD] MSG`: PRI from the
 * facility and {@link syslogSeverity}; one structured data element with
 * `trace_id`, `span_id`, `scope` and each attribute (names made safe by
 * {@link syslogSdName}); MSG the body text. A message longer than
 * `maxBytes` loses the end of MSG, then the structured data if the header
 * alone is too long for it.
 *
 * @param record - The record.
 * @param resource - The batch's resource attributes.
 * @param options - Facility, header fields and limits.
 * @returns The message, without framing (see {@link syslogFrame}).
 * @throws RangeError when `facility` is not 0 to 23 or `maxBytes` is below
 *   {@link SYSLOG_MIN_MAX_BYTES}.
 */
export function syslogLine(
  record: LogRecordEntry,
  resource: Record<string, RecordValue>,
  options: SyslogOptions = {},
): string {
  const facility = options.facility ?? 1;
  if (!Number.isInteger(facility) || facility < 0 || facility > 23) {
    throw new RangeError("syslog: facility must be 0 to 23");
  }
  const maxBytes = options.maxBytes ?? SYSLOG_DEFAULT_MAX_BYTES;
  if (!Number.isInteger(maxBytes) || maxBytes < SYSLOG_MIN_MAX_BYTES) {
    throw new RangeError(`syslog: maxBytes must be at least ${SYSLOG_MIN_MAX_BYTES}`);
  }
  const pri = facility * 8 + syslogSeverity(record.severityNumber);
  const time = recordTime(record);
  const hostname = headerField(
    options.hostname ??
      resourceText(resource, "host.name") ??
      resourceText(resource, "service.instance.id"),
    255,
  );
  const appName = headerField(options.appName ?? resourceText(resource, "service.name"), 48);
  const msgid = headerField(options.msgid, 32);
  const header = `<${pri}>1 ${time === 0n ? "-" : syslogTimestamp(time)} ${hostname} ${appName} - ${msgid}`;
  const params: string[] = [];
  if (record.traceId !== undefined) params.push(`trace_id="${sdValue(record.traceId)}"`);
  if (record.spanId !== undefined) params.push(`span_id="${sdValue(record.spanId)}"`);
  params.push(`scope="${sdValue(record.scope)}"`);
  for (const [name, value] of Object.entries(record.attributes)) {
    const text = valueText(value);
    if (text !== null) params.push(`${syslogSdName(name)}="${sdValue(text)}"`);
  }
  let sd = `[${syslogSdName(options.structuredDataId ?? SYSLOG_DEFAULT_SD_ID)} ${params.join(" ")}]`;
  if (byteLength(`${header} ${sd} `) > maxBytes) sd = "-";
  const head = `${header} ${sd} `;
  const message = `${options.bom === true ? "﻿" : ""}${bodyText(record)}`;
  return head + cutUtf8(message, maxBytes - byteLength(head));
}

/**
 * Frames a syslog message for a stream (RFC 6587 octet counting, as RFC
 * 5425 requires over TLS): its length in bytes, a space, the message.
 *
 * @param line - The message.
 * @returns The framed bytes.
 */
export function syslogFrame(line: string): Uint8Array {
  const message = ENCODER.encode(line);
  const prefix = ENCODER.encode(`${message.length} `);
  const out = new Uint8Array(prefix.length + message.length);
  out.set(prefix);
  out.set(message, prefix.length);
  return out;
}

/** Options for {@link gelfMessage}. */
export interface GelfOptions {
  /** `host`; default the resource's `host.name`, then `service.instance.id`, then `service.name`, then `bookclerk`. */
  host?: string;
}

/** A GELF 1.1 message; additional fields start with `_`. */
export type GelfMessage = {
  /** Always `1.1`. */
  version: "1.1";
  /** The host the message came from. */
  host: string;
  /** The body's first line (without a trailing carriage return), or `-` when empty. */
  short_message: string;
  /** The whole body, when it has more than one line. */
  full_message?: string;
  /** Seconds since the Unix epoch, millisecond precision. */
  timestamp: number;
  /** Syslog severity, 0 to 7. */
  level: number;
} & { [field: `_${string}`]: string | number };

/**
 * A GELF additional field name for an attribute: characters outside
 * `[A-Za-z0-9_.-]` become `_`; `id` (GELF reserves `_id`) becomes `id_`.
 *
 * @param name - The attribute name.
 * @returns The field name with its leading `_`.
 */
export function gelfFieldName(name: string): `_${string}` {
  let out = name.replace(/[^A-Za-z0-9_.-]/gu, "_");
  if (out === "id") out = "id_";
  return `_${out}`;
}

/**
 * Formats one record as a GELF 1.1 message.
 *
 * Additional fields: `_trace_id`, `_span_id`, `_scope`, `_severity` (the
 * level name) and each attribute, numbers as numbers and anything else as
 * text ({@link gelfFieldName} names them).
 *
 * @param record - The record.
 * @param resource - The batch's resource attributes.
 * @param options - The host name.
 * @returns The message; `JSON.stringify` it.
 */
export function gelfMessage(
  record: LogRecordEntry,
  resource: Record<string, RecordValue>,
  options: GelfOptions = {},
): GelfMessage {
  const body = bodyText(record);
  const newline = body.indexOf("\n");
  const line = newline === -1 ? body : body.slice(0, newline);
  const first = line.endsWith("\r") ? line.slice(0, -1) : line;
  const message: GelfMessage = {
    version: "1.1",
    host:
      options.host ??
      resourceText(resource, "host.name") ??
      resourceText(resource, "service.instance.id") ??
      resourceText(resource, "service.name") ??
      "bookclerk",
    short_message: first === "" ? "-" : first,
    timestamp: epochSeconds(recordTime(record)),
    level: syslogSeverity(record.severityNumber),
  };
  if (newline !== -1) message.full_message = body;
  for (const [name, value] of Object.entries(record.attributes)) {
    if (value === null) continue;
    message[gelfFieldName(name)] =
      typeof value === "number" && Number.isFinite(value) ? value : (valueText(value) ?? "");
  }
  message["_severity"] = levelName(record);
  if (record.traceId !== undefined) message["_trace_id"] = record.traceId;
  if (record.spanId !== undefined) message["_span_id"] = record.spanId;
  message["_scope"] = record.scope;
  return message;
}

/**
 * Bytes of `text` in UTF-8.
 *
 * @param text - The text.
 * @returns Its length in bytes.
 */
function byteLength(text: string): number {
  return ENCODER.encode(text).length;
}

/**
 * Cuts `text` to at most `max` UTF-8 bytes on a character boundary.
 *
 * @param text - The text.
 * @param max - Most bytes kept; zero or less keeps nothing.
 * @returns The text, cut if it was too long.
 */
function cutUtf8(text: string, max: number): string {
  const bytes = ENCODER.encode(text);
  if (bytes.length <= max) return text;
  if (max <= 0) return "";
  let end = max;
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end--;
  return UTF8.decode(bytes.subarray(0, end));
}
