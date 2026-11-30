/**
 * Readers for the XML the bucket's S3 API answers with, without I/O.
 *
 * Every reply the store reads goes through {@link parseXml}, a small
 * element tree reader (no DTDs, no external entities, bounded size, depth
 * and node count), and then through one reader per reply shape. Each
 * reader checks what it returns: keys are bounded and free of control
 * characters, sizes are safe integers, ETags and upload ids are bounded.
 * A reply that breaks a rule is a {@link S3ReplyError}; nothing here
 * throws anything else. The `s3_reply` fuzz target drives these readers.
 *
 * The R2 and S3 guests carry byte-identical copies of this module; the S3
 * guest's tests check that they stay so.
 */

/** Largest reply body read, in bytes (a 1000-key listing is well under). */
export const MAX_S3_REPLY_BYTES = 4 * 1024 * 1024;
/** Deepest element nesting accepted. */
export const MAX_XML_DEPTH = 16;
/** Most elements in one reply. */
export const MAX_XML_ELEMENTS = 20_000;
/** Longest object key, in UTF-8 bytes. */
export const MAX_KEY_BYTES = 1024;
/** Longest ETag, upload id or continuation token, in UTF-8 bytes. */
export const MAX_TOKEN_BYTES = 2048;
/** Longest error code or message kept, in characters. */
export const MAX_ERROR_TEXT_CHARS = 200;

/** Strict UTF-8, so a reply with broken text is refused rather than mangled. */
const STRICT_UTF8 = new TextDecoder("utf-8", { fatal: true });
/** Shared encoder, for byte lengths. */
const ENCODER = new TextEncoder();

/** A reply the readers refused. */
export class S3ReplyError extends Error {
  /**
   * Creates the error.
   *
   * @param message - What was wrong.
   */
  constructor(message: string) {
    super(message);
    this.name = "S3ReplyError";
  }
}

/** One element: its local name, children and text. */
export interface XmlElement {
  /** The local name (any `prefix:` dropped). */
  name: string;
  /** Child elements, in order. */
  children: XmlElement[];
  /** The element's own text, entities decoded, child text not included. */
  text: string;
}

/**
 * Decodes the five named entities and numeric character references.
 *
 * @param raw - Text between tags.
 * @returns The decoded text.
 * @throws {S3ReplyError} For an unknown entity or a reference to a
 *   character XML does not allow.
 */
export function decodeEntities(raw: string): string {
  if (!raw.includes("&")) return raw;
  return raw.replace(/&([^;&]{0,16});?/g, (whole, body: string) => {
    if (!whole.endsWith(";")) throw new S3ReplyError("an entity is not terminated");
    switch (body) {
      case "amp":
        return "&";
      case "lt":
        return "<";
      case "gt":
        return ">";
      case "quot":
        return '"';
      case "apos":
        return "'";
      default:
        break;
    }
    let code: number;
    if (/^#x[0-9a-fA-F]{1,6}$/.test(body)) code = Number.parseInt(body.slice(2), 16);
    else if (/^#[0-9]{1,7}$/.test(body)) code = Number.parseInt(body.slice(1), 10);
    else throw new S3ReplyError(`unknown entity &${body.slice(0, 16)};`);
    const allowed =
      code === 0x9 ||
      code === 0xa ||
      code === 0xd ||
      (code >= 0x20 && code <= 0xd7ff) ||
      (code >= 0xe000 && code <= 0xfffd) ||
      (code >= 0x10000 && code <= 0x10ffff);
    if (!allowed) throw new S3ReplyError(`character reference ${code} is not allowed`);
    return String.fromCodePoint(code);
  });
}

/**
 * The local part of a tag name, or `null` when it is not a name.
 *
 * @param raw - The name as written.
 * @returns The local name.
 */
function localName(raw: string): string | null {
  if (!/^[A-Za-z_][\w.:-]*$/.test(raw)) return null;
  const colon = raw.lastIndexOf(":");
  return colon < 0 ? raw : raw.slice(colon + 1);
}

/**
 * Reads an XML document into its root element.
 *
 * Accepts the XML declaration, comments, processing instructions and
 * CDATA; refuses a DOCTYPE (no entity definitions are read), mismatched or
 * unclosed tags, text outside the root, and anything over the limits.
 * Attributes are skipped (S3 replies carry none the store needs).
 *
 * @param bytes - The reply body.
 * @returns The root element.
 * @throws {S3ReplyError} For a body that is not such a document.
 */
export function parseXml(bytes: Uint8Array): XmlElement {
  if (bytes.length > MAX_S3_REPLY_BYTES) {
    throw new S3ReplyError(`the reply is over ${MAX_S3_REPLY_BYTES} bytes`);
  }
  let text: string;
  try {
    text = STRICT_UTF8.decode(bytes);
  } catch {
    throw new S3ReplyError("the reply is not UTF-8");
  }
  if (text.startsWith("﻿")) text = text.slice(1);
  const stack: XmlElement[] = [];
  let root: XmlElement | null = null;
  let elements = 0;
  let at = 0;
  const outside = (chunk: string): void => {
    if (chunk.trim() !== "") throw new S3ReplyError("text outside the root element");
  };
  const addText = (chunk: string): void => {
    const top = stack[stack.length - 1];
    if (top === undefined) outside(chunk);
    else top.text += chunk;
  };
  while (at < text.length) {
    const open = text.indexOf("<", at);
    if (open < 0) {
      addText(decodeEntities(text.slice(at)));
      break;
    }
    if (open > at) addText(decodeEntities(text.slice(at, open)));
    if (text.startsWith("<!--", open)) {
      const end = text.indexOf("-->", open + 4);
      if (end < 0) throw new S3ReplyError("a comment is not closed");
      at = end + 3;
      continue;
    }
    if (text.startsWith("<![CDATA[", open)) {
      const end = text.indexOf("]]>", open + 9);
      if (end < 0) throw new S3ReplyError("a CDATA section is not closed");
      if (stack.length === 0) throw new S3ReplyError("CDATA outside the root element");
      addText(text.slice(open + 9, end));
      at = end + 3;
      continue;
    }
    if (text.startsWith("<?", open)) {
      const end = text.indexOf("?>", open + 2);
      if (end < 0) throw new S3ReplyError("a processing instruction is not closed");
      at = end + 2;
      continue;
    }
    if (text.startsWith("<!", open)) throw new S3ReplyError("a DOCTYPE or declaration is not read");
    const close = text.indexOf(">", open + 1);
    if (close < 0) throw new S3ReplyError("a tag is not closed");
    const inner = text.slice(open + 1, close);
    at = close + 1;
    if (inner.startsWith("/")) {
      const name = localName(inner.slice(1).trim());
      const top = stack.pop();
      if (top === undefined || name === null || name !== top.name) {
        throw new S3ReplyError("a closing tag does not match");
      }
      if (stack.length === 0) {
        if (root !== null) throw new S3ReplyError("more than one root element");
        root = top;
      }
      continue;
    }
    const selfClosing = inner.endsWith("/");
    const body = selfClosing ? inner.slice(0, -1) : inner;
    const space = body.search(/\s/);
    const name = localName(space < 0 ? body : body.slice(0, space));
    if (name === null) throw new S3ReplyError("a tag has no name");
    if (root !== null) throw new S3ReplyError("more than one root element");
    elements += 1;
    if (elements > MAX_XML_ELEMENTS) throw new S3ReplyError("the reply has too many elements");
    const element: XmlElement = { name, children: [], text: "" };
    const parent = stack[stack.length - 1];
    if (parent !== undefined) parent.children.push(element);
    if (selfClosing) {
      if (parent === undefined) root = element;
      continue;
    }
    stack.push(element);
    if (stack.length > MAX_XML_DEPTH) throw new S3ReplyError("the reply nests too deeply");
  }
  if (stack.length > 0) throw new S3ReplyError("an element is not closed");
  if (root === null) throw new S3ReplyError("the reply has no root element");
  return root;
}

/**
 * The first child named `name`.
 *
 * @param element - The parent.
 * @param name - The child's local name.
 * @returns The child, or `undefined`.
 */
export function child(element: XmlElement, name: string): XmlElement | undefined {
  return element.children.find((c) => c.name === name);
}

/**
 * The text of the first child named `name`.
 *
 * @param element - The parent.
 * @param name - The child's local name.
 * @returns Its text, or `undefined` when there is no such child.
 */
function childText(element: XmlElement, name: string): string | undefined {
  return child(element, name)?.text;
}

/**
 * Checks a token-like value (ETag, upload id, continuation token).
 *
 * @param value - The value.
 * @param what - What it is, for errors.
 * @returns The value, trimmed.
 * @throws {S3ReplyError} When it is empty, too long or holds a control
 *   character.
 */
function token(value: string | undefined, what: string): string {
  const trimmed = (value ?? "").trim();
  if (trimmed === "" || ENCODER.encode(trimmed).length > MAX_TOKEN_BYTES) {
    throw new S3ReplyError(`${what} is empty or too long`);
  }
  // Control characters (C0, DEL and C1) never belong in one.
  if (/[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) {
    throw new S3ReplyError(`${what} holds a control character`);
  }
  return trimmed;
}

/**
 * Whether `key` is an object key the store hands back: non-empty, within
 * {@link MAX_KEY_BYTES}, and free of control characters.
 *
 * @param key - The key.
 * @returns The problem, or `null`.
 */
export function keyProblem(key: string): string | null {
  if (key === "") return "the key is empty";
  if (ENCODER.encode(key).length > MAX_KEY_BYTES) return `the key is over ${MAX_KEY_BYTES} bytes`;
  if (/[\u0000-\u001f\u007f-\u009f]/.test(key)) return "the key holds a control character";
  return null;
}

/**
 * Reads a non-negative decimal byte count.
 *
 * @param value - The text.
 * @param what - What it is, for errors.
 * @returns The number.
 * @throws {S3ReplyError} When it is not a safe whole number.
 */
export function count(value: string | undefined | null, what: string): number {
  const trimmed = (value ?? "").trim();
  if (!/^[0-9]{1,16}$/.test(trimmed)) throw new S3ReplyError(`${what} is not a whole number`);
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed)) throw new S3ReplyError(`${what} is too large`);
  return parsed;
}

/**
 * Reads an ISO 8601 / RFC 3339 time.
 *
 * @param value - The text, such as `2009-10-12T17:50:30.000Z`.
 * @returns Unix milliseconds, or `undefined` when absent, unreadable or
 *   before 1970.
 */
export function isoMs(value: string | undefined): number | undefined {
  const trimmed = (value ?? "").trim();
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]\d{2}:\d{2})$/.test(trimmed)) {
    return undefined;
  }
  const ms = Date.parse(trimmed);
  return Number.isFinite(ms) && ms >= 0 ? ms : undefined;
}

/**
 * The ETag as S3 lists it, in double quotes.
 *
 * @param etag - An ETag with or without its quotes.
 * @returns The quoted ETag.
 */
export function quoted(etag: string): string {
  return etag.length >= 2 && etag.startsWith('"') && etag.endsWith('"') ? etag : `"${etag}"`;
}

/**
 * Checks the root element's name.
 *
 * @param root - The root.
 * @param name - The expected local name.
 * @throws {S3ReplyError} When it differs (an `Error` root names its code).
 */
function expectRoot(root: XmlElement, name: string): void {
  if (root.name === name) return;
  if (root.name === "Error") {
    const error = readError(root);
    throw new S3ReplyError(`the store refused: ${error.code} ${error.message}`.trim());
  }
  throw new S3ReplyError(`expected <${name}>, got <${root.name}>`);
}

/** One listed object. */
export interface ListedObject {
  /** The full object key (bucket prefix included). */
  key: string;
  /** Size in bytes. */
  size: number;
  /** The quoted ETag, when listed. */
  etag?: string;
  /** Last modification, Unix milliseconds, when listed. */
  modifiedAtMs?: number;
}

/** One `ListObjectsV2` page. */
export interface ListResult {
  /** Objects, in the store's order. */
  objects: ListedObject[];
  /** The token of the next page, when the listing is truncated. */
  nextToken?: string;
}

/**
 * Reads a `ListObjectsV2` page.
 *
 * @param bytes - The reply body.
 * @param maxKeys - The `max-keys` the request asked for.
 * @returns The page.
 * @throws {S3ReplyError} For a malformed page, more objects than asked
 *   for, a bad key, size or ETag, or a truncated page without a token.
 */
export function parseListResult(bytes: Uint8Array, maxKeys: number): ListResult {
  const root = parseXml(bytes);
  expectRoot(root, "ListBucketResult");
  const objects: ListedObject[] = [];
  for (const entry of root.children) {
    if (entry.name !== "Contents") continue;
    if (objects.length >= maxKeys) {
      throw new S3ReplyError(`the page lists more than the ${maxKeys} objects asked for`);
    }
    const key = childText(entry, "Key");
    if (key === undefined) throw new S3ReplyError("a listed object has no key");
    const problem = keyProblem(key);
    if (problem !== null) throw new S3ReplyError(`a listed key is unusable: ${problem}`);
    const object: ListedObject = { key, size: count(childText(entry, "Size"), "a listed size") };
    const etag = childText(entry, "ETag");
    if (etag !== undefined && etag.trim() !== "") object.etag = quoted(token(etag, "an ETag"));
    const modified = isoMs(childText(entry, "LastModified"));
    if (modified !== undefined) object.modifiedAtMs = modified;
    objects.push(object);
  }
  const truncated = (childText(root, "IsTruncated") ?? "false").trim();
  if (truncated !== "true" && truncated !== "false") {
    throw new S3ReplyError("IsTruncated is neither true nor false");
  }
  const out: ListResult = { objects };
  if (truncated === "true") {
    out.nextToken = token(childText(root, "NextContinuationToken"), "the continuation token");
  }
  return out;
}

/**
 * Reads a `CreateMultipartUpload` reply.
 *
 * @param bytes - The reply body.
 * @returns The upload id.
 * @throws {S3ReplyError} When there is no usable upload id.
 */
export function parseUploadId(bytes: Uint8Array): string {
  const root = parseXml(bytes);
  expectRoot(root, "InitiateMultipartUploadResult");
  return token(childText(root, "UploadId"), "the upload id");
}

/**
 * Reads the ETag a `CompleteMultipartUpload`, `CopyObject` or
 * `UploadPartCopy` reply carries. These can fail after a 200 status, with
 * an `Error` document, which this refuses.
 *
 * @param bytes - The reply body.
 * @param rootName - `CompleteMultipartUploadResult`, `CopyObjectResult` or
 *   `CopyPartResult`.
 * @returns The quoted ETag.
 * @throws {S3ReplyError} For an error document or a missing ETag.
 */
export function parseResultEtag(bytes: Uint8Array, rootName: string): string {
  const root = parseXml(bytes);
  expectRoot(root, rootName);
  return quoted(token(childText(root, "ETag"), "the ETag"));
}

/** An S3 error document. */
export interface S3ErrorReply {
  /** The error code, such as `NoSuchKey` or `PreconditionFailed`. */
  code: string;
  /** The message, control characters removed, at most {@link MAX_ERROR_TEXT_CHARS}. */
  message: string;
}

/**
 * Bounded, printable text for an error code or message.
 *
 * @param value - The raw text.
 * @returns The cleaned text.
 */
function clean(value: string | undefined): string {
  return [...(value ?? "")]
    .map((c) => {
      const code = c.codePointAt(0) ?? 0;
      return code < 0x20 || (code >= 0x7f && code <= 0x9f) ? " " : c;
    })
    .slice(0, MAX_ERROR_TEXT_CHARS)
    .join("")
    .trim();
}

/**
 * Reads an `Error` element.
 *
 * @param root - The element.
 * @returns Its code and message.
 */
function readError(root: XmlElement): S3ErrorReply {
  return { code: clean(childText(root, "Code")), message: clean(childText(root, "Message")) };
}

/**
 * Reads an error reply. A body that is not an `Error` document (a proxy's
 * HTML page, nothing at all) gives an empty code.
 *
 * @param bytes - The reply body.
 * @returns The code and message.
 */
export function parseErrorReply(bytes: Uint8Array): S3ErrorReply {
  try {
    const root = parseXml(bytes);
    if (root.name === "Error") return readError(root);
  } catch (err) {
    if (!(err instanceof S3ReplyError)) throw err;
  }
  return { code: "", message: "" };
}

/**
 * Escapes text for an XML request body.
 *
 * @param text - The text.
 * @returns It with `&`, `<`, `>`, `"` and `'` escaped.
 */
export function escapeXml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

/**
 * The body of a `CompleteMultipartUpload` request.
 *
 * @param etags - Each part's ETag, part 1 first.
 * @returns The XML.
 */
export function completeBody(etags: readonly string[]): string {
  const parts = etags
    .map(
      (etag, i) => `<Part><PartNumber>${i + 1}</PartNumber><ETag>${escapeXml(etag)}</ETag></Part>`,
    )
    .join("");
  return `<CompleteMultipartUpload>${parts}</CompleteMultipartUpload>`;
}
