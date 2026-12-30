// A small, forgiving XML reader for podcast feeds
// (docs/adr/global-catalog.md#feed-checks).
//
// Feeds are written by hundreds of tools and many are not well-formed, so
// this reads what it can instead of refusing: a stray `&` is text, a
// closing tag with no opening one is skipped, and an element left open is
// closed with its parent. It never expands a declared entity, and its time
// grows with the length of the text whatever the text holds. Sans-IO: a
// function over one string.

/** Deepest nesting followed; elements below it are skipped with their text. */
const MAX_DEPTH = 32;

/** Most attributes read from one tag. */
const MAX_ATTRIBUTES = 64;

/** Characters of a tag looked at for its end and its attributes. */
const MAX_TAG = 16_384;

/** Entities XML declares, and the few HTML ones feeds use anyway. */
const ENTITIES: ReadonlyMap<string, string> = new Map([
  ["amp", "&"],
  ["lt", "<"],
  ["gt", ">"],
  ["quot", '"'],
  ["apos", "'"],
  ["nbsp", " "],
  ["ndash", "–"],
  ["mdash", "—"],
  ["hellip", "…"],
  ["lsquo", "‘"],
  ["rsquo", "’"],
  ["ldquo", "“"],
  ["rdquo", "”"],
  ["copy", "©"],
  ["reg", "®"],
  ["trade", "™"],
  ["eacute", "é"],
  ["egrave", "è"],
  ["aacute", "á"],
  ["iacute", "í"],
  ["oacute", "ó"],
  ["uacute", "ú"],
  ["ntilde", "ñ"],
  ["auml", "ä"],
  ["ouml", "ö"],
  ["uuml", "ü"],
  ["szlig", "ß"],
]);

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
   * @param unfinished - Whether only the document's end closes it, so that
   *   some of it may be missing.
   */
  close(unfinished: boolean): void;
}

/**
 * Resolves character references and the entities in ENTITIES; anything
 * else that starts with `&` stays as written.
 *
 * @param raw - Text as the document holds it.
 * @returns The text it stands for.
 */
export function unescapeXml(raw: string): string {
  if (!raw.includes("&")) return raw;
  return raw.replace(/&(#x[0-9a-f]{1,6}|#[0-9]{1,7}|[a-z]{2,8});/gi, (whole, name: string) => {
    if (!name.startsWith("#"))
      return ENTITIES.get(name) ?? ENTITIES.get(name.toLowerCase()) ?? whole;
    const hex = /^#x/i.test(name);
    const code = Number.parseInt(name.slice(hex ? 2 : 1), hex ? 16 : 10);
    const printable = code >= 0x20 || code === 9 || code === 10 || code === 13;
    const surrogate = code >= 0xd800 && code <= 0xdfff;
    return printable && !surrogate && code <= 0x10ffff ? String.fromCodePoint(code) : "";
  });
}

/**
 * Whether a character is white space in XML.
 *
 * @param c - The character, or an empty text past the end.
 * @returns True when it is.
 */
function isSpace(c: string): boolean {
  return c === " " || c === "\n" || c === "\t" || c === "\r";
}

/**
 * The attributes of a tag, read in one pass.
 *
 * @param raw - What follows the tag's name.
 * @returns The first value of each, by lower-case name.
 */
function attributesOf(raw: string): Map<string, string> {
  const out = new Map<string, string>();
  let at = 0;
  while (at < raw.length && out.size < MAX_ATTRIBUTES) {
    while (at < raw.length && (isSpace(raw.charAt(at)) || raw.charAt(at) === "/")) at++;
    const start = at;
    while (at < raw.length && !isSpace(raw.charAt(at)) && raw.charAt(at) !== "=") at++;
    const name = raw.slice(start, at).toLowerCase();
    while (isSpace(raw.charAt(at))) at++;
    // A name alone is no attribute; reading goes on after it.
    if (raw.charAt(at) !== "=") continue;
    at++;
    while (isSpace(raw.charAt(at))) at++;
    const quote = raw.charAt(at);
    let value: string;
    if (quote === '"' || quote === "'") {
      const end = raw.indexOf(quote, at + 1);
      value = raw.slice(at + 1, end < 0 ? undefined : end);
      at = end < 0 ? raw.length : end + 1;
    } else {
      const from = at;
      while (at < raw.length && !isSpace(raw.charAt(at))) at++;
      value = raw.slice(from, at);
    }
    if (name !== "" && !out.has(name)) out.set(name, unescapeXml(value));
  }
  return out;
}

/**
 * Where a tag ends: the first `>` outside quotes.
 *
 * @param xml - The document.
 * @param from - Where the tag starts.
 * @returns The index of its `>`, or -1 when it has none. A quote that is
 *   not closed within MAX_TAG characters does not hide the end.
 */
function tagEnd(xml: string, from: number): number {
  let quote = "";
  const last = Math.min(xml.length, from + MAX_TAG);
  for (let at = from; at < last; at++) {
    const c = xml.charAt(at);
    if (quote !== "") {
      if (c === quote) quote = "";
    } else if (c === '"' || c === "'") {
      quote = c;
    } else if (c === ">") {
      return at;
    }
  }
  return xml.indexOf(">", from);
}

/**
 * Reads a document, telling the handler what it says in order. Every
 * element that opens is closed before this returns.
 *
 * @param xml - The document.
 * @param namespaces - The prefix each known namespace is reported under, by
 *   its lower-case address without a slash at the end.
 * @param handler - Told each element and text.
 */
export function readXml(
  xml: string,
  namespaces: ReadonlyMap<string, string>,
  handler: XmlHandler,
): void {
  const open: string[] = [];
  const prefixes = new Map<string, string>();
  /** Elements open below MAX_DEPTH, whose content is skipped. */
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
    const next = xml.charAt(tag + 1);
    if (next === "?" || next === "!") {
      const comment = xml.startsWith("<!--", tag);
      const end = comment ? xml.indexOf("-->", tag + 4) : xml.indexOf(">", tag);
      if (end < 0) break;
      at = end + (comment ? 3 : 1);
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
      if (skipped > 0) {
        skipped--;
        continue;
      }
      const from = open.lastIndexOf(named(xml.slice(tag + 2, Math.min(end, tag + MAX_TAG)).trim()));
      while (from >= 0 && open.length > from) {
        open.pop();
        handler.close(false);
      }
      continue;
    }
    const selfClosing = xml.charAt(end - 1) === "/";
    if (skipped > 0 || open.length >= MAX_DEPTH) {
      if (!selfClosing) skipped++;
      continue;
    }
    const inside = xml.slice(tag + 1, Math.min(selfClosing ? end - 1 : end, tag + MAX_TAG));
    const raw = /^[^\s/]+/.exec(inside)?.[0] ?? "";
    const attributes = attributesOf(inside.slice(raw.length));
    for (const [key, value] of attributes) {
      if (!key.startsWith("xmlns:")) continue;
      const known = namespaces.get(value.trim().toLowerCase().replace(/\/$/, ""));
      if (known !== undefined) prefixes.set(key.slice(6), known);
    }
    const name = named(raw);
    handler.open(name, attributes);
    if (selfClosing) handler.close(false);
    else open.push(name);
  }
  while (open.pop() !== undefined) handler.close(true);
}
