// src/index.ts
import {
  BookclerkEntrypoint,
  ProvisioningEntrypoint,
  StorageEntrypoint,
  streamCopy
} from "@bookclerk/plugin-sdk/workerd";

// src/destination.ts
import {
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STREAMS,
  ObjectStoreDestination,
  PluginError as PluginError5,
  QueueFeed
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/hash.ts
var HEX_DIGITS = "0123456789abcdef";
var ENCODER = new TextEncoder();
function hex(bytes) {
  let out = "";
  for (const byte of bytes) {
    out += HEX_DIGITS.charAt(byte >> 4) + HEX_DIGITS.charAt(byte & 15);
  }
  return out;
}
function fnv1a64Hex(text2) {
  const prime = 0x100000001b3n;
  const mask = 0xffffffffffffffffn;
  let hash = 0xcbf29ce484222325n;
  for (const byte of ENCODER.encode(text2)) {
    hash = (hash ^ BigInt(byte)) * prime & mask;
  }
  return hash.toString(16).padStart(16, "0");
}
function parseSha256Hex(text2) {
  const trimmed = text2.trim();
  if (!/^[0-9a-fA-F]{64}$/.test(trimmed)) return null;
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = Number.parseInt(trimmed.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}
function bytesOf(input) {
  if (typeof input === "string") return ENCODER.encode(input);
  const copy = new Uint8Array(input.length);
  copy.set(input);
  return copy;
}
async function sha256Hex(input) {
  return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytesOf(input))));
}
async function hmacSha256(key, message) {
  const imported = await crypto.subtle.importKey(
    "raw",
    bytesOf(key),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"]
  );
  return new Uint8Array(await crypto.subtle.sign("HMAC", imported, bytesOf(message)));
}
var Sha256Stream = class {
  /** The digest stream's writer. */
  #writer;
  /** The digest, once the stream closes. */
  #digest;
  /** Opens a digest. */
  constructor() {
    const Digest = crypto.DigestStream;
    if (Digest === void 0) throw new Error("crypto.DigestStream is not available");
    const stream = new Digest("SHA-256");
    this.#writer = stream.getWriter();
    this.#digest = stream.digest;
  }
  /**
   * Feeds the next bytes.
   *
   * @param bytes - The bytes, in order.
   * @returns Resolves once they are taken.
   */
  async update(bytes) {
    if (bytes.length > 0) await this.#writer.write(bytes);
  }
  /**
   * Ends the input.
   *
   * @returns The digest, as lower-case hex.
   */
  async finish() {
    await this.#writer.close();
    return hex(new Uint8Array(await this.#digest));
  }
};

// src/provision.ts
import {
  PluginError as PluginError3,
  provisioned
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/body.ts
import { PluginError } from "@bookclerk/plugin-sdk/workerd";
var BODY_IDLE_MS = 6e4;
function remote(what, detail) {
  const text2 = detail instanceof Error ? detail.message : String(detail);
  return PluginError.fromWire("internal", `object store ${what}: ${text2}`);
}
async function nextChunk(reader, what) {
  let timer;
  const stall = new Promise((_, reject) => {
    timer = setTimeout(() => {
      reject(remote(what, "the reply stalled"));
    }, BODY_IDLE_MS);
  });
  try {
    return await Promise.race([reader.read(), stall]);
  } finally {
    clearTimeout(timer);
  }
}
async function readReply(reply, limit) {
  if (reply.body === null) return new Uint8Array(0);
  const reader = reply.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    for (; ; ) {
      const { done, value } = await nextChunk(reader, "reply");
      if (done) break;
      const room = limit + 1 - total;
      const take = value.length > room ? value.subarray(0, room) : value;
      chunks.push(take);
      total += take.length;
      if (total > limit) {
        await reader.cancel().catch(() => void 0);
        break;
      }
    }
  } finally {
    reader.releaseLock();
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.length;
  }
  return out;
}
async function readPart(source, size) {
  const part = new Uint8Array(size);
  let filled = 0;
  while (filled < size) {
    if (source.carry.length === 0) {
      const { done, value } = await source.reader.read();
      if (done) break;
      source.carry = value;
      continue;
    }
    const take = Math.min(size - filled, source.carry.length);
    part.set(source.carry.subarray(0, take), filled);
    source.carry = source.carry.subarray(take);
    filled += take;
  }
  return filled === size ? part : part.slice(0, filled);
}
var BodyTally = class {
  /** Bytes seen. */
  total = 0;
  /** SHA-256 of the bytes seen. */
  #hasher = new Sha256Stream();
  /** Declared length, when there is one. */
  #expected;
  /** The most bytes an upload may hold. */
  #cap;
  /**
   * Starts a tally.
   *
   * @param expected - The declared length.
   * @param cap - The largest object the store can write.
   */
  constructor(expected, cap) {
    this.#expected = expected;
    this.#cap = cap;
  }
  /**
   * Adds the next bytes.
   *
   * @param bytes - The bytes.
   * @returns Resolves once hashed.
   * @throws {PluginError} When the body outgrows its declared length or the
   *   largest object.
   */
  async take(bytes) {
    const next = this.total + bytes.length;
    if (this.#expected !== void 0 && next > this.#expected) {
      throw PluginError.fromWire(
        "internal",
        `integrity: upload exceeded declared length ${this.#expected}`
      );
    }
    if (next > this.#cap) {
      throw PluginError.fromWire("payload_too_large", `upload exceeded ${this.#cap} bytes`);
    }
    await this.#hasher.update(bytes);
    this.total = next;
  }
  /**
   * Checks the whole body against the declared length and digest.
   *
   * @param expectedSha - The declared SHA-256, as hex.
   * @returns The body's SHA-256, as hex.
   * @throws {PluginError} When the body differs from what was declared.
   */
  async finish(expectedSha) {
    const digest = await this.#hasher.finish();
    if (expectedSha !== void 0 && expectedSha !== digest) {
      throw PluginError.fromWire("internal", "integrity: upload sha256 does not match the body");
    }
    if (this.#expected !== void 0 && this.total !== this.#expected) {
      throw PluginError.fromWire(
        "internal",
        `integrity: upload body was ${this.total} bytes, declared ${this.#expected}`
      );
    }
    return digest;
  }
};
function sizedBody(body, expected) {
  if (expected === 0) {
    if (body !== null) void body.cancel().catch(() => void 0);
    return new Blob([]).stream();
  }
  const reader = body?.getReader();
  let read = 0;
  return new ReadableStream({
    async pull(controller) {
      if (reader === void 0) {
        controller.error(remote("download", "the reply has no body"));
        return;
      }
      const { done, value } = await nextChunk(reader, "download");
      if (done) {
        if (read < expected) {
          controller.error(remote("download", "the download ended before its Content-Length"));
        } else {
          controller.close();
        }
        return;
      }
      const room = expected - read;
      const take = value.length > room ? value.subarray(0, room) : value;
      read += take.length;
      if (take.length > 0) controller.enqueue(take);
      if (read >= expected) {
        await reader.cancel().catch(() => void 0);
        controller.close();
      }
    },
    async cancel(reason) {
      await reader?.cancel(reason).catch(() => void 0);
    }
  });
}
async function discard(body) {
  if (body !== null) await body.cancel().catch(() => void 0);
}

// src/cloudflare-api.ts
var MAX_API_REPLY_BYTES = 1024 * 1024;
var MAX_API_LIST_ENTRIES = 1e3;
var MAX_API_ERRORS = 4;
var MAX_API_ERROR_MESSAGE_CHARS = 160;
var MAX_TOKEN_VALUE_BYTES = 1024;
var BUCKET_ALREADY_OWNED = 10004;
var BUCKET_ITEM_WRITE = "Workers R2 Storage Bucket Item Write";
var STRICT_UTF8 = new TextDecoder("utf-8", { fatal: true });
var ApiReplyError = class extends Error {
  /** Why. */
  kind;
  /** The refusal's errors (empty unless `kind` is `refused`). */
  faults;
  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param detail - What was malformed (ignored for a refusal).
   * @param faults - A refusal's errors.
   */
  constructor(kind, detail, faults = []) {
    super(
      kind === "refused" ? `the Cloudflare API refused: ${faults.length === 0 ? "no reason given" : faults.map(faultText).join("; ")}` : kind === "too_large" ? `the Cloudflare API reply is over ${MAX_API_REPLY_BYTES} bytes` : `the Cloudflare API reply is malformed: ${detail}`
    );
    this.name = "ApiReplyError";
    this.kind = kind;
    this.faults = faults;
  }
  /**
   * Whether the refusal carries `code`.
   *
   * @param code - The error code.
   * @returns `true` when one of its errors has it.
   */
  hasCode(code) {
    return this.faults.some((fault) => fault.code === code);
  }
};
function faultText(fault) {
  return fault.code === null ? fault.message : `${fault.code} ${fault.message}`;
}
function cleanMessage(text2) {
  return [...text2].map((c) => {
    const code = c.codePointAt(0) ?? 0;
    return code < 32 || code >= 127 && code <= 159 ? " " : c;
  }).slice(0, MAX_API_ERROR_MESSAGE_CHARS).join("").trim();
}
function isObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function isHexId(id) {
  return typeof id === "string" && /^[0-9a-fA-F]{32}$/.test(id);
}
function parseEnvelope(reply) {
  if (reply.length > MAX_API_REPLY_BYTES) throw new ApiReplyError("too_large", "");
  let value;
  try {
    value = JSON.parse(STRICT_UTF8.decode(reply));
  } catch (err) {
    throw new ApiReplyError("malformed", err instanceof Error ? err.message : "not JSON");
  }
  if (!isObject(value)) throw new ApiReplyError("malformed", "the reply is not an object");
  if (typeof value["success"] !== "boolean") {
    throw new ApiReplyError("malformed", "the reply does not say whether it succeeded");
  }
  const errors = value["errors"] ?? [];
  if (!Array.isArray(errors)) throw new ApiReplyError("malformed", "errors is not a list");
  if (!value["success"]) {
    throw new ApiReplyError(
      "refused",
      "",
      errors.slice(0, MAX_API_ERRORS).map((entry) => ({
        code: isObject(entry) && Number.isSafeInteger(entry["code"]) ? entry["code"] : null,
        message: isObject(entry) && typeof entry["message"] === "string" ? cleanMessage(entry["message"]) : ""
      }))
    );
  }
  return value["result"] ?? null;
}
function listOf(result) {
  if (!Array.isArray(result)) throw new ApiReplyError("malformed", "the result is not a list");
  if (result.length > MAX_API_LIST_ENTRIES) {
    throw new ApiReplyError(
      "malformed",
      `the result lists more than ${MAX_API_LIST_ENTRIES} entries`
    );
  }
  if (result.some((entry) => !isObject(entry))) {
    throw new ApiReplyError("malformed", "a list entry is not an object");
  }
  return result;
}
function parseAccounts(reply) {
  return listOf(parseEnvelope(reply)).map((entry) => {
    const id = entry["id"];
    if (!isHexId(id)) throw new ApiReplyError("malformed", "an account id is not 32 hex digits");
    const name = entry["name"];
    return { id: id.toLowerCase(), name: typeof name === "string" ? cleanMessage(name) : "" };
  });
}
function parseBucketCreated(reply) {
  try {
    parseEnvelope(reply);
    return "created";
  } catch (err) {
    if (err instanceof ApiReplyError && err.hasCode(BUCKET_ALREADY_OWNED)) return "already_owned";
    throw err;
  }
}
function findPermissionGroup(reply, name) {
  for (const entry of listOf(parseEnvelope(reply))) {
    if (entry["name"] !== name) continue;
    const id = entry["id"];
    if (!isHexId(id)) {
      throw new ApiReplyError("malformed", "a permission group id is not 32 hex digits");
    }
    return id.toLowerCase();
  }
  return null;
}
function parseMintedToken(reply) {
  const result = parseEnvelope(reply);
  if (!isObject(result) || !isHexId(result["id"])) {
    throw new ApiReplyError("malformed", "the token id is not 32 hex digits");
  }
  const value = result["value"];
  if (typeof value !== "string" || value.length === 0 || value.length > MAX_TOKEN_VALUE_BYTES || !/^[\x21-\x7e]+$/.test(value)) {
    throw new ApiReplyError("malformed", "the token value is not usable");
  }
  return { id: result["id"].toLowerCase(), value };
}
function parseDone(reply) {
  parseEnvelope(reply);
}
function bucketNameProblem(name) {
  if (name.length < 3 || name.length > 63) return "a bucket name is 3 to 63 characters";
  if (!/^[a-z0-9-]+$/.test(name)) {
    return "a bucket name holds only lowercase letters, digits and hyphens";
  }
  if (name.startsWith("-") || name.endsWith("-")) {
    return "a bucket name does not start or end with a hyphen";
  }
  return null;
}
function bucketResource(account, jurisdiction, bucket) {
  return `com.cloudflare.edge.r2.bucket.${account}_${jurisdiction}_${bucket}`;
}
function tokenRequest(name, group, resource) {
  return {
    name,
    policies: [
      { effect: "allow", permission_groups: [{ id: group }], resources: { [resource]: "*" } }
    ]
  };
}

// src/queue.ts
import {
  PluginError as PluginError2,
  QUEUE_LEASE_MS
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/s3-xml.ts
var MAX_S3_REPLY_BYTES = 4 * 1024 * 1024;
var MAX_XML_DEPTH = 16;
var MAX_XML_ELEMENTS = 2e4;
var MAX_KEY_BYTES = 1024;
var MAX_TOKEN_BYTES = 2048;
var MAX_ERROR_TEXT_CHARS = 200;
var STRICT_UTF82 = new TextDecoder("utf-8", { fatal: true });
var ENCODER2 = new TextEncoder();
var S3ReplyError = class extends Error {
  /**
   * Creates the error.
   *
   * @param message - What was wrong.
   */
  constructor(message) {
    super(message);
    this.name = "S3ReplyError";
  }
};
function decodeEntities(raw) {
  if (!raw.includes("&")) return raw;
  return raw.replace(/&([^;&]{0,16});?/g, (whole, body) => {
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
    let code;
    if (/^#x[0-9a-fA-F]{1,6}$/.test(body)) code = Number.parseInt(body.slice(2), 16);
    else if (/^#[0-9]{1,7}$/.test(body)) code = Number.parseInt(body.slice(1), 10);
    else throw new S3ReplyError(`unknown entity &${body.slice(0, 16)};`);
    const allowed = code === 9 || code === 10 || code === 13 || code >= 32 && code <= 55295 || code >= 57344 && code <= 65533 || code >= 65536 && code <= 1114111;
    if (!allowed) throw new S3ReplyError(`character reference ${code} is not allowed`);
    return String.fromCodePoint(code);
  });
}
function localName(raw) {
  if (!/^[A-Za-z_][\w.:-]*$/.test(raw)) return null;
  const colon = raw.lastIndexOf(":");
  return colon < 0 ? raw : raw.slice(colon + 1);
}
function parseXml(bytes) {
  if (bytes.length > MAX_S3_REPLY_BYTES) {
    throw new S3ReplyError(`the reply is over ${MAX_S3_REPLY_BYTES} bytes`);
  }
  let text2;
  try {
    text2 = STRICT_UTF82.decode(bytes);
  } catch {
    throw new S3ReplyError("the reply is not UTF-8");
  }
  if (text2.startsWith("\uFEFF")) text2 = text2.slice(1);
  const stack = [];
  let root = null;
  let elements = 0;
  let at = 0;
  const outside = (chunk) => {
    if (chunk.trim() !== "") throw new S3ReplyError("text outside the root element");
  };
  const addText = (chunk) => {
    const top = stack[stack.length - 1];
    if (top === void 0) outside(chunk);
    else top.text += chunk;
  };
  while (at < text2.length) {
    const open = text2.indexOf("<", at);
    if (open < 0) {
      addText(decodeEntities(text2.slice(at)));
      break;
    }
    if (open > at) addText(decodeEntities(text2.slice(at, open)));
    if (text2.startsWith("<!--", open)) {
      const end = text2.indexOf("-->", open + 4);
      if (end < 0) throw new S3ReplyError("a comment is not closed");
      at = end + 3;
      continue;
    }
    if (text2.startsWith("<![CDATA[", open)) {
      const end = text2.indexOf("]]>", open + 9);
      if (end < 0) throw new S3ReplyError("a CDATA section is not closed");
      if (stack.length === 0) throw new S3ReplyError("CDATA outside the root element");
      addText(text2.slice(open + 9, end));
      at = end + 3;
      continue;
    }
    if (text2.startsWith("<?", open)) {
      const end = text2.indexOf("?>", open + 2);
      if (end < 0) throw new S3ReplyError("a processing instruction is not closed");
      at = end + 2;
      continue;
    }
    if (text2.startsWith("<!", open)) throw new S3ReplyError("a DOCTYPE or declaration is not read");
    const close = text2.indexOf(">", open + 1);
    if (close < 0) throw new S3ReplyError("a tag is not closed");
    const inner = text2.slice(open + 1, close);
    at = close + 1;
    if (inner.startsWith("/")) {
      const name2 = localName(inner.slice(1).trim());
      const top = stack.pop();
      if (top === void 0 || name2 === null || name2 !== top.name) {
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
    const element = { name, children: [], text: "" };
    const parent = stack[stack.length - 1];
    if (parent !== void 0) parent.children.push(element);
    if (selfClosing) {
      if (parent === void 0) root = element;
      continue;
    }
    stack.push(element);
    if (stack.length > MAX_XML_DEPTH) throw new S3ReplyError("the reply nests too deeply");
  }
  if (stack.length > 0) throw new S3ReplyError("an element is not closed");
  if (root === null) throw new S3ReplyError("the reply has no root element");
  return root;
}
function child(element, name) {
  return element.children.find((c) => c.name === name);
}
function childText(element, name) {
  return child(element, name)?.text;
}
function token(value, what) {
  const trimmed = (value ?? "").trim();
  if (trimmed === "" || ENCODER2.encode(trimmed).length > MAX_TOKEN_BYTES) {
    throw new S3ReplyError(`${what} is empty or too long`);
  }
  if (/[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) {
    throw new S3ReplyError(`${what} holds a control character`);
  }
  return trimmed;
}
function keyProblem(key) {
  if (key === "") return "the key is empty";
  if (ENCODER2.encode(key).length > MAX_KEY_BYTES) return `the key is over ${MAX_KEY_BYTES} bytes`;
  if (/[\u0000-\u001f\u007f-\u009f]/.test(key)) return "the key holds a control character";
  return null;
}
function count(value, what) {
  const trimmed = (value ?? "").trim();
  if (!/^[0-9]{1,16}$/.test(trimmed)) throw new S3ReplyError(`${what} is not a whole number`);
  const parsed = Number(trimmed);
  if (!Number.isSafeInteger(parsed)) throw new S3ReplyError(`${what} is too large`);
  return parsed;
}
function isoMs(value) {
  const trimmed = (value ?? "").trim();
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?(Z|[+-]\d{2}:\d{2})$/.test(trimmed)) {
    return void 0;
  }
  const ms = Date.parse(trimmed);
  return Number.isFinite(ms) && ms >= 0 ? ms : void 0;
}
function quoted(etag) {
  return etag.length >= 2 && etag.startsWith('"') && etag.endsWith('"') ? etag : `"${etag}"`;
}
function expectRoot(root, name) {
  if (root.name === name) return;
  if (root.name === "Error") {
    const error = readError(root);
    throw new S3ReplyError(`the store refused: ${error.code} ${error.message}`.trim());
  }
  throw new S3ReplyError(`expected <${name}>, got <${root.name}>`);
}
function parseListResult(bytes, maxKeys) {
  const root = parseXml(bytes);
  expectRoot(root, "ListBucketResult");
  const objects = [];
  for (const entry of root.children) {
    if (entry.name !== "Contents") continue;
    if (objects.length >= maxKeys) {
      throw new S3ReplyError(`the page lists more than the ${maxKeys} objects asked for`);
    }
    const key = childText(entry, "Key");
    if (key === void 0) throw new S3ReplyError("a listed object has no key");
    const problem = keyProblem(key);
    if (problem !== null) throw new S3ReplyError(`a listed key is unusable: ${problem}`);
    const object = { key, size: count(childText(entry, "Size"), "a listed size") };
    const etag = childText(entry, "ETag");
    if (etag !== void 0 && etag.trim() !== "") object.etag = quoted(token(etag, "an ETag"));
    const modified = isoMs(childText(entry, "LastModified"));
    if (modified !== void 0) object.modifiedAtMs = modified;
    objects.push(object);
  }
  const truncated = (childText(root, "IsTruncated") ?? "false").trim();
  if (truncated !== "true" && truncated !== "false") {
    throw new S3ReplyError("IsTruncated is neither true nor false");
  }
  const out = { objects };
  if (truncated === "true") {
    out.nextToken = token(childText(root, "NextContinuationToken"), "the continuation token");
  }
  return out;
}
function parseUploadId(bytes) {
  const root = parseXml(bytes);
  expectRoot(root, "InitiateMultipartUploadResult");
  return token(childText(root, "UploadId"), "the upload id");
}
function parseResultEtag(bytes, rootName) {
  const root = parseXml(bytes);
  expectRoot(root, rootName);
  return quoted(token(childText(root, "ETag"), "the ETag"));
}
function clean(value) {
  return [...value ?? ""].map((c) => {
    const code = c.codePointAt(0) ?? 0;
    return code < 32 || code >= 127 && code <= 159 ? " " : c;
  }).slice(0, MAX_ERROR_TEXT_CHARS).join("").trim();
}
function readError(root) {
  return { code: clean(childText(root, "Code")), message: clean(childText(root, "Message")) };
}
function parseErrorReply(bytes) {
  try {
    const root = parseXml(bytes);
    if (root.name === "Error") return readError(root);
  } catch (err) {
    if (!(err instanceof S3ReplyError)) throw err;
  }
  return { code: "", message: "" };
}
function escapeXml(text2) {
  return text2.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&apos;");
}
function completeBody(etags) {
  const parts = etags.map(
    (etag, i) => `<Part><PartNumber>${i + 1}</PartNumber><ETag>${escapeXml(etag)}</ETag></Part>`
  ).join("");
  return `<CompleteMultipartUpload>${parts}</CompleteMultipartUpload>`;
}

// src/r2-events.ts
var MAX_PULL_REPLY_BYTES = 24 * 1024 * 1024;
var MAX_PULL_MESSAGES = 100;
var MAX_LEASE_ID_BYTES = 4096;
var MAX_EVENT_MESSAGE_BYTES = 1024 * 1024;
var MAX_EVENT_KEY_BYTES = 1024;
var STRICT_UTF83 = new TextDecoder("utf-8", { fatal: true });
var ENCODER3 = new TextEncoder();
var PullReplyError = class extends Error {
  /** Why. */
  kind;
  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind, message) {
    super(message);
    this.name = "PullReplyError";
    this.kind = kind;
  }
};
var EventParseError = class extends Error {
  /** Why. */
  kind;
  /**
   * Creates the error.
   *
   * @param kind - Why.
   * @param message - Detail.
   */
  constructor(kind, message) {
    super(message);
    this.name = "EventParseError";
    this.kind = kind;
  }
};
function isObject2(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function json(bytes) {
  try {
    return JSON.parse(STRICT_UTF83.decode(bytes));
  } catch {
    return void 0;
  }
}
function decodeBase64(text2) {
  const trimmed = text2.trim();
  if (trimmed.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/.test(trimmed)) return null;
  try {
    const binary = atob(trimmed);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}
function decodeBody(body) {
  const decoded = decodeBase64(body);
  if (decoded !== null && json(decoded) !== void 0) return decoded;
  return ENCODER3.encode(body);
}
function refusalText(errors) {
  if (!Array.isArray(errors)) return "";
  return errors.map((entry) => {
    if (!isObject2(entry)) return "";
    const code = Number.isSafeInteger(entry["code"]) ? String(entry["code"]) : "";
    const message = typeof entry["message"] === "string" ? entry["message"] : "";
    return `${code} ${message}`.trim();
  }).join("; ");
}
function parsePullReply(reply) {
  if (reply.length > MAX_PULL_REPLY_BYTES) {
    throw new PullReplyError("too_large", `queue pull reply is over ${MAX_PULL_REPLY_BYTES} bytes`);
  }
  const value = json(reply);
  if (value === void 0) throw new PullReplyError("malformed", "queue pull reply is not JSON");
  if (!isObject2(value)) {
    throw new PullReplyError("malformed", "a pull reply and its messages are JSON objects");
  }
  const result = value["result"] ?? null;
  if (result !== null && !isObject2(result)) {
    throw new PullReplyError("malformed", "a pull reply and its messages are JSON objects");
  }
  const listed = result === null ? void 0 : result["messages"];
  if (Array.isArray(listed) && listed.some((m) => !isObject2(m))) {
    throw new PullReplyError("malformed", "a pull reply and its messages are JSON objects");
  }
  if (typeof value["success"] !== "boolean") {
    throw new PullReplyError("malformed", "the reply does not say whether it succeeded");
  }
  if (value["errors"] !== void 0 && !Array.isArray(value["errors"])) {
    throw new PullReplyError("malformed", "errors is not a list");
  }
  if (!value["success"]) throw new PullReplyError("refused", refusalText(value["errors"]));
  if (listed !== void 0 && listed !== null && !Array.isArray(listed)) {
    throw new PullReplyError("malformed", "messages is not a list");
  }
  const messages = listed ?? [];
  if (messages.length > MAX_PULL_MESSAGES) {
    throw new PullReplyError(
      "too_many_messages",
      `queue pull reply lists more than ${MAX_PULL_MESSAGES} messages`
    );
  }
  return messages.map((message) => {
    const body = message["body"];
    const leaseId = message["lease_id"];
    if (typeof body !== "string" || typeof leaseId !== "string") {
      throw new PullReplyError("malformed", "a message has no body or lease id");
    }
    if (leaseId === "" || ENCODER3.encode(leaseId).length > MAX_LEASE_ID_BYTES) {
      throw new PullReplyError("malformed", "bad lease id");
    }
    return { body: decodeBody(body), leaseId };
  });
}
function parseR2Event(body, scope) {
  if (body.length > MAX_EVENT_MESSAGE_BYTES) {
    throw new EventParseError("too_large", `event is over ${MAX_EVENT_MESSAGE_BYTES} bytes`);
  }
  const value = json(body);
  if (value === void 0) throw new EventParseError("malformed", "the event is not JSON");
  if (!isObject2(value) || !isObject2(value["object"])) {
    throw new EventParseError("malformed", "an R2 event and its object are JSON objects");
  }
  const object = value["object"];
  const { account, action, bucket, eventTime } = value;
  const { key, size, eTag } = object;
  if (typeof action !== "string" || typeof bucket !== "string" || typeof key !== "string" || account !== void 0 && account !== null && typeof account !== "string" || eventTime !== void 0 && eventTime !== null && typeof eventTime !== "string" || size !== void 0 && size !== null && !(Number.isSafeInteger(size) && size >= 0) || eTag !== void 0 && eTag !== null && typeof eTag !== "string") {
    throw new EventParseError("malformed", "an event field has the wrong type");
  }
  if (typeof account === "string" && account !== scope.account || bucket !== scope.bucket) {
    return [];
  }
  if (!key.startsWith(scope.prefix)) return [];
  if (ENCODER3.encode(key).length > MAX_EVENT_KEY_BYTES || key.includes("\0")) {
    throw new EventParseError("bad_key", "the event key is too long or holds NUL");
  }
  const relative = key.slice(scope.prefix.length);
  if (relative === "") return [];
  const time = typeof eventTime === "string" ? eventTime : null;
  let change;
  switch (action) {
    case "PutObject":
    case "CopyObject":
    case "CompleteMultipartUpload": {
      change = { key: relative, kind: "upserted" };
      if (typeof size === "number") {
        const info = { key: relative, size };
        if (typeof eTag === "string" && eTag !== "") {
          info.etag = quoted(eTag);
          info.signature = info.etag;
        }
        change.info = info;
      }
      break;
    }
    case "DeleteObject":
    case "LifecycleDeletion":
      change = { key: relative, kind: "removed" };
      break;
    default:
      change = { key: relative, kind: "changed" };
  }
  return [{ change, time, sequencer: null }];
}

// src/queue.ts
var API_BASE = "https://api.cloudflare.com/client/v4";
var PULL_BATCH = 10;
var DEADLINE_MS = 6e4;
function isHexId2(value) {
  return /^[0-9a-fA-F]{32}$/.test(value);
}
function isApiToken(token2) {
  return /^[\x21-\x7e]{1,1024}$/.test(token2);
}
var CloudflareQueue = class {
  /** `…/accounts/<account>/queues/<queue>/messages`. */
  #messagesUrl;
  /** The API token. */
  #token;
  /** Sends requests. */
  #fetch;
  /**
   * A queue client. Nothing is sent until the first call.
   *
   * @param settings - Account, queue and token.
   * @param fetcher - How requests are sent.
   * @throws {PluginError} `invalid_params` for a malformed id or token.
   */
  constructor(settings, fetcher) {
    if (!isHexId2(settings.account) || !isHexId2(settings.queue)) {
      throw PluginError2.fromWire("invalid_params", "the account and queue ids are 32 hex digits");
    }
    if (!isApiToken(settings.token)) {
      throw PluginError2.fromWire("invalid_params", "the queue API token is not valid");
    }
    const base = (settings.apiBase ?? API_BASE).replace(/\/+$/, "");
    this.#messagesUrl = `${base}/accounts/${settings.account.toLowerCase()}/queues/${settings.queue.toLowerCase()}/messages`;
    this.#token = settings.token;
    this.#fetch = fetcher;
  }
  /**
   * Posts one call and reads its reply.
   *
   * @param action - `pull` or `ack`.
   * @param body - The JSON body.
   * @returns The messages the reply lists.
   */
  async #post(action, body) {
    const abort = new AbortController();
    const timer = setTimeout(() => {
      abort.abort();
    }, DEADLINE_MS);
    let reply;
    try {
      reply = await this.#fetch(`${this.#messagesUrl}/${action}`, {
        method: "POST",
        headers: { authorization: `Bearer ${this.#token}`, "content-type": "application/json" },
        body: JSON.stringify(body),
        signal: abort.signal,
        redirect: "manual"
      });
    } catch (err) {
      throw PluginError2.fromWire(
        "unavailable",
        `notification queue ${action}: ${abort.signal.aborted ? "no reply before the deadline" : String(err)}`
      );
    } finally {
      clearTimeout(timer);
    }
    const bytes = await readReply(reply, MAX_PULL_REPLY_BYTES);
    let detail = "";
    try {
      const messages = parsePullReply(bytes);
      if (reply.ok) return messages;
    } catch (err) {
      if (!(err instanceof PullReplyError)) throw err;
      detail = err.message;
      if (reply.ok) {
        throw PluginError2.fromWire("internal", `notification queue ${action}: ${detail}`);
      }
    }
    const code = reply.status === 401 || reply.status === 403 ? "forbidden" : "unavailable";
    throw PluginError2.fromWire(
      code,
      `notification queue ${action}: HTTP ${reply.status}${detail === "" ? "" : ` ${detail}`}`
    );
  }
  /**
   * Leases up to `max` messages.
   *
   * @param max - Most messages.
   * @returns The messages; Queues reports no drops, so `missed` is false.
   */
  async receive(max) {
    const messages = await this.#post("pull", {
      batch_size: Math.min(Math.max(max, 1), PULL_BATCH),
      visibility_timeout_ms: QUEUE_LEASE_MS
    });
    return {
      messages: messages.map((message) => ({ body: message.body, receipt: message.leaseId })),
      missed: false
    };
  }
  /**
   * Acknowledges handled messages.
   *
   * @param receipts - Their leases.
   * @returns Resolves once acknowledged.
   */
  async delete(receipts) {
    if (receipts.length === 0) return;
    await this.#post("ack", { acks: receipts.map((lease_id) => ({ lease_id })), retries: [] });
  }
  /**
   * Hands messages back for the next pull.
   *
   * @param receipts - Their leases.
   * @returns Resolves once handed back.
   */
  async release(receipts) {
    if (receipts.length === 0) return;
    await this.#post("ack", {
      acks: [],
      retries: receipts.map((lease_id) => ({ lease_id, delay_seconds: 0 }))
    });
  }
};

// src/provision.ts
var DEADLINE_MS2 = 3e4;
var JURISDICTIONS = ["default", "eu", "fedramp"];
function parseJurisdiction(value) {
  if (value === void 0 || value === null || value === "") return "default";
  return JURISDICTIONS.find((j) => j === value) ?? null;
}
function endpointFor(account, jurisdiction) {
  switch (jurisdiction) {
    case "default":
      return `https://${account}.r2.cloudflarestorage.com`;
    case "eu":
      return `https://${account}.eu.r2.cloudflarestorage.com`;
    case "fedramp":
      return `https://${account}.fedramp.r2.cloudflarestorage.com`;
  }
}
function grantToken(grant) {
  if (grant.kind === "none") return null;
  const token2 = (grant.token ?? "").trim();
  return token2 === "" ? null : token2;
}
function refusal(step, status, err) {
  const code = status === 401 ? "unauthorized" : status === 403 ? "forbidden" : status === 429 ? "rate_limited" : status >= 400 && status <= 499 ? "invalid_params" : "unavailable";
  return PluginError3.fromWire(code, `could not ${step}: ${err.message}`);
}
var R2Provisioning = class {
  /** The API base. */
  #apiBase;
  /** Sends requests. */
  #fetch;
  /** The instance as stored so far. */
  #state;
  /**
   * A setup.
   *
   * @param state - The instance's settings and secrets so far.
   * @param fetcher - How requests are sent.
   * @param apiBase - The API base; {@link API_BASE} when absent.
   */
  constructor(state, fetcher, apiBase = API_BASE) {
    this.#apiBase = apiBase.replace(/\/+$/, "");
    this.#fetch = fetcher;
    this.#state = state;
  }
  /**
   * The id of the token an earlier setup minted, when one is recorded.
   *
   * @returns The id, lower case, or `null`.
   */
  #previousToken() {
    const id = (this.#state.secrets["access_key_id"] ?? "").trim().toLowerCase();
    return isHexId(id) ? id : null;
  }
  /**
   * The jurisdiction setting.
   *
   * @returns It.
   * @throws {PluginError} `invalid_params` for an unknown one.
   */
  #jurisdiction() {
    const jurisdiction = parseJurisdiction(this.#state.config["jurisdiction"]);
    if (jurisdiction === null) {
      throw PluginError3.fromWire("invalid_params", "r2 setup: unknown jurisdiction");
    }
    return jurisdiction;
  }
  /**
   * Calls the API.
   *
   * @param token - The bearer token.
   * @param method - HTTP method.
   * @param path - Path under the API base.
   * @param init - Extra headers and a JSON body.
   * @returns The status and the bounded body.
   */
  async #call(token2, method, path, init = {}) {
    const abort = new AbortController();
    const timer = setTimeout(() => {
      abort.abort();
    }, DEADLINE_MS2);
    const headers = { authorization: `Bearer ${token2}`, ...init.headers };
    const request = { method, headers, signal: abort.signal, redirect: "manual" };
    if (init.body !== void 0) {
      headers["content-type"] = "application/json";
      request.body = JSON.stringify(init.body);
    }
    try {
      const reply = await this.#fetch(`${this.#apiBase}${path}`, request);
      return { status: reply.status, bytes: await readReply(reply, MAX_API_REPLY_BYTES) };
    } catch (err) {
      if (err instanceof PluginError3) throw err;
      throw PluginError3.fromWire(
        "unavailable",
        `the Cloudflare API: ${abort.signal.aborted ? "no reply before the deadline" : String(err)}`
      );
    } finally {
      clearTimeout(timer);
    }
  }
  /**
   * The account the setup works in: the setting, else the only account
   * the token reaches.
   *
   * @param token - The pasted token.
   * @returns The account id, lower case.
   */
  async #account(token2) {
    const given = String(this.#state.config["account_id"] ?? "").trim();
    if (given !== "") {
      if (!isHexId(given)) {
        throw PluginError3.fromWire("invalid_params", "Cloudflare account id must be 32 hex digits");
      }
      return given.toLowerCase();
    }
    const { status, bytes } = await this.#call(token2, "GET", "/accounts");
    let accounts;
    try {
      accounts = parseAccounts(bytes);
    } catch (err) {
      if (err instanceof ApiReplyError) throw refusal("list accounts", status, err);
      throw err;
    }
    if (accounts.length === 1) return accounts[0].id;
    throw PluginError3.fromWire(
      "invalid_params",
      accounts.length === 0 ? "the token can see no account; enter the account ID" : `the token can see ${accounts.length} accounts; enter the account ID of the one to use`
    );
  }
  /**
   * Creates (or reuses) the bucket and mints its token.
   *
   * @param request - The grant.
   * @returns The settings and S3 credentials to store, and a summary.
   */
  async provision(request) {
    const token2 = grantToken(request.grant);
    if (token2 === null) {
      throw PluginError3.fromWire("invalid_params", "the guided setup needs a Cloudflare API token");
    }
    const bucket = String(this.#state.config["bucket"] ?? "").trim();
    if (bucket === "") throw PluginError3.fromWire("invalid_params", "choose a bucket name");
    const problem = bucketNameProblem(bucket);
    if (problem !== null) throw PluginError3.fromWire("invalid_params", problem);
    const jurisdiction = this.#jurisdiction();
    const account = await this.#account(token2);
    const base = `/accounts/${account}`;
    const summary = [];
    const step = (name, status, read) => {
      try {
        return read();
      } catch (err) {
        if (err instanceof ApiReplyError) throw refusal(name, status, err);
        throw err;
      }
    };
    const created = await this.#call(token2, "POST", `${base}/r2/buckets`, {
      body: { name: bucket },
      ...jurisdiction === "default" ? {} : { headers: { "cf-r2-jurisdiction": jurisdiction } }
    });
    const outcome = step(
      "create the bucket",
      created.status,
      () => parseBucketCreated(created.bytes)
    );
    summary.push(
      outcome === "created" ? `Created bucket ${bucket}` : `Using your existing bucket ${bucket}`
    );
    const groups = await this.#call(
      token2,
      "GET",
      `${base}/tokens/permission_groups?name=${encodeURIComponent(BUCKET_ITEM_WRITE)}`
    );
    const group = step(
      "read the token permissions",
      groups.status,
      () => findPermissionGroup(groups.bytes, BUCKET_ITEM_WRITE)
    );
    if (group === null) {
      throw PluginError3.fromWire(
        "forbidden",
        `the token cannot grant "${BUCKET_ITEM_WRITE}"; give it Account API Tokens Edit`
      );
    }
    const mintedReply = await this.#call(token2, "POST", `${base}/tokens`, {
      body: tokenRequest(
        `Bookclerk ${bucket}`,
        group,
        bucketResource(account, jurisdiction, bucket)
      )
    });
    const minted = step(
      "create the bucket's token",
      mintedReply.status,
      () => parseMintedToken(mintedReply.bytes)
    );
    summary.push(`Created an API token that can read and write only ${bucket}`);
    const previous = this.#previousToken();
    if (previous !== null && previous !== minted.id) {
      const deleted = await this.#call(token2, "DELETE", `${base}/tokens/${previous}`);
      try {
        parseDone(deleted.bytes);
        summary.push("Deleted the token an earlier setup created");
      } catch (err) {
        if (!(err instanceof ApiReplyError)) throw err;
        if (deleted.status !== 404) {
          summary.push(
            `Could not delete the earlier token ${previous}; delete it in the Cloudflare dashboard`
          );
        }
      }
    }
    return provisioned({
      settings: { account_id: account, bucket, jurisdiction },
      secrets: { access_key_id: minted.id, secret_access_key: await sha256Hex(minted.value) },
      summary
    });
  }
  /**
   * Deletes the token the setup minted. Nothing recorded is nothing to do.
   *
   * @param request - The grant.
   * @returns Resolves once the token is gone.
   */
  async deprovision(request) {
    const previous = this.#previousToken();
    if (previous === null) return;
    const token2 = grantToken(request.grant);
    if (token2 === null) {
      throw PluginError3.fromWire(
        "unauthorized",
        "deleting the bucket's token needs a Cloudflare API token with Account API Tokens Edit"
      );
    }
    const account = String(this.#state.config["account_id"] ?? "").trim();
    if (account === "") throw PluginError3.fromWire("invalid_params", "the account ID is not set");
    if (!isHexId(account)) {
      throw PluginError3.fromWire("invalid_params", "Cloudflare account id must be 32 hex digits");
    }
    const { status, bytes } = await this.#call(
      token2,
      "DELETE",
      `/accounts/${account.toLowerCase()}/tokens/${previous}`
    );
    try {
      parseDone(bytes);
    } catch (err) {
      if (!(err instanceof ApiReplyError)) throw err;
      if (status === 404) return;
      throw refusal("delete the bucket's token", status, err);
    }
  }
};

// node_modules/@bookclerk/bucket-store/src/store.ts
import {
  PluginError as PluginError4
} from "@bookclerk/plugin-sdk/workerd";

// node_modules/@bookclerk/bucket-store/src/sigv4.ts
var EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
var ENCODER4 = new TextEncoder();
function percent(byte) {
  return `%${byte.toString(16).toUpperCase().padStart(2, "0")}`;
}
function uriEncode(text2, keepSlash) {
  let out = "";
  for (const byte of ENCODER4.encode(text2)) {
    const unreserved = byte >= 65 && byte <= 90 || byte >= 97 && byte <= 122 || byte >= 48 && byte <= 57 || byte === 45 || byte === 46 || byte === 95 || byte === 126;
    if (unreserved || keepSlash && byte === 47) out += String.fromCharCode(byte);
    else out += percent(byte);
  }
  return out;
}
function objectPath(bucket, key) {
  return key === "" ? `/${uriEncode(bucket, false)}` : `/${uriEncode(bucket, false)}/${uriEncode(key, true)}`;
}
function canonicalQuery(url) {
  const pairs = [];
  for (const [name, value] of url.searchParams) {
    pairs.push([uriEncode(name, false), uriEncode(value, false)]);
  }
  pairs.sort(
    (a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0
  );
  return pairs.map(([name, value]) => `${name}=${value}`).join("&");
}
function amzDate(now) {
  return now.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}/, "");
}
function canonicalRequest(input, headers) {
  const names = Object.keys(headers).sort();
  const lines = names.map(
    (name) => `${name}:${(headers[name] ?? "").trim().replace(/ +/g, " ")}
`
  );
  const signedHeaders = names.join(";");
  const request = [
    input.method,
    // The URL keeps the path exactly as built (already encoded once).
    input.url.pathname,
    canonicalQuery(input.url),
    lines.join(""),
    signedHeaders,
    input.payloadSha256
  ].join("\n");
  return { request, signedHeaders };
}
async function signRequest(input, credentials) {
  const date = amzDate(input.now);
  const day = date.slice(0, 8);
  const headers = {};
  for (const [name, value] of Object.entries(input.headers)) headers[name.toLowerCase()] = value;
  headers["host"] = input.url.host;
  headers["x-amz-date"] = date;
  headers["x-amz-content-sha256"] = input.payloadSha256;
  if (credentials.sessionToken !== void 0 && credentials.sessionToken !== "") {
    headers["x-amz-security-token"] = credentials.sessionToken;
  }
  const service = input.service ?? "s3";
  const { request, signedHeaders } = canonicalRequest(input, headers);
  const scope = `${day}/${input.region}/${service}/aws4_request`;
  const toSign = ["AWS4-HMAC-SHA256", date, scope, await sha256Hex(request)].join("\n");
  let key = await hmacSha256(ENCODER4.encode(`AWS4${credentials.secretAccessKey}`), day);
  key = await hmacSha256(key, input.region);
  key = await hmacSha256(key, service);
  key = await hmacSha256(key, "aws4_request");
  const signature = hex(await hmacSha256(key, toSign));
  headers["authorization"] = `AWS4-HMAC-SHA256 Credential=${credentials.accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;
  delete headers["host"];
  return headers;
}

// node_modules/@bookclerk/bucket-store/src/store.ts
var ATTEMPTS = 4;
var MULTIPART_PART_SIZE = 8 * 1024 * 1024;
var MAX_PARTS = 1e4;
var PART_REQUEST_BUDGET = 900;
var MAX_PART_BYTES = 64 * 1024 * 1024;
var MAX_OBJECT_BYTES = MAX_PART_BYTES * PART_REQUEST_BUDGET;
var COPY_OBJECT_MAX_BYTES = 5 * 1024 * 1024 * 1024;
var COPY_PART_BYTES = 1024 * 1024 * 1024;
var MAX_EMPTY_HOPS = 8;
var SEND_DEADLINE_MS = 3e5;
var MAX_SIDECAR_BYTES = 4096;
var SIDECAR_FOLDER = ".bookclerk-integrity/";
var PROBE_MISMATCH = '"bookclerk-probe-mismatch"';
var fail = (code, message) => PluginError4.fromWire(code, message);
function normalizePrefix(prefix) {
  let trimmed = prefix.trim();
  while (trimmed.startsWith("/")) trimmed = trimmed.slice(1);
  if (trimmed === "") return "";
  return trimmed.endsWith("/") ? trimmed : `${trimmed}/`;
}
function partSizeFor(floor, declared) {
  let size = floor;
  if (declared !== void 0 && declared > size * PART_REQUEST_BUDGET) {
    const mib = 1024 * 1024;
    size = Math.max(size, Math.ceil(declared / PART_REQUEST_BUDGET / mib) * mib);
  }
  if (size > MAX_PART_BYTES) {
    throw fail("payload_too_large", `object length ${declared ?? 0} is too large for one write`);
  }
  return size;
}
function headerSafe(value) {
  return value === value.trim() && /^[\x20-\x7e]*$/.test(value);
}
function sidecarKey(fullKey, etag) {
  return `${fullKey}${SIDECAR_FOLDER}${hex(new TextEncoder().encode(etag))}.json`;
}
function isSidecar(fullKey) {
  return fullKey.includes(SIDECAR_FOLDER);
}
function deleteCondition(etag) {
  const value = quoted(etag);
  return /^"[\x21\x23-\x29\x2b\x2d-\x7e]+"$/.test(value) ? value : null;
}
function parseSidecar(bytes, etag) {
  let value;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value;
  if (record["etag"] !== etag) return null;
  const out = { etag };
  if (typeof record["sha256_hex"] === "string") out.sha256_hex = record["sha256_hex"];
  if (typeof record["commit_token"] === "string") out.commit_token = record["commit_token"];
  return out;
}
function httpDateMs(value) {
  if (value === null) return void 0;
  const ms = Date.parse(value);
  return Number.isFinite(ms) && ms >= 0 ? ms : void 0;
}
function conditionHeaders(condition) {
  if (condition === null) return {};
  return condition.kind === "ifNoneMatch" ? { "if-none-match": "*" } : { "if-match": condition.etag };
}
function virtualHostable(bucket) {
  return /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(bucket);
}
function refusedPrecondition(reply) {
  return reply.status === 412 || reply.status === 409;
}
function inconclusive(reply) {
  const { status } = reply;
  return status === 401 || status === 403 || status === 429 || status >= 500 && status !== 501;
}
var BucketStore = class {
  /** Copies run on the service. */
  serverCopy = true;
  /**
   * Conditional writes are atomic where the service enforces them; on a
   * store a probe finds does not, each checks first (see the module docs).
   */
  conditionalWrites = "atomic";
  /** UTF-8 bytes of the prefix. */
  prefixBytes;
  /** The bucket's name. */
  bucket;
  /** The normalized prefix (empty or ending in `/`). */
  prefix;
  /** The origin requests go to (with the bucket in front when virtual). */
  #origin;
  /** Whether the bucket is in the host name rather than the path. */
  #virtual;
  /** Where the access key comes from. */
  #credentials;
  /** The region requests are signed for. */
  #region;
  /** The service's name in errors. */
  #label;
  /** Whether write conditions need the probe first. */
  #probeConditions;
  /** The probe's answer, once asked. */
  #conditionsHold = null;
  /** Whether a delete's `If-Match` needs its own probe first. */
  #probeDeletes;
  /** The delete probe's answer, once asked. */
  #deletesHold = null;
  /** What the store runs on. */
  #runtime;
  /**
   * A store for a bucket. Nothing is sent until the first call.
   *
   * @param settings - Endpoint, bucket, prefix, key and how to address it.
   * @param runtime - `fetch` and the test knobs.
   * @throws {PluginError} `invalid_params` for an endpoint that is not a
   *   plain https origin (or http, with `allowHttp`), an empty bucket or
   *   key, or a prefix no key could be stored under.
   */
  constructor(settings, runtime) {
    const label = settings.label ?? "S3";
    let endpoint;
    try {
      endpoint = new URL(settings.endpoint);
    } catch {
      throw fail("invalid_params", `the ${label} endpoint is not a URL`);
    }
    if (endpoint.protocol !== "https:" && (endpoint.protocol !== "http:" || settings.allowHttp !== true) || endpoint.username !== "" || endpoint.password !== "" || endpoint.search !== "" || endpoint.hash !== "" || endpoint.pathname !== "/" && endpoint.pathname !== "") {
      throw fail(
        "invalid_params",
        `the ${label} endpoint must be a plain ${settings.allowHttp === true ? "http(s)" : "https"} origin`
      );
    }
    const bucket = settings.bucket.trim();
    if (bucket === "") throw fail("invalid_params", `the ${label} bucket is empty`);
    const credentials = settings.credentials;
    if (typeof credentials !== "function") {
      if (credentials.accessKeyId === "" || credentials.secretAccessKey === "") {
        throw fail("invalid_params", `the ${label} access key is empty`);
      }
    }
    const prefix = normalizePrefix(settings.prefix);
    if (prefix !== "") {
      const problem = keyProblem(prefix);
      if (problem !== null) throw fail("invalid_params", `${label} prefix: ${problem}`);
    }
    this.#virtual = settings.addressing === "virtual" && virtualHostable(bucket);
    this.#origin = this.#virtual ? `${endpoint.protocol}//${bucket}.${endpoint.host}` : endpoint.origin;
    this.#credentials = typeof credentials === "function" ? credentials : () => Promise.resolve(credentials);
    this.#region = settings.region ?? "auto";
    this.#label = label;
    this.#probeConditions = settings.conditions === "probe";
    this.#probeDeletes = settings.deleteConditions !== "enforced";
    this.#runtime = runtime;
    this.bucket = bucket;
    this.prefix = prefix;
    this.prefixBytes = new TextEncoder().encode(prefix).length;
  }
  // -------------------------------------------------------------------------
  // Plumbing
  // -------------------------------------------------------------------------
  /**
   * Waits before try `attempt + 1`: 250 ms, 500 ms, 1 s.
   *
   * @param attempt - The try that failed, from 1.
   * @returns Resolves after the wait.
   */
  async #backoff(attempt) {
    const ms = 250 * 2 ** Math.min(Math.max(attempt - 1, 0), 4);
    const sleep = this.#runtime.sleep ?? ((wait) => new Promise((resolve) => {
      setTimeout(resolve, wait);
    }));
    await sleep(ms);
  }
  /**
   * The full key of a host key.
   *
   * @param key - The host key.
   * @returns The prefixed key.
   * @throws {PluginError} `invalid_params` for a key the service cannot
   *   hold or a reply could not carry back.
   */
  #full(key) {
    const full = `${this.prefix}${key}`;
    const problem = keyProblem(full);
    if (problem !== null) throw fail("invalid_params", `${key}: ${problem}`);
    if (full.split("/").some((segment) => segment === "." || segment === "..")) {
      throw fail("invalid_params", `${key}: a dot segment would be resolved away`);
    }
    return full;
  }
  /**
   * Signs and sends one request, trying a retryable one again on a 5xx, a
   * 429 or a network failure.
   *
   * @param call - The request.
   * @returns The last reply.
   */
  async #send(call) {
    const path = this.#virtual ? call.key === "" ? "/" : `/${uriEncode(call.key, true)}` : objectPath(this.bucket, call.key);
    const url = new URL(`${this.#origin}${path}`);
    for (const [name, value] of call.query ?? []) url.searchParams.append(name, value);
    const payload = call.body === void 0 ? EMPTY_SHA256 : await sha256Hex(call.body);
    for (let attempt = 1; ; attempt++) {
      let credentials;
      try {
        credentials = await this.#credentials();
      } catch (err) {
        if (err instanceof PluginError4) throw err;
        throw remote(call.what, err);
      }
      const headers = await signRequest(
        {
          method: call.method,
          url,
          headers: call.headers ?? {},
          payloadSha256: payload,
          region: this.#region,
          now: (this.#runtime.now ?? (() => /* @__PURE__ */ new Date()))()
        },
        credentials
      );
      const abort = new AbortController();
      const timer = setTimeout(() => {
        abort.abort();
      }, SEND_DEADLINE_MS);
      let reply = null;
      let failure = null;
      try {
        const init = {
          method: call.method,
          headers,
          signal: abort.signal,
          redirect: "manual"
        };
        if (call.body !== void 0) init.body = call.body;
        reply = await this.#runtime.fetch(url.toString(), init);
      } catch (err) {
        failure = abort.signal.aborted ? "no reply before the deadline" : err;
      } finally {
        clearTimeout(timer);
      }
      const retryable = reply === null || reply.status === 429 || reply.status >= 500 && reply.status <= 599;
      if (!call.retry || !retryable || attempt >= ATTEMPTS) {
        if (reply === null) throw remote(call.what, failure);
        return reply;
      }
      if (reply !== null) await discard(reply.body);
      await this.#backoff(attempt);
    }
  }
  /**
   * The error a failed reply stands for.
   *
   * @param reply - The reply (status not 2xx).
   * @param what - The operation.
   * @param key - The host key, when the call was about one object.
   * @returns The error.
   */
  async #failure(reply, what, key) {
    const error = parseErrorReply(await readReply(reply, MAX_S3_REPLY_BYTES));
    const said = `${this.#label} ${what}: ${reply.status}${error.code === "" ? "" : ` ${error.code}`}${error.message === "" ? "" : ` ${error.message}`}`;
    if (reply.status === 404 && error.code === "NoSuchBucket") {
      return fail("internal", `${said} (the bucket ${this.bucket} does not exist)`);
    }
    if (reply.status === 404) return fail("not_found", key ?? said);
    if (reply.status === 412) return fail("conflict", `${key ?? what}: precondition failed`);
    if (reply.status === 401 || reply.status === 403) return fail("forbidden", said);
    if (reply.status === 429) return fail("rate_limited", said);
    if (error.code === "EntityTooLarge") return fail("payload_too_large", said);
    if (reply.status >= 500) return fail("unavailable", said);
    return fail("internal", said);
  }
  /**
   * Reads a successful reply with an `s3-xml` reader.
   *
   * @param reply - The reply.
   * @param what - The operation.
   * @param parse - The reader.
   * @returns What the reader returns.
   */
  async #parse(reply, what, parse) {
    const bytes = await readReply(reply, MAX_S3_REPLY_BYTES);
    try {
      return parse(bytes);
    } catch (err) {
      if (err instanceof S3ReplyError) throw remote(what, err.message);
      throw err;
    }
  }
  /**
   * The quoted ETag a reply carries.
   *
   * @param reply - The reply.
   * @param what - The operation.
   * @returns The ETag.
   */
  #etagOf(reply, what) {
    const etag = (reply.headers.get("etag") ?? "").trim();
    if (etag === "" || !headerSafe(etag)) throw remote(what, "the reply has no usable ETag");
    return quoted(etag);
  }
  /**
   * The digest and token a sidecar holds for `fullKey` at `etag`.
   *
   * @param fullKey - The object's full key.
   * @param etag - Its ETag now.
   * @returns The record, or `null`.
   */
  async #readSidecar(fullKey, etag) {
    const reply = await this.#send({
      method: "GET",
      key: sidecarKey(fullKey, etag),
      retry: true,
      what: "read integrity"
    });
    if (reply.status === 404) {
      await discard(reply.body);
      return null;
    }
    if (!reply.ok) throw await this.#failure(reply, "read integrity");
    return parseSidecar(await readReply(reply, MAX_SIDECAR_BYTES), etag);
  }
  /**
   * Records a body's digest and token in a sidecar bound to its ETag.
   *
   * @param fullKey - The object's full key.
   * @param record - The record.
   * @returns Resolves once stored.
   */
  async #writeSidecar(fullKey, record) {
    if (record.sha256_hex === void 0 && record.commit_token === void 0) return;
    const body = new TextEncoder().encode(JSON.stringify(record));
    const reply = await this.#send({
      method: "PUT",
      key: sidecarKey(fullKey, record.etag),
      headers: { "content-type": "application/json" },
      body,
      retry: true,
      what: "write integrity"
    });
    if (!reply.ok) throw await this.#failure(reply, "write integrity");
    await discard(reply.body);
  }
  /**
   * Removes every sidecar of `fullKey`, and the older single-file record.
   *
   * @param fullKey - The object's full key.
   * @returns Resolves once they are gone.
   */
  async #dropSidecars(fullKey) {
    if (isSidecar(fullKey)) return;
    const folder = `${fullKey}${SIDECAR_FOLDER}`;
    let token2;
    for (let page = 0; page < 64; page++) {
      const query = [
        ["list-type", "2"],
        ["prefix", folder],
        ["max-keys", "1000"]
      ];
      if (token2 !== void 0) query.push(["continuation-token", token2]);
      const reply = await this.#send({ method: "GET", key: "", query, retry: true, what: "list" });
      if (!reply.ok) throw await this.#failure(reply, "list");
      const listed = await this.#parse(reply, "list", (bytes) => parseListResult(bytes, 1e3));
      for (const object of listed.objects) {
        if (!object.key.startsWith(folder)) continue;
        await this.#deleteFull(object.key);
      }
      if (listed.nextToken === void 0 || listed.nextToken === token2) break;
      token2 = listed.nextToken;
    }
    await this.#deleteFull(`${fullKey}.bookclerk-meta.json`).catch(() => void 0);
  }
  /**
   * Deletes one full key; a missing object is not an error.
   *
   * @param fullKey - The key.
   * @returns Resolves once it is gone.
   */
  async #deleteFull(fullKey) {
    const reply = await this.#send({ method: "DELETE", key: fullKey, retry: true, what: "delete" });
    if (reply.ok || reply.status === 404) {
      await discard(reply.body);
      return;
    }
    throw await this.#failure(reply, "delete");
  }
  /**
   * The object a reply's headers describe.
   *
   * @param key - The host key.
   * @param fullKey - Its full key.
   * @param reply - A HEAD or GET reply.
   * @param size - The object's whole size.
   * @returns The object, the sidecar consulted when its digest is not in
   *   its metadata.
   */
  async #objectOf(key, fullKey, reply, size) {
    const out = { key, size };
    const etag = (reply.headers.get("etag") ?? "").trim();
    const type = reply.headers.get("content-type");
    if (type !== null && type !== "") out.contentType = type;
    const modified = httpDateMs(reply.headers.get("last-modified"));
    if (modified !== void 0) out.modifiedAtMs = modified;
    let sha = reply.headers.get("x-amz-meta-sha256");
    let token2 = reply.headers.get("x-amz-meta-commit-token");
    if (etag !== "") {
      out.etag = quoted(etag);
      out.signature = out.etag;
      if (sha === null && !isSidecar(fullKey)) {
        const record = await this.#readSidecar(fullKey, out.etag);
        sha = record?.sha256_hex ?? null;
        token2 ??= record?.commit_token ?? null;
      }
    }
    const digest = sha === null ? null : parseSha256Hex(sha);
    if (digest !== null) out.sha256 = digest;
    if (token2 !== null && token2 !== "") out.commitToken = token2;
    return out;
  }
  // -------------------------------------------------------------------------
  // Writes
  // -------------------------------------------------------------------------
  /**
   * Stores `body` at `key`, in one `PutObject` when it fits in a part and
   * as a multipart upload otherwise, with the condition (when there is
   * one) sent on the request that commits the object.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @param condition - The precondition, or `null`.
   * @returns What was stored.
   */
  async #write(key, body, write, condition) {
    let reader = null;
    try {
      const full = this.#full(key);
      const expectedSha = write.sha256 === void 0 ? void 0 : hex(write.sha256);
      const declared = write.contentLength;
      if (declared !== void 0 && declared > MAX_OBJECT_BYTES) {
        throw fail(
          "payload_too_large",
          `object length ${declared} is too large for ${this.#label}`
        );
      }
      const headers = {};
      if (write.contentType !== void 0 && write.contentType !== "") {
        if (!headerSafe(write.contentType)) {
          throw fail("invalid_params", "the content type is not a valid header value");
        }
        headers["content-type"] = write.contentType;
      }
      if (write.commitToken !== void 0) {
        if (!headerSafe(write.commitToken)) {
          throw fail("invalid_params", "the commit token is not a valid header value");
        }
        headers["x-amz-meta-commit-token"] = write.commitToken;
      }
      const partSize = partSizeFor(this.#runtime.partFloor ?? MULTIPART_PART_SIZE, declared);
      const tally = new BodyTally(declared, MAX_OBJECT_BYTES);
      reader = body.getReader();
      const source = { reader, carry: new Uint8Array(0) };
      const first = await readPart(source, partSize);
      await tally.take(first);
      const second = first.length === partSize ? await readPart(source, partSize) : new Uint8Array(0);
      if (second.length === 0) {
        const digest = await tally.finish(expectedSha);
        const reply = await this.#send({
          method: "PUT",
          key: full,
          headers: { ...headers, "x-amz-meta-sha256": digest, ...conditionHeaders(condition) },
          body: first,
          // A retried conditional write could refuse its own first try.
          retry: condition === null,
          what: "put"
        });
        if (!reply.ok) throw await this.#failure(reply, "put", key);
        const etag = this.#etagOf(reply, "put");
        await discard(reply.body);
        return this.#written(tally.total, digest, etag);
      }
      await tally.take(second);
      if (expectedSha !== void 0) headers["x-amz-meta-sha256"] = expectedSha;
      return await this.#multipart(
        key,
        full,
        headers,
        condition,
        source,
        partSize,
        tally,
        [first, second],
        expectedSha
      );
    } catch (err) {
      if (reader === null) await discard(body);
      else await reader.cancel().catch(() => void 0);
      throw err;
    }
  }
  /**
   * The multipart half of {@link BucketStore.#write}.
   *
   * @param key - The host key.
   * @param full - Its full key.
   * @param headers - Type, digest and token headers for the upload.
   * @param condition - The precondition, or `null`.
   * @param source - The rest of the body.
   * @param partSize - The part size.
   * @param tally - The running length and digest (first parts taken).
   * @param firstParts - The parts already read.
   * @param expectedSha - The declared digest, as hex.
   * @returns What was stored.
   */
  async #multipart(key, full, headers, condition, source, partSize, tally, firstParts, expectedSha) {
    const created = await this.#send({
      method: "POST",
      key: full,
      query: [["uploads", ""]],
      headers,
      retry: true,
      what: "start upload"
    });
    if (!created.ok) throw await this.#failure(created, "start upload", key);
    const uploadId = await this.#parse(created, "start upload", parseUploadId);
    try {
      const etags = [];
      const upload = async (part) => {
        const number = etags.length + 1;
        if (number > MAX_PARTS || number > PART_REQUEST_BUDGET) {
          throw fail(
            "payload_too_large",
            `${this.#label} upload exceeded ${PART_REQUEST_BUDGET} parts`
          );
        }
        const reply2 = await this.#send({
          method: "PUT",
          key: full,
          query: [
            ["partNumber", String(number)],
            ["uploadId", uploadId]
          ],
          body: part,
          retry: true,
          what: `upload part ${number}`
        });
        if (!reply2.ok) throw await this.#failure(reply2, `upload part ${number}`, key);
        etags.push(this.#etagOf(reply2, `upload part ${number}`));
        await discard(reply2.body);
      };
      for (const part of firstParts) await upload(part);
      for (; ; ) {
        const part = await readPart(source, partSize);
        if (part.length === 0) break;
        await tally.take(part);
        await upload(part);
      }
      const digest = await tally.finish(expectedSha);
      const reply = await this.#send({
        method: "POST",
        key: full,
        query: [["uploadId", uploadId]],
        headers: { "content-type": "application/xml", ...conditionHeaders(condition) },
        body: new TextEncoder().encode(completeBody(etags)),
        retry: condition === null,
        what: "finish upload"
      });
      if (!reply.ok) throw await this.#failure(reply, "finish upload", key);
      const etag = await this.#parse(
        reply,
        "finish upload",
        (bytes) => parseResultEtag(bytes, "CompleteMultipartUploadResult")
      );
      if (expectedSha === void 0) {
        const record = { etag, sha256_hex: digest };
        const token2 = headers["x-amz-meta-commit-token"];
        if (token2 !== void 0) record.commit_token = token2;
        await this.#writeSidecar(full, record);
      }
      return this.#written(tally.total, digest, etag);
    } catch (err) {
      await this.#abort(full, uploadId);
      throw err;
    }
  }
  /**
   * Aborts an unfinished upload, best effort (the bucket's lifecycle rule
   * removes one that stays).
   *
   * @param full - The full key.
   * @param uploadId - The upload.
   * @returns Resolves once tried.
   */
  async #abort(full, uploadId) {
    try {
      const reply = await this.#send({
        method: "DELETE",
        key: full,
        query: [["uploadId", uploadId]],
        retry: true,
        what: "abort upload"
      });
      await discard(reply.body);
    } catch {
    }
  }
  /**
   * What a write reports.
   *
   * @param total - Bytes stored.
   * @param digest - The body's SHA-256, as hex.
   * @param etag - The stored object's ETag.
   * @returns The report.
   */
  #written(total, digest, etag) {
    const out = { bytesWritten: total, etag };
    const sha = parseSha256Hex(digest);
    if (sha !== null) out.sha256 = sha;
    return out;
  }
  // -------------------------------------------------------------------------
  // ObjectStore
  // -------------------------------------------------------------------------
  /**
   * Rebuild the ETag-bound sidecar if a copy published the object before
   * its sidecar write failed. Only hash the matching published version.
   *
   * @param current - The published object's identity and expected size.
   * @param expected - The digest of the retained stage.
   */
  async repairPublishedDigest(current, expected) {
    const { key, etag, commitToken } = current;
    const { object, body } = await this.get(key, void 0);
    if (!etag || !commitToken || object.etag !== etag || object.commitToken !== commitToken || object.size !== current.size) {
      await discard(body);
      throw fail("conflict", `${key} changed before its integrity metadata could be repaired`);
    }
    const hasher = new Sha256Stream();
    await body.pipeTo(new WritableStream({ write: (chunk) => hasher.update(chunk) }));
    const digest = await hasher.finish();
    if (digest !== hex(expected)) {
      throw fail("conflict", `published bytes of ${key} differ from the staged commit`);
    }
    await this.#writeSidecar(this.#full(key), {
      etag,
      sha256_hex: digest,
      commit_token: commitToken
    });
    const repaired = await this.head(key);
    if (repaired?.etag !== etag || repaired.commitToken !== commitToken || !repaired.sha256 || hex(repaired.sha256) !== digest) {
      throw fail("conflict", `${key} changed while its integrity metadata was repaired`);
    }
  }
  /**
   * The object at `key` and the headers it was read from.
   *
   * @param key - The host key.
   * @returns Both, or `null` when there is no object.
   */
  async #stat(key) {
    const full = this.#full(key);
    const reply = await this.#send({ method: "HEAD", key: full, retry: true, what: "head" });
    if (reply.status === 404) {
      await discard(reply.body);
      return null;
    }
    if (!reply.ok) throw await this.#failure(reply, "head", key);
    await discard(reply.body);
    let size;
    try {
      size = count(reply.headers.get("content-length"), "Content-Length");
    } catch (err) {
      throw remote("head", err);
    }
    return { object: await this.#objectOf(key, full, reply, size), headers: reply.headers };
  }
  /**
   * The object at `key`, or `null` when there is none.
   *
   * @param key - The host key.
   * @returns The object.
   */
  async head(key) {
    return (await this.#stat(key))?.object ?? null;
  }
  /**
   * One page of objects under `prefix`, sidecars left out. A page whose
   * objects were all sidecars is skipped, up to {@link MAX_EMPTY_HOPS}.
   *
   * @param prefix - Key prefix.
   * @param cursor - The previous page's cursor.
   * @param limit - Most objects.
   * @returns The page.
   */
  async list(prefix, cursor, limit) {
    const full = `${this.prefix}${prefix}`;
    let token2 = cursor;
    for (let hops = 0; ; hops++) {
      const query = [
        ["list-type", "2"],
        ["prefix", full],
        ["max-keys", String(limit)]
      ];
      if (token2 !== void 0) query.push(["continuation-token", token2]);
      const reply = await this.#send({ method: "GET", key: "", query, retry: true, what: "list" });
      if (!reply.ok) {
        const err = await this.#failure(reply, "list");
        if (reply.status === 400 && token2 !== void 0) {
          throw fail("invalid_cursor", err.message);
        }
        throw err;
      }
      const listed = await this.#parse(reply, "list", (bytes) => parseListResult(bytes, limit));
      if (listed.nextToken !== void 0 && listed.nextToken === token2) {
        throw fail("invalid_cursor", `the ${this.#label} continuation token did not advance`);
      }
      const objects = [];
      for (const object of listed.objects) {
        if (!object.key.startsWith(full)) {
          throw remote("list", "the page lists a key outside the prefix");
        }
        if (isSidecar(object.key)) continue;
        const info = { key: object.key.slice(this.prefix.length), size: object.size };
        if (object.etag !== void 0) {
          info.etag = object.etag;
          info.signature = object.etag;
        }
        if (object.modifiedAtMs !== void 0) info.modifiedAtMs = object.modifiedAtMs;
        objects.push(info);
      }
      if (objects.length === 0 && listed.nextToken !== void 0 && hops < MAX_EMPTY_HOPS) {
        token2 = listed.nextToken;
        continue;
      }
      const page = { objects };
      if (listed.nextToken !== void 0) page.nextCursor = listed.nextToken;
      return page;
    }
  }
  /**
   * Streams the object at `key`, pinned to the ETag its reply reports.
   *
   * @param key - The host key.
   * @param range - The checked range, or `undefined` for all of it.
   * @returns The object and its body.
   */
  async get(key, range) {
    const full = this.#full(key);
    const call = { method: "GET", key: full, retry: true, what: "download" };
    if (range !== void 0) {
      call.headers = {
        range: range.length === void 0 ? `bytes=${range.offset}-` : `bytes=${range.offset}-${range.offset + range.length - 1}`
      };
    }
    const reply = await this.#send(call);
    if (reply.status === 404) {
      await discard(reply.body);
      throw fail("not_found", key);
    }
    if (reply.status === 416 && range !== void 0) {
      await discard(reply.body);
      const found = await this.head(key);
      if (found === null) throw fail("not_found", key);
      if (range.length === void 0 && range.offset === found.size) {
        return { object: found, body: new Blob([]).stream() };
      }
      throw fail(
        "invalid_params",
        `byte range offset ${range.offset} is past object size ${found.size}`
      );
    }
    if (!reply.ok) throw await this.#failure(reply, "download", key);
    let size;
    let offset = 0;
    let expected;
    try {
      expected = count(reply.headers.get("content-length"), "Content-Length");
      if (reply.status === 206) {
        const match = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(
          (reply.headers.get("content-range") ?? "").trim()
        );
        if (match === null) throw new S3ReplyError("a partial reply has no Content-Range");
        offset = count(match[1], "the range start");
        const end = count(match[2], "the range end");
        size = count(match[3], "the object size");
        if (end < offset || end - offset + 1 !== expected) {
          throw new S3ReplyError("Content-Range and Content-Length disagree");
        }
      } else {
        size = expected;
      }
    } catch (err) {
      await discard(reply.body);
      throw remote("download", err);
    }
    if (range !== void 0) {
      const wanted = range.length ?? size - range.offset;
      if (range.offset + wanted > size) {
        await discard(reply.body);
        throw fail("invalid_params", `byte range extends past object size ${size}`);
      }
      if (offset !== range.offset || expected !== wanted) {
        await discard(reply.body);
        throw remote("download", "the reply is not the range asked for");
      }
    } else if (reply.status !== 200) {
      await discard(reply.body);
      throw remote("download", "a whole read got a partial reply");
    }
    let object;
    try {
      object = await this.#objectOf(key, full, reply, size);
    } catch (err) {
      await discard(reply.body);
      throw err;
    }
    return { object, body: sizedBody(reply.body, expected) };
  }
  /**
   * Stores `body` at `key`, replacing what is there.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @returns What was stored.
   */
  put(key, body, write) {
    return this.#write(key, body, write, null);
  }
  /**
   * Stores `body` at `key` only while `condition` holds. Where the service
   * enforces conditions it decides as part of the write; otherwise the
   * object is checked first and the write is not atomic.
   *
   * @param key - The host key.
   * @param body - The bytes.
   * @param write - Type, length, checksum and commit token.
   * @param condition - The precondition.
   * @returns What was stored; `conflict` when the condition failed.
   */
  async putConditional(key, body, write, condition) {
    let enforced;
    try {
      enforced = await this.#conditionsEnforced();
    } catch (err) {
      await discard(body);
      throw err;
    }
    if (enforced) return this.#write(key, body, write, condition);
    let current;
    try {
      current = await this.head(key);
    } catch (err) {
      await discard(body);
      throw err;
    }
    if (condition.kind === "ifNoneMatch" && current !== null) {
      await discard(body);
      throw fail("conflict", `${key} already exists`);
    }
    if (condition.kind === "ifMatch" && current?.etag !== condition.etag) {
      await discard(body);
      throw fail("conflict", `${key} changed since it was read`);
    }
    return { ...await this.#write(key, body, write, null), conditionCheckedFirst: true };
  }
  /**
   * Whether the service refuses failed write conditions: always for a
   * store built with `conditions: "enforced"`, otherwise as the probe
   * found, asked once per store.
   *
   * @returns `true` when conditional writes may go to the service.
   */
  #conditionsEnforced() {
    if (!this.#probeConditions) return Promise.resolve(true);
    this.#conditionsHold ??= this.#probe().catch((err) => {
      this.#conditionsHold = null;
      throw err;
    });
    return this.#conditionsHold;
  }
  /**
   * Checks on a scratch object that `PutObject` and
   * `CompleteMultipartUpload` refuse `If-None-Match: *` on an existing key
   * and a mismatched `If-Match`, then removes the scratch object.
   *
   * @returns `true` when all four were refused.
   * @throws {PluginError} When the scratch object cannot be written.
   */
  async #probe() {
    const full = this.#full(`.bookclerk-probe/conditional-${crypto.randomUUID()}`);
    const body = new TextEncoder().encode("probe");
    const put = (headers) => this.#send({ method: "PUT", key: full, headers, body, retry: false, what: "probe" });
    const refused = async (reply) => {
      await discard(reply.body);
      return refusedPrecondition(reply);
    };
    try {
      const created = await put({});
      if (!created.ok) throw await this.#failure(created, "probe");
      await discard(created.body);
      if (!await refused(await put({ "if-none-match": "*" }))) return false;
      if (!await refused(await put({ "if-match": PROBE_MISMATCH }))) return false;
      if (!await this.#probeComplete(full, body, { "if-none-match": "*" }, refused)) {
        return false;
      }
      return await this.#probeComplete(full, body, { "if-match": PROBE_MISMATCH }, refused);
    } finally {
      await this.#deleteFull(full).catch(() => void 0);
    }
  }
  /**
   * The multipart half of {@link BucketStore.#probe}: one upload of one
   * part completed under `condition`, aborted whatever happened (a store
   * may drop an upload whose completion it refused, so each condition gets
   * its own).
   *
   * @param full - The scratch object's full key (it exists).
   * @param body - The one part's bytes.
   * @param condition - The precondition header.
   * @param refused - Reads a reply and says whether it refused its
   *   precondition.
   * @returns `true` when the completion was refused.
   */
  async #probeComplete(full, body, condition, refused) {
    const created = await this.#send({
      method: "POST",
      key: full,
      query: [["uploads", ""]],
      retry: false,
      what: "probe"
    });
    if (!created.ok) {
      await discard(created.body);
      return false;
    }
    const uploadId = await this.#parse(created, "probe", parseUploadId);
    try {
      const part = await this.#send({
        method: "PUT",
        key: full,
        query: [
          ["partNumber", "1"],
          ["uploadId", uploadId]
        ],
        body,
        retry: false,
        what: "probe"
      });
      if (!part.ok) {
        await discard(part.body);
        return false;
      }
      const etag = this.#etagOf(part, "probe");
      await discard(part.body);
      return await refused(
        await this.#send({
          method: "POST",
          key: full,
          query: [["uploadId", uploadId]],
          headers: { "content-type": "application/xml", ...condition },
          body: new TextEncoder().encode(completeBody([etag])),
          retry: false,
          what: "probe"
        })
      );
    } finally {
      await this.#abort(full, uploadId);
    }
  }
  /**
   * Server-side copy of `from` to `to`, pinned to the source's ETag so a
   * rewrite during the copy fails it rather than mixing bodies. Metadata
   * is copied; a digest the source kept in a sidecar gets one for the
   * target's ETag.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @returns Bytes copied.
   */
  async copy(from, to) {
    const found = await this.#stat(from);
    if (found === null) throw fail("not_found", from);
    const { object: source, headers: sourceHeaders } = found;
    const sourceFull = this.#full(from);
    const targetFull = this.#full(to);
    const etag = source.etag;
    if (etag === void 0) throw remote("copy", "the source has no ETag");
    const copySource = objectPath(this.bucket, sourceFull);
    const maxSingle = this.#runtime.copyObjectMaxBytes ?? COPY_OBJECT_MAX_BYTES;
    const digestOnObject = sourceHeaders.get("x-amz-meta-sha256") !== null;
    let targetEtag;
    if (source.size <= maxSingle) {
      const reply = await this.#send({
        method: "PUT",
        key: targetFull,
        headers: {
          "x-amz-copy-source": copySource,
          "x-amz-copy-source-if-match": etag,
          "x-amz-metadata-directive": "COPY"
        },
        retry: true,
        what: "copy"
      });
      if (reply.status === 412) {
        await discard(reply.body);
        throw fail("conflict", `${from} changed while it was copied to ${to}`);
      }
      if (reply.status === 404) {
        await discard(reply.body);
        throw fail("not_found", from);
      }
      if (!reply.ok) throw await this.#failure(reply, "copy", from);
      targetEtag = await this.#parse(
        reply,
        "copy",
        (bytes) => parseResultEtag(bytes, "CopyObjectResult")
      );
    } else {
      targetEtag = await this.#copyInParts(from, to, source, sourceHeaders, sourceFull, targetFull);
    }
    if (!digestOnObject && (source.sha256 !== void 0 || source.commitToken !== void 0)) {
      const record = { etag: targetEtag };
      if (source.sha256 !== void 0) record.sha256_hex = hex(source.sha256);
      if (source.commitToken !== void 0) record.commit_token = source.commitToken;
      await this.#writeSidecar(targetFull, record);
    }
    return source.size;
  }
  /**
   * Copies a source too large for one `CopyObject` with `UploadPartCopy`,
   * each part pinned to the source's ETag.
   *
   * @param from - Source key.
   * @param to - Target key.
   * @param source - The source.
   * @param sourceHeaders - The source's HEAD headers (its metadata is
   *   restated on the target).
   * @param sourceFull - Its full key.
   * @param targetFull - The target's full key.
   * @returns The target's ETag.
   */
  async #copyInParts(from, to, source, sourceHeaders, sourceFull, targetFull) {
    const etag = source.etag ?? "";
    const headers = {};
    for (const [name, value] of sourceHeaders) {
      if (name.startsWith("x-amz-meta-") && headerSafe(value)) headers[name] = value;
    }
    if (source.contentType !== void 0 && headerSafe(source.contentType)) {
      headers["content-type"] = source.contentType;
    }
    const created = await this.#send({
      method: "POST",
      key: targetFull,
      query: [["uploads", ""]],
      headers,
      retry: true,
      what: "start copy"
    });
    if (!created.ok) throw await this.#failure(created, "start copy", to);
    const uploadId = await this.#parse(created, "start copy", parseUploadId);
    try {
      const partBytes = this.#runtime.copyPartBytes ?? COPY_PART_BYTES;
      const etags = [];
      for (let start = 0; start < source.size; start += partBytes) {
        const end = Math.min(start + partBytes, source.size) - 1;
        const number = etags.length + 1;
        const reply2 = await this.#send({
          method: "PUT",
          key: targetFull,
          query: [
            ["partNumber", String(number)],
            ["uploadId", uploadId]
          ],
          headers: {
            "x-amz-copy-source": objectPath(this.bucket, sourceFull),
            "x-amz-copy-source-if-match": etag,
            "x-amz-copy-source-range": `bytes=${start}-${end}`
          },
          retry: true,
          what: `copy part ${number}`
        });
        if (reply2.status === 412) {
          await discard(reply2.body);
          throw fail("conflict", `${from} changed while it was copied to ${to}`);
        }
        if (!reply2.ok) throw await this.#failure(reply2, `copy part ${number}`, from);
        etags.push(
          await this.#parse(
            reply2,
            `copy part ${number}`,
            (bytes) => parseResultEtag(bytes, "CopyPartResult")
          )
        );
      }
      const reply = await this.#send({
        method: "POST",
        key: targetFull,
        query: [["uploadId", uploadId]],
        headers: { "content-type": "application/xml" },
        body: new TextEncoder().encode(completeBody(etags)),
        retry: true,
        what: "finish copy"
      });
      if (!reply.ok) throw await this.#failure(reply, "finish copy", to);
      return await this.#parse(
        reply,
        "finish copy",
        (bytes) => parseResultEtag(bytes, "CompleteMultipartUploadResult")
      );
    } catch (err) {
      await this.#abort(targetFull, uploadId);
      throw err;
    }
  }
  /**
   * Removes the object at `key` and its sidecars; a missing object is not
   * an error.
   *
   * @param key - The host key.
   * @returns Resolves once it is gone.
   */
  async delete(key) {
    const full = this.#full(key);
    await this.#deleteFull(full);
    await this.#dropSidecars(full);
  }
  /**
   * Removes the object at `key` only while it still has `etag`, with the
   * condition sent on the `DeleteObject` itself, so an object written at any
   * moment before the removal is kept.
   *
   * An object that is already gone counts as removed: a retried request may
   * find that its first try succeeded. In a versioned bucket the condition
   * applies to the current version and the delete adds a delete marker, so
   * no older version comes back into view.
   *
   * @param key - The host key.
   * @param etag - The ETag a listing or probe reported.
   * @returns Resolves once that version is gone.
   * @throws {PluginError} `conflict` when the object changed (it is kept),
   *   `unsupported` when the service does not enforce the condition (nothing
   *   is sent to the object), `invalid_params` for a value that is not one
   *   ETag.
   */
  async deleteIfMatch(key, etag) {
    const full = this.#full(key);
    const wanted = deleteCondition(etag);
    if (wanted === null) throw fail("invalid_params", `${key}: not an ETag`);
    if (!await this.#deletesEnforced()) {
      throw fail(
        "unsupported",
        `this ${this.#label} service does not enforce If-Match on DeleteObject, so ${key} was kept`
      );
    }
    const reply = await this.#send({
      method: "DELETE",
      key: full,
      headers: { "if-match": wanted },
      retry: true,
      what: "delete"
    });
    if (reply.ok) {
      await discard(reply.body);
    } else {
      const refusal2 = await this.#failure(reply, "delete", key);
      const settled = reply.status === 412 || reply.status === 409 || refusal2.code === "not_found";
      if (!settled) throw refusal2;
      if (await this.head(key) !== null) {
        throw fail("conflict", `${key} changed since it was read; it was kept`);
      }
    }
    if (!isSidecar(full)) {
      await this.#deleteFull(sidecarKey(full, wanted)).catch(() => void 0);
    }
  }
  /**
   * Whether the service refuses a delete whose `If-Match` fails: always for
   * a store built with `deleteConditions: "enforced"`, otherwise as the
   * probe found, asked once per store.
   *
   * @returns `true` when a version-checked delete may go to the service.
   */
  #deletesEnforced() {
    if (!this.#probeDeletes) return Promise.resolve(true);
    this.#deletesHold ??= this.#probeDelete().catch((err) => {
      this.#deletesHold = null;
      throw err;
    });
    return this.#deletesHold;
  }
  /**
   * Checks on a scratch object that `DeleteObject` keeps an object whose
   * ETag differs from `If-Match` and removes one whose ETag matches.
   *
   * @returns `true` when it did both.
   * @throws {PluginError} When the scratch object cannot be written or read,
   *   or a delete failed for a reason unrelated to its condition.
   */
  async #probeDelete() {
    const full = this.#full(`.bookclerk-probe/delete-${crypto.randomUUID()}`);
    const send = (method, more = {}) => this.#send({ method, key: full, retry: false, what: "probe", ...more });
    const exists = async () => {
      const reply = await send("HEAD", { retry: true });
      if (reply.status !== 404 && !reply.ok) throw await this.#failure(reply, "probe");
      await discard(reply.body);
      return reply.ok;
    };
    const created = await send("PUT", { body: new TextEncoder().encode("probe") });
    if (!created.ok) throw await this.#failure(created, "probe");
    try {
      const etag = this.#etagOf(created, "probe");
      await discard(created.body);
      const mismatched = await send("DELETE", { headers: { "if-match": PROBE_MISMATCH } });
      if (inconclusive(mismatched)) throw await this.#failure(mismatched, "probe");
      await discard(mismatched.body);
      if (!refusedPrecondition(mismatched) || !await exists()) return false;
      const matched = await send("DELETE", { headers: { "if-match": etag } });
      if (inconclusive(matched)) throw await this.#failure(matched, "probe");
      await discard(matched.body);
      return matched.ok && !await exists();
    } finally {
      await this.#deleteFull(full).catch(() => void 0);
    }
  }
};

// src/destination.ts
var RPC_FEATURES = [
  FEATURE_SCALAR_LIMITS,
  FEATURE_STORAGE_DELETE_IF_MATCH,
  FEATURE_STREAMS,
  ...ObjectStoreDestination.features({ conditionalWrites: "atomic" }, { changes: true })
];
function text(value) {
  if (typeof value !== "string") return void 0;
  const trimmed = value.trim();
  return trimmed === "" ? void 0 : trimmed;
}
var isolateFetch = (url, init) => fetch(url, init);
function destinationFrom(env, fetcher = isolateFetch) {
  const invalid = (what) => PluginError5.fromWire("invalid_params", `r2 destination: ${what}`);
  const config = env.CONFIG ?? {};
  const secrets = env.SECRETS ?? {};
  const account = text(config["account_id"]);
  if (account === void 0 || !isHexId2(account)) {
    throw invalid("Cloudflare account id must be 32 hex digits");
  }
  const jurisdiction = parseJurisdiction(config["jurisdiction"]);
  if (jurisdiction === null) throw invalid("unknown jurisdiction");
  const bucket = text(config["bucket"]);
  if (bucket === void 0) throw invalid("the bucket is not set");
  const prefix = typeof config["prefix"] === "string" ? config["prefix"] : "";
  const queueId = text(config["notification_queue_id"]);
  if (queueId !== void 0 && !isHexId2(queueId)) {
    throw invalid("notification queue id must be the queue's 32-hex-digit id");
  }
  const accessKeyId = text(secrets["access_key_id"]);
  const secretAccessKey = text(secrets["secret_access_key"]);
  if (accessKeyId === void 0 || secretAccessKey === void 0) {
    throw invalid("the access key ID and secret access key are required");
  }
  const queueToken = text(secrets["queue_api_token"]);
  if (queueId !== void 0 && queueToken === void 0) {
    throw invalid("a notification queue needs the queue API token");
  }
  if (queueId !== void 0 && queueToken !== void 0 && !isApiToken(queueToken)) {
    throw invalid("Cloudflare API token is not valid");
  }
  const lowerAccount = account.toLowerCase();
  let store;
  try {
    store = new BucketStore(
      {
        endpoint: endpointFor(lowerAccount, jurisdiction),
        bucket,
        prefix,
        credentials: { accessKeyId, secretAccessKey },
        // R2 enforces write conditions but documents no conditional delete,
        // so the store checks before it trusts one.
        conditions: "enforced",
        deleteConditions: "probe",
        label: "R2"
      },
      { fetch: fetcher }
    );
  } catch (err) {
    if (err instanceof PluginError5) throw invalid(err.message);
    throw err;
  }
  if (queueId === void 0 || queueToken === void 0 || env.KV === void 0) {
    return new ObjectStoreDestination(store, null);
  }
  const scope = { account: lowerAccount, bucket: store.bucket, prefix: normalizePrefix(prefix) };
  const feed = new QueueFeed({
    queue: new CloudflareQueue(
      { account: lowerAccount, queue: queueId.toLowerCase(), token: queueToken },
      fetcher
    ),
    parse: (body) => parseR2Event(body, scope),
    kv: env.KV,
    // The prefix may run to hundreds of bytes and KV keys stop at 512, so
    // the bucket and prefix go in as a fixed-length hash.
    stateKey: `r2-feed:${queueId.toLowerCase()}:${fnv1a64Hex(`${store.bucket}\0${scope.prefix}`)}`
  });
  return new ObjectStoreDestination(store, feed);
}
function provisioningFrom(env, fetcher = isolateFetch) {
  return new R2Provisioning({ config: env.CONFIG ?? {}, secrets: env.SECRETS ?? {} }, fetcher);
}

// src/index.ts
var Storage = class extends StorageEntrypoint {
  /** The destination, built on first use. */
  #built = null;
  /**
   * The destination for this instance.
   *
   * @returns The destination.
   */
  get #dest() {
    this.#built ??= destinationFrom(this.env);
    return this.#built;
  }
  /** @inheritDoc */
  head(key) {
    return this.#dest.head(key);
  }
  /** @inheritDoc */
  list(options) {
    return this.#dest.list(options);
  }
  /** @inheritDoc */
  get(key, options) {
    return this.#dest.get(key, options);
  }
  /** @inheritDoc */
  put(key, body, options) {
    return this.#dest.put(key, body, options);
  }
  /** @inheritDoc */
  copy(from, to) {
    return this.#dest.copy(from, to);
  }
  /** @inheritDoc */
  delete(key) {
    return this.#dest.delete(key);
  }
  /** @inheritDoc */
  deleteIfMatch(key, etag) {
    return this.#dest.deleteIfMatch(key, etag);
  }
  /** @inheritDoc */
  commit(key, commitToken) {
    return this.#dest.commit(key, commitToken);
  }
  /** @inheritDoc */
  abortStage(key, commitToken) {
    return this.#dest.abortStage(key, commitToken);
  }
  /** @inheritDoc */
  changes(request) {
    return this.#dest.changes(request);
  }
  /** @inheritDoc */
  translateKeys(keys) {
    return this.#dest.translateKeys(keys);
  }
};
var Provisioning = class extends ProvisioningEntrypoint {
  /** @inheritDoc */
  provision(request) {
    return provisioningFrom(this.env).provision(request);
  }
  /** @inheritDoc */
  deprovision(request) {
    return provisioningFrom(this.env).deprovision(request);
  }
};
var R2Plugin = class extends BookclerkEntrypoint {
  /**
   * Describes the plugin: what R2 does natively, so the host runs its own
   * fallback for the rest.
   *
   * @returns Display name and features.
   */
  describe() {
    return Promise.resolve({ displayName: "Cloudflare R2", rpcFeatures: RPC_FEATURES });
  }
  /**
   * Runs the `stream_copy` job: copies an object from the job's input into
   * this destination.
   *
   * @param controller - The job.
   * @returns The completion.
   */
  job(controller) {
    return streamCopy(controller);
  }
};
export {
  Provisioning,
  Storage,
  R2Plugin as default
};
