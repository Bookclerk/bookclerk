/**
 * Fuzzing for what the S3 guest reads from outside, as the fuzzing ADR asks
 * of boundaries outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * Three targets, each with a seed corpus under `fuzz/`:
 *
 * - `s3_event`: one message from the bucket's notification queue. An even
 *   byte 0 reads it with no key prefix, an odd one under `library/`; the
 *   rest is the body (the framing and seeds of the Rust target this guest
 *   replaces).
 * - `sqs_reply`: an even byte 0 reads an SQS `ReceiveMessage` reply, an odd
 *   one the error an SQS reply names; the rest is the reply.
 * - `aws_config`: byte 0 picks a reader (`% 4`: a shared credentials file,
 *   a shared config file, the instance or container credentials JSON, the
 *   instance's role list; bit 4 resolves the `work` profile instead of
 *   `default`), the rest is what the host or the metadata service handed
 *   over.
 *
 * Each seed is replayed, then seeded mutations of the seeds (byte edits,
 * and edits to the parsed JSON tree or the file's lines) are checked
 * against independent restatements of each reader. The shared files are
 * also checked against files written from random models, which must read
 * back exactly. `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a
 * failure prints the seed, iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import "./sdk.ts";

const events = await import("../src/s3-events.ts");
const {
  EventParseError,
  MAX_EVENT_KEY_BYTES,
  MAX_EVENT_MESSAGE_BYTES,
  MAX_RECEIPT_BYTES,
  MAX_RECEIVE_MESSAGES,
  MAX_SQS_ERROR_CHARS,
  ReceiveReplyError,
  parseReceiveReply,
  parseS3Event,
  sqsErrorText,
} = events;
const config = await import("@bookclerk/bucket-store/aws-config");
const {
  AwsConfigError,
  MAX_ACCESS_KEY_ID_CHARS,
  MAX_INI_BYTES,
  MAX_INI_KEYS,
  MAX_INI_SECTIONS,
  MAX_INSTANCE_REPLY_BYTES,
  MAX_SECRET_KEY_CHARS,
  MAX_SESSION_TOKEN_CHARS,
  parseIni,
  parseInstanceCredentials,
  parseRoleList,
  resolveProfile,
} = config;

type IniFile = ReturnType<typeof parseIni>;
type AwsKey = ReturnType<typeof parseInstanceCredentials>;

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x5333);
/** Mutated inputs checked per target. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);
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
 * The kind an error from {@link attempt} carries.
 *
 * @param value - The error marker.
 * @returns Its `kind`.
 */
function kindOf(value: { error: Error }): string {
  return (value.error as Error & { kind: string }).kind;
}

// ---------------------------------------------------------------------------
// s3_event
// ---------------------------------------------------------------------------

/** One change as the oracle states it: key, kind, and size / ETag / version. */
type Expected = [string, string, [number, string | null, string | null] | null];

/**
 * A non-empty string member, else `null`.
 *
 * @param item - The object.
 * @param name - The member.
 * @returns The text.
 */
function nonEmpty(item: Record<string, unknown>, name: string): string | null {
  const value = item[name];
  return typeof value === "string" && value !== "" ? value : null;
}

/**
 * Form decoding written differently from the guest's: walks code points,
 * reads `%XX` with `parseInt`, and keeps a broken escape's `%` as it is.
 *
 * @param encoded - The key as stated.
 * @returns The bytes, and whether every escape was well formed.
 */
function percentDecode(encoded: string): { bytes: number[]; clean: boolean } {
  const bytes: number[] = [];
  let clean = true;
  const chars = [...encoded];
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i] as string;
    if (c === "%") {
      const hex = (chars[i + 1] ?? "") + (chars[i + 2] ?? "");
      if (/^[0-9a-fA-F]{2}$/.test(hex)) {
        bytes.push(parseInt(hex, 16));
        i += 2;
        continue;
      }
      clean = false;
    }
    bytes.push(...ENCODER.encode(c === "+" ? " " : c));
  }
  return { bytes, clean };
}

/**
 * Appends the change for one event when its key is under `prefix`.
 *
 * @param out - The changes so far.
 * @param fullKey - The object's full key.
 * @param kind - The change kind, or `null` for an ignored event.
 * @param item - The event's object member.
 * @param etagField - Where the ETag is.
 * @param version - The version id.
 * @param prefix - The destination's prefix.
 */
function pushChange(
  out: Expected[],
  fullKey: string,
  kind: string | null,
  item: Record<string, unknown>,
  etagField: string,
  version: string | null,
  prefix: string,
): void {
  if (kind === null || !fullKey.startsWith(prefix)) return;
  const key = fullKey.slice(prefix.length);
  if (key === "") return;
  const size = item["size"];
  let info: Expected[2] = null;
  if (kind === "upserted" && typeof size === "number") {
    const etag = nonEmpty(item, etagField);
    const quoted =
      etag === null
        ? null
        : etag.length >= 2 && etag[0] === '"' && etag[etag.length - 1] === '"'
          ? etag
          : `"${etag}"`;
    info = [size, quoted, version];
  }
  out.push([key, kind, info]);
}

/** Families of S3 notification events the feed ignores. */
const IGNORED_FAMILIES = [
  "ObjectTagging",
  "ObjectAcl",
  "LifecycleTransition",
  "IntelligentTiering",
  "ObjectAccessed",
  "s3",
];

/** EventBridge detail types the feed ignores. */
const IGNORED_DETAIL_TYPES = [
  "Object Tags Added",
  "Object Tags Deleted",
  "Object ACL Updated",
  "Object Storage Class Changed",
  "Object Access Tier Changed",
  "Object Restore Initiated",
  "Object Restore Expired",
];

/**
 * The changes a message holds, read straight from the JSON tree: the
 * shape is the first non-null top-level member of `Records`, `Event`,
 * `Type` and `source`.
 *
 * @param value - The parsed message.
 * @param prefix - The destination's prefix.
 * @param depth - Envelopes unwrapped so far.
 * @returns The changes, or `null` when the message is not readable.
 */
function restateEvent(value: unknown, prefix: string, depth: number): Expected[] | null {
  if (!isObject(value)) return null;
  const member = (name: string): unknown => (value[name] === null ? undefined : value[name]);
  if (member("Records") !== undefined) {
    const records = member("Records");
    if (!Array.isArray(records)) return null;
    const out: Expected[] = [];
    for (const record of records) {
      if (!isObject(record) || !isObject(record["s3"])) return null;
      const s3 = record["s3"];
      const bucket = s3["bucket"];
      const item = s3["object"];
      if (!isObject(bucket) || !isObject(item) || typeof bucket["name"] !== "string") return null;
      if (bucket["name"] !== BUCKET) continue;
      if (typeof item["key"] !== "string") return null;
      const { bytes, clean } = percentDecode(item["key"]);
      const want = [...ENCODER.encode(prefix)];
      // Keys outside the prefix are skipped before they are judged.
      if (want.some((b, i) => bytes[i] !== b)) continue;
      if (!clean) return null;
      let key: string;
      try {
        key = UTF8.decode(Uint8Array.from(bytes));
      } catch {
        return null;
      }
      if (typeof record["eventName"] !== "string") return null;
      let name = record["eventName"];
      if (name.startsWith("s3:")) name = name.slice(3);
      const colon = name.indexOf(":");
      const family = colon < 0 ? name : name.slice(0, colon);
      const action = colon < 0 ? "" : name.slice(colon + 1);
      const version = nonEmpty(item, "versionId");
      const removal = family === "ObjectRemoved" || family === "LifecycleExpiration";
      let kind: string | null;
      if (
        family === "ObjectCreated" &&
        ["Put", "Post", "Copy", "CompleteMultipartUpload"].includes(action)
      ) {
        kind = "upserted";
      } else if (removal && action === "DeleteMarkerCreated") {
        kind = "removed";
      } else if (removal && action === "Delete") {
        kind = version === null ? "removed" : "changed";
      } else if (IGNORED_FAMILIES.includes(family)) {
        kind = null;
      } else {
        kind = "changed";
      }
      pushChange(out, key, kind, item, "eTag", version, prefix);
    }
    return out;
  }
  if (member("Event") !== undefined) return member("Event") === "s3:TestEvent" ? [] : null;
  if (member("Type") !== undefined) {
    if (member("Type") !== "Notification" || depth > 0) return null;
    const message = value["Message"];
    if (typeof message !== "string") return null;
    let inner: unknown;
    try {
      inner = JSON.parse(message) as unknown;
    } catch {
      return null;
    }
    return restateEvent(inner, prefix, 1);
  }
  if (member("source") === "aws.s3") {
    const detail = value["detail"];
    if (!isObject(detail) || !isObject(detail["bucket"]) || !isObject(detail["object"])) {
      return null;
    }
    const item = detail["object"];
    if (detail["bucket"]["name"] !== BUCKET) return [];
    if (typeof item["key"] !== "string") return null;
    const version = nonEmpty(item, "version-id");
    const permanent = detail["deletion-type"] === "Permanently Deleted";
    const type = value["detail-type"];
    if (typeof type !== "string") return null;
    let kind: string | null;
    if (type === "Object Created") kind = "upserted";
    else if (type === "Object Deleted")
      kind = permanent && version !== null ? "changed" : "removed";
    else if (IGNORED_DETAIL_TYPES.includes(type)) kind = null;
    else kind = "changed";
    const out: Expected[] = [];
    pushChange(out, item["key"], kind, item, "etag", version, prefix);
    return out;
  }
  return null;
}

/**
 * The `s3_event` oracle.
 *
 * @param data - Prefix byte and message body.
 */
function checkS3Event(data: Uint8Array): void {
  if (data.length === 0) return;
  const prefix = (data[0] as number) % 2 === 0 ? "" : "library/";
  const body = data.subarray(1);
  const got = attempt(() => parseS3Event(body, { bucket: BUCKET, prefix }), [EventParseError]);
  if (body.length > MAX_EVENT_MESSAGE_BYTES) {
    assert.ok(failed(got) && kindOf(got) === "too_large", "an oversized body is refused");
    return;
  }
  if (failed(got)) return;
  for (const { change } of got) {
    assert.ok(change.key.length > 0, "empty key");
    assert.ok(!change.key.includes("\0"), "NUL in a key");
    assert.ok(ENCODER.encode(change.key).length <= MAX_EVENT_KEY_BYTES, "key over the cap");
    if (change.kind !== "upserted") assert.equal(change.info, undefined, "info on a non-upsert");
    if (change.info !== undefined) {
      assert.equal(change.info.key, change.key);
      assert.equal(change.info.signature, change.info.etag);
    }
  }
  const expected = restateEvent(json(body), prefix, 0);
  assert.ok(expected !== null, "the restatement accepts what the parser does");
  assert.deepEqual(
    got.map(({ change }): Expected => [
      change.key,
      change.kind,
      change.info === undefined
        ? null
        : [change.info.size, change.info.etag ?? null, change.info.versionId ?? null],
    ]),
    expected,
    "parser and restatement disagree",
  );
}

// ---------------------------------------------------------------------------
// sqs_reply
// ---------------------------------------------------------------------------

/**
 * The messages a receive reply holds, restated, or `null` when it must be
 * refused.
 *
 * @param bytes - The reply.
 * @returns Body text and receipt of each message.
 */
function restateReceive(bytes: Uint8Array): [string, string][] | null {
  const value = json(bytes);
  if (!isObject(value)) return null;
  const listed = value["Messages"];
  if (listed === undefined || listed === null) return [];
  if (!Array.isArray(listed) || listed.length > MAX_RECEIVE_MESSAGES) return null;
  const out: [string, string][] = [];
  for (const message of listed) {
    if (!isObject(message)) return null;
    const body = message["Body"];
    const receipt = message["ReceiptHandle"];
    if (typeof body !== "string" || typeof receipt !== "string") return null;
    const printable = [...receipt].every((c) => c >= "!" && c <= "~");
    if (receipt.length === 0 || receipt.length > MAX_RECEIPT_BYTES || !printable) return null;
    out.push([body, receipt]);
  }
  return out;
}

/**
 * The `sqs_reply` oracle.
 *
 * @param data - Selector byte and reply.
 */
function checkSqsReply(data: Uint8Array): void {
  const selector = data[0] ?? 0;
  const rest = data.subarray(1);
  if (selector % 2 === 1) {
    const text = attempt(() => sqsErrorText(rest), []);
    if (failed(text)) return;
    assert.ok([...text].length <= MAX_SQS_ERROR_CHARS, "error text over the cap");
    assert.ok(!/[\u0000-\u001f\u007f]/.test(text), "control character in error text");
    const value = json(rest);
    if (!isObject(value)) {
      assert.equal(text, "");
      return;
    }
    const type = value["__type"];
    const code = typeof type === "string" ? type.slice(type.lastIndexOf("#") + 1) : "";
    const raw = value["message"] ?? value["Message"];
    const message = typeof raw === "string" ? raw : "";
    const joined = [code, message].filter((part) => part !== "").join(": ");
    const clean = [...joined]
      .map((c) => ((c.codePointAt(0) ?? 0) < 0x20 || c === "\u007f" ? " " : c))
      .slice(0, MAX_SQS_ERROR_CHARS)
      .join("");
    assert.equal(text, clean);
    return;
  }
  const got = attempt(() => parseReceiveReply(rest), [ReceiveReplyError]);
  const expected = restateReceive(rest);
  if (failed(got)) {
    assert.equal(expected, null, `the reply was refused: ${got.error.message}`);
    return;
  }
  assert.ok(expected !== null, "the restatement refuses what the parser accepted");
  assert.deepEqual(
    got.map((m): [string, string] => [UTF8.decode(m.body), m.receipt]),
    expected,
  );
}

// ---------------------------------------------------------------------------
// aws_config
// ---------------------------------------------------------------------------

/** What the restated INI reader answers: the sections, or an error kind. */
type IniAnswer = { file: Map<string, Map<string, string>> } | { error: string };

/**
 * Whether a character is whitespace as JavaScript's `trim` sees it.
 *
 * @param c - One character.
 * @returns `true` for whitespace.
 */
function isSpace(c: string): boolean {
  return c !== "" && c.trim() === "";
}

/**
 * The shared-file reader restated: line by line, by character.
 *
 * @param text - The file.
 * @returns The sections, or the error kind it is refused with.
 */
function restateIni(text: string): IniAnswer {
  if (text.length > MAX_INI_BYTES) return { error: "too_large" };
  const file = new Map<string, Map<string, string>>();
  let section: Map<string, string> | null = null;
  let keyIndent = -1;
  for (let line of text.split("\n")) {
    if (line.endsWith("\r")) line = line.slice(0, -1);
    if (line.startsWith("﻿")) line = line.slice(1);
    const body = line.trim();
    if (body === "" || body[0] === "#" || body[0] === ";") continue;
    let indent = 0;
    while (line[indent] === " " || line[indent] === "\t") indent++;
    if (keyIndent >= 0 && indent > keyIndent) continue;
    if (body[0] === "[") {
      const close = body.indexOf("]");
      if (close < 0) return { error: "malformed" };
      const after = body.slice(close + 1).trim();
      if (after !== "" && after[0] !== "#" && after[0] !== ";") return { error: "malformed" };
      let name = "";
      let gap = false;
      for (const c of body.slice(1, close)) {
        if (isSpace(c)) gap = true;
        else {
          if (gap && name !== "") name += " ";
          gap = false;
          name += c;
        }
      }
      if (name === "") return { error: "malformed" };
      if (!file.has(name)) {
        if (file.size === MAX_INI_SECTIONS) return { error: "too_large" };
        file.set(name, new Map());
      }
      section = file.get(name) ?? null;
      keyIndent = -1;
      continue;
    }
    const eq = body.indexOf("=");
    if (eq < 1) return { error: "malformed" };
    if (section === null) continue;
    keyIndent = indent;
    const key = body.slice(0, eq).trim().toLowerCase();
    let value = body.slice(eq + 1).trim();
    for (let i = 1; i < value.length; i++) {
      if (
        (value[i] === "#" || value[i] === ";") &&
        (value[i - 1] === " " || value[i - 1] === "\t")
      ) {
        value = value.slice(0, i - 1).trim();
        break;
      }
    }
    if (key === "") return { error: "malformed" };
    if (!section.has(key) && section.size === MAX_INI_KEYS) return { error: "too_large" };
    section.set(key, value);
  }
  return { file };
}

/**
 * Whether a key part is a usable header value: printable ASCII with no
 * space, within `max` characters.
 *
 * @param value - The part.
 * @param max - The cap.
 * @returns `true` when it is.
 */
function tokenOk(value: string, max: number): boolean {
  if (value.length === 0 || value.length > max) return false;
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code < 0x21 || code > 0x7e) return false;
  }
  return true;
}

/**
 * A key restated, or the error kind it is refused with.
 *
 * @param id - Access key id.
 * @param secret - Secret.
 * @param token - Session token.
 * @returns The key or the error.
 */
function restateKey(
  id: string,
  secret: string,
  token: string | undefined,
): { key: AwsKey } | { error: string } {
  if (!tokenOk(id, MAX_ACCESS_KEY_ID_CHARS) || !tokenOk(secret, MAX_SECRET_KEY_CHARS)) {
    return { error: "bad_key" };
  }
  if (token === undefined || token === "") {
    return { key: { accessKeyId: id, secretAccessKey: secret } };
  }
  if (!tokenOk(token, MAX_SESSION_TOKEN_CHARS)) return { error: "bad_key" };
  return { key: { accessKeyId: id, secretAccessKey: secret, sessionToken: token } };
}

/**
 * Profile resolution restated over one file's sections.
 *
 * @param file - The sections.
 * @param fromConfig - Whether the file is the config file.
 * @param profile - The profile.
 * @returns The answer's shape: `missing`, `unsupported`, `noKey`, the key,
 *   or the error kind.
 */
function restateProfile(
  file: Map<string, Map<string, string>>,
  fromConfig: boolean,
  profile: string,
): unknown {
  let section = file.get(profile);
  if (fromConfig) {
    section =
      profile === "default"
        ? (file.get("default") ?? file.get("profile default"))
        : file.get(`profile ${profile}`);
  }
  if (section === undefined) return { kind: "missing" };
  const read = (key: string): string | undefined => {
    const value = section.get(key);
    return value === "" ? undefined : value;
  };
  const set = (key: string): boolean => read(key) !== undefined;
  const winsOverKeys = [
    "role_arn",
    "source_profile",
    "credential_source",
    "sso_session",
    "sso_start_url",
    "sso_account_id",
    "sso_role_name",
    "web_identity_token_file",
  ];
  if (winsOverKeys.some(set)) return { kind: "unsupported" };
  const id = read("aws_access_key_id");
  const secret = read("aws_secret_access_key");
  if (id !== undefined && secret !== undefined) {
    const key = restateKey(id, secret, read("aws_session_token"));
    return "error" in key ? key : { kind: "key", key: key.key };
  }
  if (id !== undefined || secret !== undefined) return { error: "malformed" };
  return set("credential_process") ? { kind: "unsupported" } : { kind: "noKey" };
}

/**
 * The instance credentials reply restated.
 *
 * @param bytes - The reply.
 * @returns The key or the error kind.
 */
function restateInstance(bytes: Uint8Array): { key: AwsKey } | { error: string } {
  if (bytes.length > MAX_INSTANCE_REPLY_BYTES) return { error: "too_large" };
  const value = json(bytes);
  if (!isObject(value)) return { error: "malformed" };
  if ("Code" in value && value["Code"] !== "Success") return { error: "malformed" };
  const fields = ["AccessKeyId", "SecretAccessKey", "Token", "Expiration"].map((f) => value[f]);
  if (!fields.every((f): f is string => typeof f === "string")) return { error: "malformed" };
  const [id, secret, token, expiration] = fields as [string, string, string, string];
  const key = restateKey(id, secret, token);
  if ("error" in key) return key;
  const at = new Date(expiration).getTime();
  if (Number.isNaN(at) || at <= 0) return { error: "malformed" };
  return { key: { ...key.key, expiresAtMs: at } };
}

/**
 * The `aws_config` oracle.
 *
 * @param data - Selector byte and input.
 */
function checkAwsConfig(data: Uint8Array): void {
  const selector = data[0] ?? 0;
  const rest = data.subarray(1);
  const profile = (selector & 0x10) === 0 ? "default" : "work";
  switch (selector % 4) {
    case 0:
    case 1: {
      let text: string;
      try {
        text = UTF8.decode(rest);
      } catch {
        return;
      }
      const fromConfig = selector % 4 === 1;
      const got = attempt(() => parseIni(text), [AwsConfigError]);
      const want = restateIni(text);
      if (failed(got)) {
        assert.ok("error" in want, `refused: ${got.error.message}`);
        assert.equal(kindOf(got), want.error);
        return;
      }
      assert.ok("file" in want, "the restatement refuses what the parser accepted");
      assert.deepEqual(got, want.file);
      const answer = attempt(
        () =>
          fromConfig ? resolveProfile(null, got, profile) : resolveProfile(got, null, profile),
        [AwsConfigError],
      );
      const expected = restateProfile(want.file, fromConfig, profile);
      if (failed(answer)) {
        assert.deepEqual({ error: kindOf(answer) }, expected);
      } else if (answer.kind === "unsupported") {
        assert.deepEqual({ kind: answer.kind }, expected);
      } else {
        assert.deepEqual(answer, expected);
      }
      return;
    }
    case 2: {
      const got = attempt(() => parseInstanceCredentials(rest), [AwsConfigError]);
      const want = restateInstance(rest);
      if (failed(got)) assert.deepEqual({ error: kindOf(got) }, want);
      else assert.deepEqual({ key: got }, want);
      return;
    }
    default: {
      let text: string;
      try {
        text = UTF8.decode(rest);
      } catch {
        return;
      }
      const got = attempt(() => parseRoleList(text), [AwsConfigError]);
      if (text.length > MAX_INSTANCE_REPLY_BYTES) {
        assert.ok(failed(got) && kindOf(got) === "too_large");
        return;
      }
      const first = text
        .split("\n")
        .map((line) => line.trim())
        .find((line) => line.length > 0);
      const usable =
        first !== undefined &&
        first.length <= 64 &&
        [...first].every((c) => /[A-Za-z0-9]/.test(c) || "+=,.@_-".includes(c));
      if (failed(got)) assert.ok(!usable, `refused ${JSON.stringify(first)}`);
      else assert.equal(got, first);
    }
  }
}

// ---------------------------------------------------------------------------
// Mutation and the driver
// ---------------------------------------------------------------------------

/** Values spliced into JSON trees. */
const VALUES: unknown[] = [
  null,
  true,
  0,
  -1,
  1.5,
  2 ** 53,
  "",
  "a\u0000b",
  "x".repeat(1100),
  BUCKET,
  "other",
  "library/x",
  "library%2Fx",
  "%zz",
  "s3:TestEvent",
  "ObjectCreated:Put",
  "ObjectRemoved:Delete",
  "Object Created",
  "Notification",
  "Success",
  "2026-11-30T18:00:00Z",
  "a b",
  [],
  {},
];

/** Lines spliced into shared files. */
const LINES = [
  "[default]",
  "[profile work]",
  "[work]",
  "[ open",
  "aws_access_key_id = AKIAEXAMPLE0000001",
  "aws_secret_access_key = s#;cret ; note",
  "aws_session_token =",
  "role_arn = arn:aws:iam::1:role/x",
  "  nested = value",
  "no equals",
  "= value",
  "﻿# bom",
  "; comment",
];

/**
 * Mutates one seed: a byte edit, a cut, or an edit to its JSON tree or its
 * lines.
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
  if (text !== null && value === undefined && random() < 0.6) {
    const lines = text.split(/(?<=\n)/);
    const at = Math.floor(random() * (lines.length + 1));
    const roll = random();
    if (roll < 0.3) lines.splice(at, 1);
    else if (roll < 0.5) lines.splice(at, 0, lines[at] ?? "");
    else lines.splice(at, 0, `${pick(LINES)}${random() < 0.5 ? "\n" : "\r\n"}`);
    return frame(lines.join(""));
  }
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
    pick([0, 0x22, 0x25, 0x2b, 0x5b, 0x5d, 0x3d, 0x23, 0x3b, 0x5c, 0x7b, 0x7d, 0xc3, 0xff, 0x0a]),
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
 * Whether a seed is accepted, with something to report, by the reader its
 * byte 0 picks.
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
      return read() !== false;
    } catch {
      return false;
    }
  };
  if (target === "s3_event") {
    const prefix = selector % 2 === 0 ? "" : "library/";
    return ok(() => parseS3Event(rest, { bucket: BUCKET, prefix }).length > 0);
  }
  if (target === "sqs_reply") {
    return selector % 2 === 0
      ? ok(() => parseReceiveReply(rest).length > 0)
      : sqsErrorText(rest) !== "";
  }
  const profile = (selector & 0x10) === 0 ? "default" : "work";
  switch (selector % 4) {
    case 0:
      return ok(() => resolveProfile(parseIni(UTF8.decode(rest)), null, profile).kind === "key");
    case 1:
      return ok(() => resolveProfile(null, parseIni(UTF8.decode(rest)), profile).kind === "key");
    case 2:
      return ok(() => parseInstanceCredentials(rest));
    default:
      return ok(() => parseRoleList(UTF8.decode(rest)));
  }
}

test("s3_event seeds and their mutations hold the oracle", () => {
  fuzz("s3_event", checkS3Event);
});

test("sqs_reply seeds and their mutations hold the oracle", () => {
  fuzz("sqs_reply", checkSqsReply);
});

test("aws_config seeds and their mutations hold the oracle", () => {
  fuzz("aws_config", checkAwsConfig);
});

test("shared files written from random models read back exactly", () => {
  const random = prng(SEED ^ 0xa75);
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  const word = (): string =>
    Array.from({ length: 1 + Math.floor(random() * 12) }, () =>
      pick([..."abcXYZ019_-./+=#;:"]),
    ).join("");
  for (let iteration = 0; iteration < ITERATIONS; iteration++) {
    const model: IniFile = new Map();
    const lines: string[] = [];
    if (random() < 0.3) lines.push("# written by hand");
    for (let s = 0; s < 1 + Math.floor(random() * 4); s++) {
      const name = random() < 0.5 ? `profile ${word()}` : word();
      if (name.startsWith("#") || name.startsWith(";")) continue;
      const section = model.get(name) ?? new Map<string, string>();
      model.set(name, section);
      lines.push(
        `[${name.replace(" ", pick([" ", "  ", "\t"]))}]${random() < 0.2 ? " # note" : ""}`,
      );
      for (let k = 0; k < Math.floor(random() * 5); k++) {
        const key = `aws_${word().replace(/[^a-z0-9_]/gi, "x")}`;
        // A value keeps `#` and `;` unless whitespace comes before them.
        const value = word();
        section.set(key.toLowerCase(), value);
        const pad = (): string => pick(["", " ", "\t", "  "]);
        lines.push(`${key}${pad()}=${pad()}${value}${random() < 0.2 ? " ; trailing" : ""}`);
        if (random() < 0.1) lines.push(pick(["", "; between", "  nested = dropped"]));
      }
    }
    const text = lines.join(random() < 0.5 ? "\n" : "\r\n");
    let got: IniFile;
    try {
      got = parseIni(text);
    } catch (err) {
      assert.fail(`FUZZ_SEED=${SEED} iteration ${iteration}: ${String(err)}\n${text}`);
    }
    assert.deepEqual(got, model, text);
  }
});

test("named seeds keep their meaning", () => {
  const accepted = (target: string): string[] =>
    seeds(target)
      .map(([name]) => name)
      .filter((name) => seedReads(target, name));
  assert.deepEqual(accepted("s3_event"), [
    "delete_and_versioned",
    "eventbridge_created",
    "eventbridge_deleted",
    "minio_put",
    "put_direct",
    "sns_envelope",
  ]);
  assert.deepEqual(accepted("sqs_reply"), ["error_json", "receive_two"]);
  assert.deepEqual(accepted("aws_config"), [
    "config_default",
    "credentials_default",
    "credentials_named",
    "ecs_reply",
    "imds_reply",
    "role_list",
  ]);
});
