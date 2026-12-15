/**
 * A test-only protobuf reader and writer, written apart from
 * `src/resource.ts` so the tests check it against an independent
 * implementation: a message is a list of `[field, value]` where a value is
 * a number (varint), bytes, or a nested message.
 */

/** A decoded message: fields in order. */
export type Message = [number, Uint8Array][];

/**
 * Encodes a varint.
 *
 * @param n - The value.
 * @returns Its bytes.
 */
function varint(n: number): number[] {
  const out: number[] = [];
  for (let v = BigInt(n); ; v >>= 7n) {
    const low = Number(v & 0x7fn);
    if (v < 0x80n) {
      out.push(low);
      return out;
    }
    out.push(low | 0x80);
  }
}

/**
 * Encodes a message of length-delimited fields.
 *
 * @param fields - `[number, payload]` pairs; a string payload is UTF-8.
 * @returns The bytes.
 */
export function encode(fields: [number, Uint8Array | string][]): Uint8Array {
  const out: number[] = [];
  for (const [number, payload] of fields) {
    const bytes = typeof payload === "string" ? new TextEncoder().encode(payload) : payload;
    out.push(...varint((number << 3) | 2), ...varint(bytes.length), ...bytes);
  }
  return new Uint8Array(out);
}

/**
 * Decodes a message's length-delimited fields (other wire types are
 * skipped).
 *
 * @param bytes - The message.
 * @returns Its length-delimited fields.
 */
export function decode(bytes: Uint8Array): Message {
  const out: Message = [];
  let at = 0;
  const read = (): number => {
    let shift = 0n;
    let value = 0n;
    for (;;) {
      const byte = bytes[at++];
      if (byte === undefined) throw new Error("truncated");
      value |= BigInt(byte & 0x7f) << shift;
      if ((byte & 0x80) === 0) return Number(value);
      shift += 7n;
    }
  };
  while (at < bytes.length) {
    const tag = read();
    const wire = tag & 7;
    if (wire === 0) read();
    else if (wire === 1) at += 8;
    else if (wire === 5) at += 4;
    else {
      const length = read();
      out.push([tag >> 3, bytes.subarray(at, at + length)]);
      at += length;
    }
  }
  return out;
}

/**
 * A string attribute, as a `KeyValue` message.
 *
 * @param key - Its key.
 * @param value - Its string value.
 * @returns The bytes.
 */
export function attribute(key: string, value: string): Uint8Array {
  return encode([
    [1, key],
    [2, encode([[1, value]])],
  ]);
}

/**
 * Every resource's attributes in an export request, merging repeated
 * `Resource` fields as protobuf does.
 *
 * @param request - The export request.
 * @returns One list of `[key, value]` per resource entry.
 */
export function resourceAttributes(request: Uint8Array): [string, string][][] {
  const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
  return decode(request)
    .filter(([number]) => number === 1)
    .map(([, entry]) =>
      decode(entry)
        .filter(([number]) => number === 1)
        .flatMap(([, resource]) =>
          decode(resource)
            .filter(([number]) => number === 1)
            .map(([, kv]) => {
              const fields = decode(kv);
              const key = fields.find(([n]) => n === 1)?.[1] ?? new Uint8Array();
              const any = fields.find(([n]) => n === 2)?.[1] ?? new Uint8Array();
              const value = decode(any).find(([n]) => n === 1)?.[1] ?? new Uint8Array();
              return [text(key), text(value)] as [string, string];
            }),
        ),
    );
}
