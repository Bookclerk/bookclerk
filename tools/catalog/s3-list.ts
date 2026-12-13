// The reply to an S3 ListObjectsV2 request, parsed sans-IO
// (docs/contributing/fuzzing.md lists it as a boundary).
//
// The catalog only needs the keys and the continuation token, so this
// reads those three elements and nothing else. The reply comes from the
// storage service over the network, so it is bounded and checked like
// any other outside input.

/** Largest reply read, in bytes: 1,000 keys of up to 1,024 bytes fit with room. */
export const MAX_LIST_BYTES = 4 * 1024 * 1024;

/** Most keys in one page (S3's and B2's maximum). */
export const MAX_LIST_KEYS = 1000;

/** Longest key, in bytes (S3's limit). */
export const MAX_KEY_BYTES = 1024;

/** One page of a listing. */
export interface ListPage {
  /** The keys, in the order the reply gave them. */
  readonly keys: string[];
  /** The token for the next page; absent on the last one. */
  readonly cursor?: string;
}

/** The five predefined XML entities. */
const ENTITIES: Readonly<Record<string, string>> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
};

/**
 * Decodes an element's text: the predefined entities and numeric
 * character references.
 *
 * @param text - Raw element text.
 * @returns The decoded text, or undefined when it holds a bare `&`, an
 *   unknown entity, a reference outside Unicode, or a `<`.
 */
export function decodeXmlText(text: string): string | undefined {
  if (text.includes("<")) return undefined;
  let out = "";
  let at = 0;
  for (;;) {
    const amp = text.indexOf("&", at);
    if (amp < 0) return out + text.slice(at);
    out += text.slice(at, amp);
    const semi = text.indexOf(";", amp);
    if (semi < 0 || semi - amp > 10) return undefined;
    const name = text.slice(amp + 1, semi);
    let value: string | undefined;
    const numeric = /^#(?:x([0-9A-Fa-f]{1,6})|([0-9]{1,7}))$/.exec(name);
    if (numeric !== null) {
      const code = numeric[1] !== undefined ? parseInt(numeric[1], 16) : Number(numeric[2]);
      if (code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff) || code === 0) return undefined;
      value = String.fromCodePoint(code);
    } else value = ENTITIES[name];
    if (value === undefined) return undefined;
    out += value;
    at = semi + 1;
  }
}

/**
 * The text of every element with a name, in order. Elements must not
 * nest inside themselves, which holds for the three read here.
 *
 * @param xml - The document.
 * @param name - Element name.
 * @returns Each element's decoded text, or undefined when one is malformed.
 */
function elements(xml: string, name: string): string[] | undefined {
  const open = `<${name}>`;
  const close = `</${name}>`;
  const out: string[] = [];
  let at = 0;
  for (;;) {
    const start = xml.indexOf(open, at);
    if (start < 0) return out;
    const end = xml.indexOf(close, start + open.length);
    if (end < 0) return undefined;
    const text = decodeXmlText(xml.slice(start + open.length, end));
    if (text === undefined) return undefined;
    out.push(text);
    at = end + close.length;
  }
}

/**
 * Parses a ListObjectsV2 reply.
 *
 * @param bytes - The reply body, untrusted.
 * @returns The page, or undefined when the reply is too long, is not
 *   UTF-8, is not a ListBucketResult, has more than MAX_LIST_KEYS keys or a
 *   key longer than MAX_KEY_BYTES, or says it is truncated without a token.
 */
export function parseListObjects(bytes: Uint8Array): ListPage | undefined {
  if (bytes.length > MAX_LIST_BYTES) return undefined;
  let xml: string;
  try {
    xml = new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(bytes);
  } catch {
    return undefined;
  }
  if (!/<ListBucketResult[\s>]/.test(xml)) return undefined;
  const keys = elements(xml, "Key");
  const truncated = elements(xml, "IsTruncated");
  const tokens = elements(xml, "NextContinuationToken");
  if (keys === undefined || truncated === undefined || tokens === undefined) return undefined;
  if (keys.length > MAX_LIST_KEYS) return undefined;
  const encoder = new TextEncoder();
  if (keys.some((k) => k.length === 0 || encoder.encode(k).length > MAX_KEY_BYTES))
    return undefined;
  if (truncated.length > 1 || tokens.length > 1) return undefined;
  const more = truncated[0] === "true";
  if (truncated[0] !== undefined && !more && truncated[0] !== "false") return undefined;
  const token = tokens[0];
  if (more && (token === undefined || token.length === 0 || token.length > MAX_KEY_BYTES))
    return undefined;
  return more && token !== undefined ? { keys, cursor: token } : { keys };
}

/**
 * Escapes text for an XML element (tests and the fuzz oracle build replies
 * with it).
 *
 * @param text - The text.
 * @returns The escaped text.
 */
export function escapeXmlText(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}
