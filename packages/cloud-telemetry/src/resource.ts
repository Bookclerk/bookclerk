/**
 * Adds OTel resource attributes to a host-encoded OTLP protobuf export
 * request, without decoding the rest of it.
 *
 * Some platforms file data by resource attributes the host does not send:
 * Google's Telemetry API reads `gcp.project_id`, `cloud.region` and
 * `service.instance.id`; Azure Monitor's Application Insights reads
 * `microsoft.applicationId`. Every export request (`ExportLogsServiceRequest`,
 * `ExportTraceServiceRequest`, `ExportMetricsServiceRequest`) holds its
 * `ResourceLogs` / `ResourceSpans` / `ResourceMetrics` in field 1, and each
 * of those holds its `Resource` in field 1, whose attributes are field 1
 * too. Protobuf merges an embedded message that appears twice, so appending
 * one more `Resource` holding only the new attributes to each entry adds
 * them; attributes the resource already has are left out, so nothing is
 * sent twice.
 *
 * Sans-IO over a byte slice. The body is the host's own encoding, but it is
 * read defensively: anything that does not parse is a {@link ProtobufError}.
 *
 * @module
 */

/** A body that is not the protobuf this module expects. */
export class ProtobufError extends Error {
  override readonly name = "ProtobufError";
}

/** One field as read: its number, wire type and where its bytes are. */
interface Field {
  /** Field number. */
  number: number;
  /** Wire type (0 varint, 1 fixed64, 2 length-delimited, 5 fixed32). */
  wire: number;
  /** Where the whole field starts (its tag). */
  start: number;
  /** Where a length-delimited field's payload starts. */
  payload: number;
  /** Where the field ends. */
  end: number;
}

/** Most bytes a varint this module reads may take. */
const MAX_VARINT_BYTES = 10;

/**
 * Reads a varint.
 *
 * @param bytes - The buffer.
 * @param at - Where it starts.
 * @returns The value (at most 2^53 - 1) and where the next byte is.
 * @throws {ProtobufError} When it runs off the end or past 2^53 - 1.
 */
function readVarint(bytes: Uint8Array, at: number): [number, number] {
  let value = 0;
  let scale = 1;
  for (let i = 0; i < MAX_VARINT_BYTES; i++) {
    const byte = bytes[at + i];
    if (byte === undefined) throw new ProtobufError("varint runs off the end");
    value += (byte & 0x7f) * scale;
    if (!Number.isSafeInteger(value)) throw new ProtobufError("varint is too large");
    if ((byte & 0x80) === 0) return [value, at + i + 1];
    scale *= 128;
  }
  throw new ProtobufError("varint is too long");
}

/**
 * Splits a message into its fields.
 *
 * @param bytes - The message.
 * @returns Its fields in order.
 * @throws {ProtobufError} When a field is malformed or runs off the end.
 */
function fields(bytes: Uint8Array): Field[] {
  const out: Field[] = [];
  let at = 0;
  while (at < bytes.length) {
    const start = at;
    const [tag, afterTag] = readVarint(bytes, at);
    const number = Math.floor(tag / 8);
    const wire = tag % 8;
    if (number === 0) throw new ProtobufError("field number 0");
    let payload = afterTag;
    let end: number;
    switch (wire) {
      case 0:
        end = readVarint(bytes, afterTag)[1];
        break;
      case 1:
        end = afterTag + 8;
        break;
      case 2: {
        const [length, afterLength] = readVarint(bytes, afterTag);
        payload = afterLength;
        end = afterLength + length;
        break;
      }
      case 5:
        end = afterTag + 4;
        break;
      default:
        throw new ProtobufError(`wire type ${wire} is not supported`);
    }
    if (end > bytes.length) throw new ProtobufError("field runs off the end");
    out.push({ number, wire, start, payload, end });
    at = end;
  }
  return out;
}

/**
 * Encodes a varint.
 *
 * @param value - A non-negative safe integer.
 * @returns Its bytes.
 */
function varint(value: number): number[] {
  const out: number[] = [];
  let rest = value;
  while (rest >= 0x80) {
    out.push((rest % 0x80) | 0x80);
    rest = Math.floor(rest / 0x80);
  }
  out.push(rest);
  return out;
}

/**
 * Encodes a length-delimited field.
 *
 * @param number - The field number.
 * @param payload - Its payload.
 * @returns The field's bytes.
 */
function delimited(number: number, payload: Uint8Array): Uint8Array {
  const head = [...varint(number * 8 + 2), ...varint(payload.length)];
  const out = new Uint8Array(head.length + payload.length);
  out.set(head);
  out.set(payload, head.length);
  return out;
}

/**
 * Joins byte arrays.
 *
 * @param parts - The parts.
 * @returns One array.
 */
function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/** Shared encoder for text. */
const ENCODER = new TextEncoder();

/**
 * Encodes one string attribute as a `KeyValue`.
 *
 * @param key - The attribute's key.
 * @param value - Its string value.
 * @returns The `KeyValue` message.
 */
function keyValue(key: string, value: string): Uint8Array {
  // KeyValue { key = 1; value = 2 (AnyValue { string_value = 1 }) }.
  return concat([
    delimited(1, ENCODER.encode(key)),
    delimited(2, delimited(1, ENCODER.encode(value))),
  ]);
}

/**
 * The attribute keys a `Resource` message already holds.
 *
 * @param resource - The `Resource` message.
 * @returns Its attributes' keys.
 * @throws {ProtobufError} When it does not parse.
 */
function resourceKeys(resource: Uint8Array): Set<string> {
  const keys = new Set<string>();
  const decoder = new TextDecoder();
  for (const attribute of fields(resource)) {
    if (attribute.number !== 1 || attribute.wire !== 2) continue;
    const kv = resource.subarray(attribute.payload, attribute.end);
    for (const part of fields(kv)) {
      if (part.number === 1 && part.wire === 2) {
        keys.add(decoder.decode(kv.subarray(part.payload, part.end)));
      }
    }
  }
  return keys;
}

/**
 * Adds resource attributes to every resource in an export request.
 *
 * @param body - The export request.
 * @param attributes - `[key, value]` string attributes, each added to a
 *   resource that does not already have that key.
 * @returns The new request; `body` itself when it holds no resource.
 * @throws {ProtobufError} When the request does not parse.
 */
export function withResourceAttributes(
  body: Uint8Array,
  attributes: readonly (readonly [string, string])[],
): Uint8Array {
  const parts: Uint8Array[] = [];
  let changed = false;
  for (const entry of fields(body)) {
    if (entry.number !== 1 || entry.wire !== 2) {
      parts.push(body.subarray(entry.start, entry.end));
      continue;
    }
    const inner = body.subarray(entry.payload, entry.end);
    const present = new Set<string>();
    for (const field of fields(inner)) {
      if (field.number === 1 && field.wire === 2) {
        for (const key of resourceKeys(inner.subarray(field.payload, field.end))) present.add(key);
      }
    }
    const added = attributes
      .filter(([key]) => !present.has(key))
      .map(([key, value]) => delimited(1, keyValue(key, value)));
    if (added.length === 0) {
      parts.push(body.subarray(entry.start, entry.end));
      continue;
    }
    changed = true;
    parts.push(delimited(1, concat([inner, delimited(1, concat(added))])));
  }
  return changed ? concat(parts) : body;
}
