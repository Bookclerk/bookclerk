/**
 * A small, forgiving XML reader for podcast feeds.
 *
 * Feeds are written by hundreds of tools and many are not well-formed XML,
 * so this reads what it can instead of refusing: a stray `&` is text, a
 * closing tag with no opening one is skipped, and an element left open is
 * closed with its parent. It never expands a declared entity and never
 * reads anything outside the text it is given.
 *
 * Sans IO: a function over one string, driven the same way by the guest and
 * by its fuzz tests.
 */

/** Deepest nesting followed; elements below it are skipped with their text. */
const MAX_DEPTH = 32;

/** Most attributes read from one tag. */
const MAX_ATTRIBUTES = 64;

/** Most characters of a tag read for attributes. */
const MAX_TAG = 16_384;

/** Entities XML declares, and the few HTML ones feeds use anyway. */
const ENTITIES: Readonly<Record<string, string>> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: " ",
  ndash: "–",
  mdash: "—",
  hellip: "…",
  lsquo: "‘",
  rsquo: "’",
  ldquo: "“",
  rdquo: "”",
  copy: "©",
  reg: "®",
  trade: "™",
};

/** What a document says, in order. */
export interface XmlHandler {
  /**
   * An element opens.
   *
   * @param name - Its name in lower case, with the prefix the known
   *   namespace of its own prefix has (`itunes:author`).
   * @param attributes - Its attributes, by lower-case name.
   */
  open(name: string, attributes: ReadonlyMap<string, string>): void;
  /**
   * Text inside the innermost open element.
   *
   * @param text - The text, with entities resolved.
   */
  text(text: string): void;
  /**
   * The innermost open element closes.
   *
   * @param name - Its name, as it opened.
   */
  close(name: string): void;
}

/**
 * Resolves character references and the entities in {@link ENTITIES};
 * anything else that starts with `&` stays as written.
 *
 * @param raw - Text as the document holds it.
 * @returns The text it stands for.
 */
export function unescapeXml(raw: string): string {
  if (!raw.includes("&")) return raw;
  return raw.replace(/&(#x[0-9a-f]{1,6}|#[0-9]{1,7}|[a-z]{2,8});/gi, (whole, name: string) => {
    if (name.startsWith("#")) {
      const hex = name[1] === "x" || name[1] === "X";
      const code = Number.parseInt(name.slice(hex ? 2 : 1), hex ? 16 : 10);
      const sound = code >= 0x20 || code === 9 || code === 10 || code === 13;
      const surrogate = code >= 0xd800 && code <= 0xdfff;
      return sound && !surrogate && code <= 0x10ffff ? String.fromCodePoint(code) : "";
    }
    return ENTITIES[name.toLowerCase()] ?? whole;
  });
}

/** One attribute: a name, and a value in quotes or bare. */
const ATTRIBUTE = /([^\s=/>"']+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))/g;

/**
 * The attributes of a tag.
 *
 * @param raw - What follows the tag's name.
 * @returns The first value of each, by lower-case name.
 */
function attributesOf(raw: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const match of raw.matchAll(ATTRIBUTE)) {
    if (out.size >= MAX_ATTRIBUTES) break;
    const name = (match[1] ?? "").toLowerCase();
    const value = match[2] ?? match[3] ?? match[4] ?? "";
    if (!out.has(name)) out.set(name, unescapeXml(value));
  }
  return out;
}

/**
 * Where a tag ends: the first `>` outside quotes.
 *
 * @param xml - The document.
 * @param from - Where the tag starts.
 * @returns The index of its `>`, or -1 when it has none. A quote that is
 *   never closed does not hide the end.
 */
function tagEnd(xml: string, from: number): number {
  const plain = xml.indexOf(">", from);
  if (plain < 0) return -1;
  let quote = "";
  for (let at = from; at < xml.length && at - from < 65_536; at += 1) {
    const c = xml.charAt(at);
    if (quote !== "") {
      if (c === quote) quote = "";
    } else if (c === '"' || c === "'") {
      quote = c;
    } else if (c === ">") {
      return at;
    }
  }
  return plain;
}

/**
 * Reads a document, telling `handler` what it says in order. Every element
 * that opens is closed before this returns.
 *
 * @param xml - The document.
 * @param namespaces - The prefix each known namespace is reported under, by
 *   its lower-case address without a trailing slash.
 * @param handler - Told each element and text.
 */
export function readXml(
  xml: string,
  namespaces: ReadonlyMap<string, string>,
  handler: XmlHandler,
): void {
  const open: string[] = [];
  const prefixes = new Map<string, string>();
  /** Elements open below {@link MAX_DEPTH}, whose content is skipped. */
  let skipped = 0;

  const named = (raw: string): string => {
    const name = raw.toLowerCase();
    const colon = name.indexOf(":");
    if (colon <= 0) return name;
    const known = prefixes.get(name.slice(0, colon));
    return known === undefined ? name : `${known}:${name.slice(colon + 1)}`;
  };
  const say = (text: string): void => {
    if (skipped === 0 && open.length > 0 && text !== "") handler.text(text);
  };

  let at = 0;
  while (at < xml.length) {
    const tag = xml.indexOf("<", at);
    if (tag < 0) {
      say(unescapeXml(xml.slice(at)));
      break;
    }
    if (tag > at) say(unescapeXml(xml.slice(at, tag)));
    if (xml.startsWith("<![CDATA[", tag)) {
      const end = xml.indexOf("]]>", tag + 9);
      say(xml.slice(tag + 9, end < 0 ? undefined : end));
      if (end < 0) break;
      at = end + 3;
      continue;
    }
    if (xml.startsWith("<!--", tag)) {
      const end = xml.indexOf("-->", tag + 4);
      if (end < 0) break;
      at = end + 3;
      continue;
    }
    const next = xml.charAt(tag + 1);
    if (next === "?" || next === "!") {
      const end = xml.indexOf(">", tag);
      if (end < 0) break;
      at = end + 1;
      continue;
    }
    if (!/[A-Za-z_/]/.test(next)) {
      // A bare `<` in text.
      say("<");
      at = tag + 1;
      continue;
    }
    const end = tagEnd(xml, tag + 1);
    if (end < 0) break;
    at = end + 1;
    if (next === "/") {
      const name = named(xml.slice(tag + 2, end).trim());
      if (skipped > 0) {
        skipped -= 1;
        continue;
      }
      const from = open.lastIndexOf(name);
      while (from >= 0 && open.length > from) handler.close(open.pop() as string);
      continue;
    }
    const selfClosing = xml.charAt(end - 1) === "/";
    const inside = xml.slice(tag + 1, selfClosing ? end - 1 : end);
    const raw = /^[^\s/>]+/.exec(inside)?.[0] ?? "";
    if (skipped > 0 || open.length >= MAX_DEPTH) {
      if (!selfClosing) skipped += 1;
      continue;
    }
    const attributes = attributesOf(inside.slice(raw.length, raw.length + MAX_TAG));
    for (const [key, value] of attributes) {
      if (!key.startsWith("xmlns:")) continue;
      const known = namespaces.get(value.trim().toLowerCase().replace(/\/+$/, ""));
      if (known !== undefined) prefixes.set(key.slice(6), known);
    }
    const name = named(raw);
    handler.open(name, attributes);
    if (selfClosing) handler.close(name);
    else open.push(name);
  }
  while (open.length > 0) handler.close(open.pop() as string);
}
