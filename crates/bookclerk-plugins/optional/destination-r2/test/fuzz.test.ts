/**
 * Fuzzing for what the R2 guest reads from outside, as the fuzzing ADR asks
 * of boundaries outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * Five targets, each with a seed corpus under `fuzz/`:
 *
 * - `s3_reply`: byte 0 picks a reader (`% 6`: listing, upload id, completion,
 *   copy result, part copy result, error document; bit 6 asks a listing for
 *   at most 2 objects instead of 1000), the rest is the XML reply.
 * - `r2_event`: an even byte 0 reads an event notification, an odd one a
 *   Queues pull reply; bit 1 picks the `library/` prefix (carried over from
 *   the Rust target the TypeScript guest replaces, same framing).
 * - `cloudflare_reply`: byte 0 picks a reader (`% 6`: envelope, accounts,
 *   bucket create, permission groups, minted token, bucket name), the rest
 *   is the reply (seeds carried over from the retired Rust
 *   `cloudflare_api` target, same framing).
 * - `sidecar`: byte 0 picks the ETag the object has now (`% 4`: a multipart
 *   ETag, another quoted one, an empty one, an unquoted one), the rest is
 *   an integrity sidecar as R2 hands it back.
 * - `delete_condition`: an even byte 0 takes the rest as the ETag a delete
 *   is conditioned on, an odd one puts it in quotes first.
 *
 * Each seed is replayed, then seeded mutations of the seeds (byte edits,
 * and edits to the parsed JSON tree or the XML text) are checked against
 * independent oracles. The XML readers are also checked against documents
 * written from random models, which they must read back exactly.
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import "./sdk.ts";

const xmlReaders = await import("@bookclerk/bucket-store/s3-xml");
const {
  MAX_ERROR_TEXT_CHARS,
  MAX_KEY_BYTES,
  MAX_TOKEN_BYTES,
  S3ReplyError,
  parseErrorReply,
  parseListResult,
  parseResultEtag,
  parseUploadId,
} = xmlReaders;
const events = await import("../src/r2-events.ts");
const {
  EventParseError,
  MAX_EVENT_KEY_BYTES,
  MAX_EVENT_MESSAGE_BYTES,
  MAX_LEASE_ID_BYTES,
  MAX_PULL_MESSAGES,
  PullReplyError,
  parsePullReply,
  parseR2Event,
} = events;
const api = await import("../src/cloudflare-api.ts");
const {
  ApiReplyError,
  BUCKET_ALREADY_OWNED,
  BUCKET_ITEM_WRITE,
  MAX_API_ERRORS,
  MAX_API_ERROR_MESSAGE_CHARS,
  MAX_API_LIST_ENTRIES,
  MAX_TOKEN_VALUE_BYTES,
  bucketNameProblem,
  findPermissionGroup,
  parseAccounts,
  parseBucketCreated,
  parseEnvelope,
  parseMintedToken,
} = api;

const store = await import("@bookclerk/bucket-store/store");
const { deleteCondition, parseSidecar } = store;

/** The ETags the `sidecar` target's byte 0 picks from. */
const SIDECAR_ETAGS = ['"3858f62230ac3c915f300c664312c11f-2"', '"other"', "", "abc"] as const;

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5232);
/** Mutated inputs checked per target. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);
/** The account events are read for. */
const ACCOUNT = "3f4b7e3dcab231cbfdaa90a6a28bd548";
/** The bucket events are read for. */
const BUCKET = "books";

/** Strict UTF-8 decoding: invalid bytes throw. */
const UTF8 = new TextDecoder("utf-8", { fatal: true });
/** UTF-8 encoding. */
const ENCODER = new TextEncoder();

/**
 * Every seed of one target, by name.
 *
 * @param target - Directory name under `fuzz/`.
 * @returns Name and bytes, sorted by name.
 */
function seeds(target: string): [string, Uint8Array][] {
  const dir = new URL(`../fuzz/${target}/`, import.meta.url);
  return readdirSync(dir)
    .sort()
    .map((name) => [name, new Uint8Array(readFileSync(new URL(name, dir)))]);
}

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Decodes JSON the way an independent reader would, or `undefined`.
 *
 * @param bytes - The bytes.
 * @returns The value.
 */
function json(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(UTF8.decode(bytes)) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * True for a JSON object.
 *
 * @param value - Any value.
 * @returns Whether it is a plain object.
 */
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Runs `read` twice, checking it is deterministic, and returns its value or
 * the error it threw.
 *
 * @param read - The reader.
 * @param allowed - Error classes the reader may throw.
 * @returns The value, or `{ error }`.
 */
function attempt<T>(
  read: () => T,
  allowed: (new (...args: never[]) => Error)[],
): T | { error: Error } {
  const once = (): T | { error: Error } => {
    try {
      return read();
    } catch (err) {
      assert.ok(
        allowed.some((kind) => err instanceof kind),
        `unexpected error: ${err instanceof Error ? err.stack : String(err)}`,
      );
      return { error: err as Error };
    }
  };
  const first = once();
  assert.deepEqual(once(), first, "the reader is deterministic");
  return first;
}

/**
 * True when `value` is an error marker from {@link attempt}.
 *
 * @param value - The result.
 * @returns Whether it failed.
 */
function failed(value: unknown): value is { error: Error } {
  return isObject(value) && value["error"] instanceof Error && Object.keys(value).length === 1;
}

/**
 * Whether text holds a C0, DEL or C1 control character.
 *
 * @param text - The text.
 * @returns `true` when it does.
 */
function hasControl(text: string): boolean {
  return [...text].some((c) => {
    const code = c.codePointAt(0) ?? 0;
    return code < 0x20 || (code >= 0x7f && code <= 0x9f);
  });
}

/**
 * The oracle's rule for an ETag the readers hand back.
 *
 * @param etag - The ETag.
 * @returns Whether it is quoted, bounded and printable.
 */
function etagOk(etag: string): boolean {
  return (
    etag.length >= 2 &&
    etag.startsWith('"') &&
    etag.endsWith('"') &&
    ENCODER.encode(etag).length <= MAX_TOKEN_BYTES + 2 &&
    !hasControl(etag)
  );
}

// ---------------------------------------------------------------------------
// s3_reply
// ---------------------------------------------------------------------------

/**
 * The `s3_reply` oracle.
 *
 * @param data - Selector byte and reply.
 */
function checkS3Reply(data: Uint8Array): void {
  const selector = data[0] ?? 0;
  const rest = data.subarray(1);
  switch (selector % 6) {
    case 0: {
      const max = (selector & 0x40) === 0 ? 1000 : 2;
      const page = attempt(() => parseListResult(rest, max), [S3ReplyError]);
      if (failed(page)) return;
      assert.ok(page.objects.length <= max, "no more objects than asked for");
      for (const object of page.objects) {
        assert.ok(object.key.length > 0, "empty key");
        assert.ok(ENCODER.encode(object.key).length <= MAX_KEY_BYTES, "key over the cap");
        assert.ok(!hasControl(object.key), "control character in a key");
        assert.ok(Number.isSafeInteger(object.size) && object.size >= 0, "bad size");
        if (object.etag !== undefined) assert.ok(etagOk(object.etag), object.etag);
        if (object.modifiedAtMs !== undefined) assert.ok(object.modifiedAtMs >= 0);
      }
      if (page.nextToken !== undefined) {
        assert.ok(page.nextToken.length > 0);
        assert.ok(ENCODER.encode(page.nextToken).length <= MAX_TOKEN_BYTES);
        assert.ok(!hasControl(page.nextToken));
      }
      return;
    }
    case 1: {
      const id = attempt(() => parseUploadId(rest), [S3ReplyError]);
      if (failed(id)) return;
      assert.ok(id.length > 0 && ENCODER.encode(id).length <= MAX_TOKEN_BYTES && !hasControl(id));
      assert.equal(id, id.trim());
      return;
    }
    case 2:
    case 3:
    case 4: {
      const root = ["CompleteMultipartUploadResult", "CopyObjectResult", "CopyPartResult"][
        (selector % 6) - 2
      ] as string;
      const etag = attempt(() => parseResultEtag(rest, root), [S3ReplyError]);
      if (failed(etag)) return;
      assert.ok(etagOk(etag), etag);
      return;
    }
    default: {
      const error = attempt(() => parseErrorReply(rest), []);
      if (failed(error)) return;
      for (const text of [error.code, error.message]) {
        assert.ok([...text].length <= MAX_ERROR_TEXT_CHARS, "error text over the cap");
        assert.ok(!hasControl(text), "control character in error text");
        assert.equal(text, text.trim());
      }
    }
  }
}

/** One listed object of a model page. */
interface ModelObject {
  /** Key. */
  key: string;
  /** Size. */
  size: number;
  /** ETag without quotes, or `null`. */
  etag: string | null;
}

/**
 * Escapes `text` for XML the way a random writer might: entities, numeric
 * references or CDATA.
 *
 * @param text - The text.
 * @param random - The PRNG.
 * @returns The XML text.
 */
function writeText(text: string, random: () => number): string {
  if (random() < 0.15 && !text.includes("]]>")) return `<![CDATA[${text}]]>`;
  let out = "";
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    const roll = random();
    if (char === "&") out += roll < 0.5 ? "&amp;" : "&#38;";
    else if (char === "<") out += roll < 0.5 ? "&lt;" : "&#x3C;";
    else if (char === ">") out += roll < 0.5 ? "&gt;" : ">";
    else if (char === '"') out += roll < 0.5 ? "&quot;" : '"';
    else if (char === "'") out += roll < 0.5 ? "&apos;" : "'";
    else if (roll < 0.1) out += `&#${code};`;
    else if (roll < 0.2) out += `&#x${code.toString(16)};`;
    else out += char;
  }
  return out;
}

/**
 * A random key: printable ASCII, XML specials and some non-ASCII.
 *
 * @param random - The PRNG.
 * @returns The key.
 */
function randomKey(random: () => number): string {
  const alphabet = [
    "a",
    "b",
    "/",
    " ",
    "&",
    "<",
    ">",
    '"',
    "'",
    "é",
    "日",
    "😀",
    "-",
    ".",
    "%",
    "+",
  ];
  const length = 1 + Math.floor(random() * 24);
  let out = "library/";
  for (let i = 0; i < length; i++) out += alphabet[Math.floor(random() * alphabet.length)];
  return out;
}

/**
 * Writes a model listing as `ListObjectsV2` XML with random layout:
 * whitespace, comments, element order, a namespace prefix, extra elements.
 *
 * @param objects - The objects.
 * @param token - The continuation token, or `null` when not truncated.
 * @param random - The PRNG.
 * @returns The document.
 */
function writeListing(objects: ModelObject[], token: string | null, random: () => number): string {
  const ns = random() < 0.3 ? "s3:" : "";
  const space = (): string => (random() < 0.3 ? "\n  " : "");
  const el = (name: string, inner: string): string =>
    `${space()}<${ns}${name}>${inner}</${ns}${name}>`;
  const parts: string[] = [];
  for (const object of objects) {
    const fields = [el("Key", writeText(object.key, random)), el("Size", String(object.size))];
    if (object.etag !== null) fields.push(el("ETag", writeText(`"${object.etag}"`, random)));
    fields.push(el("StorageClass", "STANDARD"));
    if (random() < 0.5) fields.reverse();
    parts.push(el("Contents", fields.join("") + (random() < 0.2 ? "<!-- note -->" : "")));
  }
  const others = [el("IsTruncated", token === null ? "false" : "true"), el("Name", "books")];
  if (token !== null) others.push(el("NextContinuationToken", writeText(token, random)));
  if (random() < 0.5) others.reverse();
  // The objects keep their order; the other children go before or after them.
  if (random() < 0.5) parts.unshift(...others);
  else parts.push(...others);
  const decl = random() < 0.5 ? '<?xml version="1.0" encoding="UTF-8"?>\n' : "";
  const xmlns = ns === "" ? ' xmlns="http://s3.amazonaws.com/doc/2006-03-01/"' : ' xmlns:s3="x"';
  return `${decl}<${ns}ListBucketResult${xmlns}>${parts.join("")}</${ns}ListBucketResult>`;
}

/**
 * Mutates an XML seed's text: drops, duplicates or swaps a tag, or splices
 * in markup.
 *
 * @param text - The document.
 * @param random - The PRNG.
 * @returns The mutated document.
 */
function mutateXml(text: string, random: () => number): string {
  const pieces = text.split(/(?=<)/);
  const at = Math.floor(random() * pieces.length);
  const roll = random();
  if (roll < 0.25) pieces.splice(at, 1);
  else if (roll < 0.45) pieces.splice(at, 0, pieces[at] ?? "");
  else {
    const inserts = [
      "<Contents><Key>x</Key><Size>1</Size></Contents>",
      "<IsTruncated>true</IsTruncated>",
      "<IsTruncated>maybe</IsTruncated>",
      "<NextContinuationToken></NextContinuationToken>",
      "&#0;",
      "&bogus;",
      "&",
      "<![CDATA[",
      "<!--",
      "</Contents>",
      "<Size>18446744073709551616</Size>",
      `<Key>${"k".repeat(1100)}</Key>`,
      "<a/>",
      "<?pi x?>",
      "<!DOCTYPE x>",
      "\u0001",
    ];
    pieces.splice(at, 0, inserts[Math.floor(random() * inserts.length)] ?? "");
  }
  return pieces.join("");
}

// ---------------------------------------------------------------------------
// r2_event
// ---------------------------------------------------------------------------

/** What the oracle expects one event to yield. */
type Expected = [string, string, [number, string | null] | null, string | null];

/**
 * Restates the event reader from the JSON value.
 *
 * @param value - The parsed body.
 * @param prefix - The prefix.
 * @returns The expected changes, or `null` when the restatement refuses.
 */
function restateEvent(value: unknown, prefix: string): Expected[] | null {
  if (!isObject(value) || !isObject(value["object"])) return null;
  const item = value["object"];
  const { action, bucket, account, eventTime } = value;
  const { key, size, eTag } = item;
  if (typeof action !== "string" || typeof bucket !== "string" || typeof key !== "string")
    return null;
  if (account !== undefined && account !== null && typeof account !== "string") return null;
  if (eventTime !== undefined && eventTime !== null && typeof eventTime !== "string") return null;
  if (size !== undefined && size !== null && !(Number.isSafeInteger(size) && (size as number) >= 0))
    return null;
  if (eTag !== undefined && eTag !== null && typeof eTag !== "string") return null;
  if ((typeof account === "string" && account !== ACCOUNT) || bucket !== BUCKET) return [];
  if (!key.startsWith(prefix)) return [];
  if (ENCODER.encode(key).length > MAX_EVENT_KEY_BYTES || key.includes("\0")) return null;
  const relative = key.slice(prefix.length);
  if (relative === "") return [];
  const kind = ["PutObject", "CopyObject", "CompleteMultipartUpload"].includes(action)
    ? "upserted"
    : ["DeleteObject", "LifecycleDeletion"].includes(action)
      ? "removed"
      : "changed";
  let info: [number, string | null] | null = null;
  if (kind === "upserted" && typeof size === "number") {
    const etag =
      typeof eTag === "string" && eTag !== ""
        ? eTag.length >= 2 && eTag.startsWith('"') && eTag.endsWith('"')
          ? eTag
          : `"${eTag}"`
        : null;
    info = [size, etag];
  }
  return [[relative, kind, info, typeof eventTime === "string" ? eventTime : null]];
}

/**
 * Restates a message body's decoding.
 *
 * @param body - The `body` field.
 * @returns The bytes the reader must hand out.
 */
function restateBody(body: string): Uint8Array {
  const trimmed = body.trim();
  if (/^[A-Za-z0-9+/]*={0,2}$/.test(trimmed) && trimmed.length % 4 === 0) {
    const decoded = Buffer.from(trimmed, "base64");
    if (decoded.toString("base64") === trimmed && json(decoded) !== undefined) {
      return new Uint8Array(decoded);
    }
  }
  return ENCODER.encode(body);
}

/**
 * The `r2_event` oracle.
 *
 * @param data - Selector byte and body.
 */
function checkR2Event(data: Uint8Array): void {
  const selector = data[0] ?? 0;
  const rest = data.subarray(1);
  const prefix = (selector & 2) === 0 ? "" : "library/";
  if (selector % 2 === 0) {
    const parsed = attempt(
      () => parseR2Event(rest, { account: ACCOUNT, bucket: BUCKET, prefix }),
      [EventParseError],
    );
    if (rest.length > MAX_EVENT_MESSAGE_BYTES) {
      assert.ok(
        failed(parsed) &&
          (parsed.error as InstanceType<typeof EventParseError>).kind === "too_large",
      );
      return;
    }
    const expected = restateEvent(json(rest), prefix);
    if (failed(parsed)) {
      assert.equal(expected, null, "the restatement accepts what the reader refuses");
      return;
    }
    assert.ok(parsed.length <= 1, "one event per message");
    for (const event of parsed) {
      const { change } = event;
      assert.ok(change.key.length > 0 && !change.key.includes("\0"));
      assert.ok(ENCODER.encode(change.key).length <= MAX_EVENT_KEY_BYTES);
      if (change.kind !== "upserted") assert.equal(change.info, undefined);
      if (change.info !== undefined) {
        assert.equal(change.info.key, change.key);
        assert.equal(change.info.signature, change.info.etag);
        assert.equal(change.info.versionId, undefined);
      }
      assert.equal(event.sequencer, null);
    }
    const got: Expected[] = parsed.map((event) => [
      event.change.key,
      event.change.kind,
      event.change.info === undefined
        ? null
        : [event.change.info.size, event.change.info.etag ?? null],
      event.time,
    ]);
    assert.deepEqual(got, expected, "reader and restatement disagree");
    return;
  }
  const reply = attempt(() => parsePullReply(rest), [PullReplyError]);
  const value = json(rest);
  if (failed(reply)) {
    const kind = (reply.error as InstanceType<typeof PullReplyError>).kind;
    if (kind === "refused") assert.equal(isObject(value) && value["success"], false);
    return;
  }
  assert.ok(isObject(value) && value["success"] === true, "an accepted reply succeeded");
  assert.ok(reply.length <= MAX_PULL_MESSAGES);
  const result = value["result"];
  const listed =
    isObject(result) && Array.isArray(result["messages"])
      ? (result["messages"] as Record<string, unknown>[])
      : [];
  assert.equal(reply.length, listed.length);
  reply.forEach((message, at) => {
    const wire = listed[at] as Record<string, unknown>;
    assert.equal(message.leaseId, wire["lease_id"]);
    assert.ok(
      message.leaseId.length > 0 && ENCODER.encode(message.leaseId).length <= MAX_LEASE_ID_BYTES,
    );
    assert.deepEqual(message.body, restateBody(String(wire["body"])));
  });
}

// ---------------------------------------------------------------------------
// cloudflare_reply
// ---------------------------------------------------------------------------

/**
 * Restates the envelope: `null` when malformed, `{refused}` or `{result}`.
 *
 * @param rest - The reply.
 * @returns The restatement.
 */
function restateEnvelope(rest: Uint8Array): null | { refused: unknown[] } | { result: unknown } {
  if (rest.length > 1024 * 1024) return null;
  const value = json(rest);
  if (!isObject(value) || typeof value["success"] !== "boolean") return null;
  const errors = value["errors"] ?? [];
  if (!Array.isArray(errors)) return null;
  if (!value["success"]) return { refused: errors };
  return { result: value["result"] ?? null };
}

/**
 * The `cloudflare_reply` oracle.
 *
 * @param data - Selector byte and reply.
 */
function checkCloudflareReply(data: Uint8Array): void {
  const selector = data[0] ?? 0;
  const rest = data.subarray(1);
  const envelope = restateEnvelope(rest);
  const verdict = attempt(() => parseEnvelope(rest), [ApiReplyError]);
  if (failed(verdict)) {
    const err = verdict.error as InstanceType<typeof ApiReplyError>;
    if (err.kind === "refused") {
      assert.ok(envelope !== null && "refused" in envelope);
      assert.ok(err.faults.length <= MAX_API_ERRORS);
      for (const fault of err.faults) {
        assert.ok([...fault.message].length <= MAX_API_ERROR_MESSAGE_CHARS);
        assert.ok(!hasControl(fault.message));
      }
    } else {
      assert.equal(envelope, null, "the restatement accepts a reply the reader calls malformed");
    }
  } else {
    assert.deepEqual(envelope, { result: verdict });
  }
  const result = envelope !== null && "result" in envelope ? envelope.result : undefined;
  const listOk =
    Array.isArray(result) && result.length <= MAX_API_LIST_ENTRIES && result.every(isObject);
  const hexId = (id: unknown): id is string =>
    typeof id === "string" && /^[0-9a-fA-F]{32}$/.test(id);
  switch (selector % 6) {
    case 0:
      return;
    case 1: {
      const accounts = attempt(() => parseAccounts(rest), [ApiReplyError]);
      if (failed(accounts)) return;
      assert.ok(listOk);
      const list = result as Record<string, unknown>[];
      assert.equal(accounts.length, list.length);
      accounts.forEach((account, at) => {
        const id = list[at]?.["id"];
        assert.ok(hexId(id));
        assert.equal(account.id, id.toLowerCase());
        assert.ok(!hasControl(account.name));
      });
      return;
    }
    case 2: {
      const created = attempt(() => parseBucketCreated(rest), [ApiReplyError]);
      if (failed(created)) {
        const err = created.error as InstanceType<typeof ApiReplyError>;
        assert.ok(!err.hasCode(BUCKET_ALREADY_OWNED));
        return;
      }
      if (created === "created") assert.ok(envelope !== null && "result" in envelope);
      else {
        assert.ok(envelope !== null && "refused" in envelope);
        assert.ok(
          envelope.refused
            .slice(0, MAX_API_ERRORS)
            .some((e) => isObject(e) && e["code"] === BUCKET_ALREADY_OWNED),
        );
      }
      return;
    }
    case 3: {
      const group = attempt(() => findPermissionGroup(rest, BUCKET_ITEM_WRITE), [ApiReplyError]);
      if (failed(group)) return;
      assert.ok(listOk);
      const first = (result as Record<string, unknown>[]).find(
        (e) => e["name"] === BUCKET_ITEM_WRITE,
      );
      if (first === undefined) assert.equal(group, null);
      else {
        assert.ok(hexId(first["id"]));
        assert.equal(group, first["id"].toLowerCase());
      }
      return;
    }
    case 4: {
      const minted = attempt(() => parseMintedToken(rest), [ApiReplyError]);
      if (failed(minted)) return;
      assert.ok(isObject(result));
      assert.ok(hexId(result["id"]));
      assert.equal(minted.id, result["id"].toLowerCase());
      assert.equal(minted.value, result["value"]);
      assert.ok(
        minted.value.length > 0 && ENCODER.encode(minted.value).length <= MAX_TOKEN_VALUE_BYTES,
      );
      assert.ok(/^[\x21-\x7e]+$/.test(minted.value));
      return;
    }
    default: {
      let name: string;
      try {
        name = UTF8.decode(rest);
      } catch {
        return;
      }
      const problem = bucketNameProblem(name);
      const ok =
        name.length >= 3 && name.length <= 63 && /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/.test(name);
      assert.equal(problem === null, ok, JSON.stringify(name));
    }
  }
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

/** Values a JSON tree mutation puts in place of a node. */
const VALUES: readonly unknown[] = [
  null,
  true,
  false,
  0,
  -1,
  1.5,
  2 ** 53,
  10004,
  "",
  "a\u0000b",
  "x".repeat(1100),
  ACCOUNT,
  ACCOUNT.toUpperCase(),
  "books",
  "library/x",
  "PutObject",
  "DeleteObject",
  BUCKET_ITEM_WRITE,
  "eyJhIjoxfQ==",
  "a b",
  [],
  {},
];

/**
 * Mutates one seed: a byte edit, a cut, or an edit to its JSON tree or XML
 * text.
 *
 * @param seed - Selector byte and body.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(seed: Uint8Array, random: () => number): Uint8Array {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  const head = seed.subarray(0, 1);
  const body = seed.subarray(1);
  const frame = (text: string): Uint8Array => {
    const encoded = ENCODER.encode(text);
    const out = new Uint8Array(1 + encoded.length);
    out.set(head);
    out.set(encoded, 1);
    return out;
  };
  const value = json(body);
  if (value !== undefined && random() < 0.6) {
    const nodes: [Record<string, unknown> | unknown[], string | number][] = [];
    const walk = (node: unknown): void => {
      if (Array.isArray(node)) {
        node.forEach((child, at) => {
          nodes.push([node, at]);
          walk(child);
        });
      } else if (isObject(node)) {
        for (const key of Object.keys(node)) {
          nodes.push([node, key]);
          walk(node[key]);
        }
      }
    };
    walk(value);
    if (nodes.length > 0) {
      const [parent, slot] = pick(nodes);
      const roll = random();
      if (roll < 0.15) {
        if (Array.isArray(parent)) parent.splice(slot as number, 1);
        else delete parent[slot as string];
      } else if (roll < 0.3 && Array.isArray(parent)) {
        parent.push(parent[slot as number]);
      } else {
        (parent as Record<string | number, unknown>)[slot] = structuredClone(pick(VALUES));
      }
    }
    return frame(JSON.stringify(value));
  }
  let text: string | null = null;
  try {
    text = UTF8.decode(body);
  } catch {
    text = null;
  }
  if (text !== null && text.includes("<") && random() < 0.6) return frame(mutateXml(text, random));
  const out = new Uint8Array(seed);
  const roll = random();
  if (roll < 0.4 && out.length > 1) {
    const at = 1 + Math.floor(random() * (out.length - 1));
    out[at] = Math.floor(random() * 256);
    return out;
  }
  if (roll < 0.6) return out.subarray(0, Math.floor(random() * out.length) + 1);
  if (roll < 0.8) {
    out[0] = Math.floor(random() * 256);
    return out;
  }
  const at = 1 + Math.floor(random() * Math.max(out.length - 1, 1));
  const fill = Uint8Array.from({ length: 1 + Math.floor(random() * 8) }, () =>
    pick([0, 0x22, 0x26, 0x3c, 0x3e, 0x5c, 0x7b, 0x7d, 0xc3, 0xff, 0x3a, 0x0a]),
  );
  const spliced = new Uint8Array(out.length + fill.length);
  spliced.set(out.subarray(0, at));
  spliced.set(fill, at);
  spliced.set(out.subarray(at), at + fill.length);
  return spliced;
}

/**
 * Hex of bytes, for reproduction messages.
 *
 * @param bytes - The bytes.
 * @returns The hex.
 */
function hexOf(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * The `sidecar` oracle: the reader never throws, and keeps a record exactly
 * when the body is UTF-8 JSON for an object naming the object's current
 * ETag, with the two optional fields only when they are strings.
 *
 * @param data - Selector byte and sidecar body.
 */
function checkSidecar(data: Uint8Array): void {
  const etag = SIDECAR_ETAGS[(data[0] ?? 0) % SIDECAR_ETAGS.length] as string;
  const rest = data.subarray(1);
  const got = parseSidecar(rest, etag);
  const value = json(rest);
  if (!isObject(value) || value["etag"] !== etag) {
    assert.equal(got, null, "a record for another body or a malformed one is kept");
    return;
  }
  const want: Record<string, string> = { etag };
  for (const field of ["sha256_hex", "commit_token"]) {
    const v = value[field];
    if (typeof v === "string") want[field] = v;
  }
  assert.deepEqual(got, want);
}

/**
 * The ETag a `delete_condition` input stands for.
 *
 * @param data - The input.
 * @returns The ETag text, as a listing could report it.
 */
function conditionEtag(data: Uint8Array): string {
  const text = new TextDecoder().decode(data.subarray(1));
  return (data[0] ?? 0) % 2 === 0 ? text : `"${text}"`;
}

/**
 * Reads an `If-Match` value character by character, as RFC 9110 defines it.
 *
 * @param header - The header value.
 * @returns `"*"`, the listed tags, or `null` when it is malformed.
 */
function readIfMatch(header: string): "*" | { weak: boolean; tag: string }[] | null {
  if (header === "*") return "*";
  const tags: { weak: boolean; tag: string }[] = [];
  let at = 0;
  for (;;) {
    const weak = header.startsWith("W/", at);
    if (weak) at += 2;
    if (header[at] !== '"') return null;
    let tag = "";
    for (at += 1; header[at] !== '"'; at += 1) {
      const code = header.charCodeAt(at);
      if (Number.isNaN(code) || code <= 0x20 || code === 0x7f || code > 0xff) return null;
      tag += header[at];
    }
    at += 1;
    tags.push({ weak, tag });
    while (header[at] === " " || header[at] === "\t") at += 1;
    if (at === header.length) return tags;
    if (header[at] !== ",") return null;
    at += 1;
    while (header[at] === " " || header[at] === "\t") at += 1;
  }
}

/**
 * An accepted identity must read back as one literal strong ETag, and only
 * identities that are none may be refused.
 *
 * @param data - The input.
 */
function checkDeleteCondition(data: Uint8Array): void {
  const etag = conditionEtag(data);
  const got = deleteCondition(etag);
  const inQuotes = etag.length >= 2 && etag[0] === '"' && etag[etag.length - 1] === '"';
  const tag = inQuotes ? etag.slice(1, -1) : etag;
  const plain =
    tag !== "" && [...tag].every((c) => c > " " && c <= "~" && !['"', "*", ","].includes(c));
  assert.equal(got !== null, plain, `${JSON.stringify(etag)} accepted: ${got !== null}`);
  if (got === null) return;
  assert.deepEqual(readIfMatch(got), [{ weak: false, tag }], "one literal strong ETag");
  assert.equal(deleteCondition(got), got, "a sent condition names itself");
}

/**
 * Replays the seeds and their mutations through an oracle.
 *
 * @param target - The corpus.
 * @param check - The oracle.
 */
function fuzz(target: string, check: (data: Uint8Array) => void): void {
  const corpus = seeds(target);
  assert.ok(corpus.length > 0, `${target} has seeds`);
  for (const [name, data] of corpus) {
    try {
      check(data);
    } catch (err) {
      assert.fail(`${target}/${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let iteration = 0; iteration < ITERATIONS; iteration++) {
    const [, seed] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    const input = mutate(seed, random);
    try {
      check(input);
    } catch (err) {
      assert.fail(
        `${target}: FUZZ_SEED=${SEED} iteration ${iteration} input ${hexOf(input)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
}

/**
 * Whether a seed is accepted by the reader its byte 0 picks.
 *
 * @param target - The corpus.
 * @param name - The seed.
 * @returns Whether it was read without an error.
 */
function seedReads(target: string, name: string): boolean {
  const data = new Uint8Array(readFileSync(new URL(`../fuzz/${target}/${name}`, import.meta.url)));
  const selector = data[0] ?? 0;
  const rest = data.subarray(1);
  const ok = (read: () => unknown): boolean => {
    try {
      read();
      return true;
    } catch {
      return false;
    }
  };
  if (target === "s3_reply") {
    switch (selector % 6) {
      case 0:
        return ok(() => parseListResult(rest, (selector & 0x40) === 0 ? 1000 : 2));
      case 1:
        return ok(() => parseUploadId(rest));
      case 2:
        return ok(() => parseResultEtag(rest, "CompleteMultipartUploadResult"));
      case 3:
        return ok(() => parseResultEtag(rest, "CopyObjectResult"));
      case 4:
        return ok(() => parseResultEtag(rest, "CopyPartResult"));
      default:
        return parseErrorReply(rest).code !== "";
    }
  }
  if (target === "sidecar") {
    const etag = SIDECAR_ETAGS[selector % SIDECAR_ETAGS.length] as string;
    return parseSidecar(rest, etag) !== null;
  }
  if (target === "delete_condition") return deleteCondition(conditionEtag(data)) !== null;
  if (target === "r2_event") {
    const prefix = (selector & 2) === 0 ? "" : "library/";
    return selector % 2 === 0
      ? ok(
          () =>
            parseR2Event(rest, { account: ACCOUNT, bucket: BUCKET, prefix }).length > 0 ||
            assert.fail(),
        )
      : ok(() => parsePullReply(rest));
  }
  switch (selector % 6) {
    case 0:
      return ok(() => parseEnvelope(rest));
    case 1:
      return ok(() => parseAccounts(rest));
    case 2:
      return ok(() => parseBucketCreated(rest));
    case 3:
      return ok(() => findPermissionGroup(rest, BUCKET_ITEM_WRITE) ?? assert.fail());
    case 4:
      return ok(() => parseMintedToken(rest));
    default:
      return bucketNameProblem(UTF8.decode(rest)) === null;
  }
}

test("s3_reply seeds and their mutations hold the oracle", () => {
  fuzz("s3_reply", checkS3Reply);
});

test("r2_event seeds and their mutations hold the oracle", () => {
  fuzz("r2_event", checkR2Event);
});

test("cloudflare_reply seeds and their mutations hold the oracle", () => {
  fuzz("cloudflare_reply", checkCloudflareReply);
});

test("delete_condition seeds and their mutations hold the oracle", () => {
  fuzz("delete_condition", checkDeleteCondition);
});

test("sidecar seeds and their mutations hold the oracle", () => {
  fuzz("sidecar", checkSidecar);
});

test("sidecars written as the store writes them read back exactly", () => {
  const random = prng(SEED ^ 0x51dec);
  for (let iteration = 0; iteration < ITERATIONS; iteration++) {
    const etag = randomKey(random);
    const record: Record<string, string> = { etag };
    if (random() < 0.7) record["sha256_hex"] = randomKey(random);
    if (random() < 0.7) record["commit_token"] = randomKey(random);
    const body = ENCODER.encode(JSON.stringify(record));
    assert.deepEqual(parseSidecar(body, etag), record);
    assert.equal(parseSidecar(body, `${etag}x`), null, "a record names only its own body");
  }
});

test("listings written from random models read back exactly", () => {
  const random = prng(SEED ^ 0x1157);
  for (let iteration = 0; iteration < ITERATIONS; iteration++) {
    const objects: ModelObject[] = Array.from({ length: Math.floor(random() * 5) }, () => ({
      key: randomKey(random),
      size: Math.floor(random() * 2 ** 40),
      etag: random() < 0.8 ? createHash("md5").update(String(random())).digest("hex") : null,
    }));
    const token = random() < 0.5 ? `tok/${Math.floor(random() * 1e9)}+&<x>=` : null;
    const doc = writeListing(objects, token, random);
    let page: ReturnType<typeof parseListResult>;
    try {
      page = parseListResult(ENCODER.encode(doc), 1000);
    } catch (err) {
      assert.fail(`FUZZ_SEED=${SEED} iteration ${iteration}: ${String(err)}\n${doc}`);
    }
    assert.deepEqual(
      page.objects.map((o) => [o.key, o.size, o.etag ?? null]),
      objects.map((o) => [o.key, o.size, o.etag === null ? null : `"${o.etag}"`]),
      doc,
    );
    assert.equal(page.nextToken ?? null, token, doc);
    const etag = createHash("md5").update(String(iteration)).digest("hex");
    const complete = `<CompleteMultipartUploadResult><Key>${writeText(objects[0]?.key ?? "k", random)}</Key><ETag>${writeText(`"${etag}-3"`, random)}</ETag></CompleteMultipartUploadResult>`;
    assert.equal(
      parseResultEtag(ENCODER.encode(complete), "CompleteMultipartUploadResult"),
      `"${etag}-3"`,
    );
    const id = `id-${etag}`;
    assert.equal(
      parseUploadId(
        ENCODER.encode(
          `<InitiateMultipartUploadResult><UploadId>${writeText(id, random)}</UploadId></InitiateMultipartUploadResult>`,
        ),
      ),
      id,
    );
  }
});

test("named seeds keep their meaning", () => {
  const accepted = (target: string): string[] =>
    seeds(target)
      .map(([name]) => name)
      .filter((name) => seedReads(target, name));
  assert.deepEqual(accepted("s3_reply"), [
    "complete",
    "copy_object",
    "copy_part",
    "error_control_message",
    "error_no_such_key",
    "list_char_refs",
    "list_empty",
    "list_truncated",
    "list_two",
    "upload_id",
  ]);
  assert.deepEqual(accepted("r2_event"), [
    "copy_object_no_prefix",
    "delete_object",
    "lifecycle_deletion",
    "multipart",
    "no_account",
    "pull_base64_and_text",
    "pull_empty",
    "pull_plain_json_body",
    "put_object",
    "unknown_action",
  ]);
  assert.deepEqual(accepted("sidecar"), [
    "empty_etag",
    "extra_fields",
    "native_full",
    "native_null_token",
    "plain_etag",
    "token_only",
    "wrong_types",
  ]);
  assert.deepEqual(accepted("delete_condition"), ["bare_md5", "multipart", "quoted_md5"]);
  assert.deepEqual(accepted("cloudflare_reply"), [
    "accounts_one",
    "accounts_two",
    "bucket_created",
    "bucket_name_ok",
    "bucket_owned",
    "envelope_ok",
    "groups_found",
    "token_minted",
  ]);
  const page = parseListResult(
    seeds("s3_reply")
      .find(([n]) => n === "list_char_refs")?.[1]
      .subarray(1) ?? new Uint8Array(0),
    1000,
  );
  assert.deepEqual(
    page.objects.map((o) => o.key),
    ["library/été<raw>"],
  );
  const error = parseErrorReply(
    seeds("s3_reply")
      .find(([n]) => n === "error_control_message")?.[1]
      .subarray(1) ?? new Uint8Array(0),
  );
  assert.deepEqual(error, { code: "Precondition Failed", message: "line break" });
});
