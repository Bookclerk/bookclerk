/**
 * In-memory `[[buckets]]` bindings for plugin tests.
 *
 * They check keys by the rules the host runs and refuse what the host
 * refuses (staged, checked and conditional writes, a byte range past the
 * object, a body that is not its declared length), so code that passes
 * against them does not first meet those errors on a deployed host. The
 * Rust and Python testkits' `TestBucket` behave the same way; all three are
 * held to one set of cases with the host's own binding.
 *
 * ```ts
 * import { readFileSync } from "node:fs";
 * import { createTestBuckets } from "@bookclerk/plugin-sdk/testkit";
 *
 * const buckets = createTestBuckets(readFileSync("plugin.toml", "utf8"));
 * const env = { ...buckets }; // env.FILES for `binding = "FILES"`
 * buckets.FILES.snapshot(); // what the plugin stored
 * ```
 *
 * @module
 */

import { createHash } from "node:crypto";

import { MAX_LIST_PAGE } from "./abi.js";
import type { StorageBinding } from "./env.js";
import { PluginError } from "./errors.js";
import type { ListPage, ObjectMetadata, PutResult, ReadResult } from "./plugin.js";
import { readManifestText } from "./tools/toml-exact.js";
import { validateManifest } from "./tools/validate.js";

/** Longest key or list prefix, in UTF-8 bytes (R2's object-key limit). */
const MAX_BUCKET_KEY_BYTES = 1024;

/**
 * End of the names a destination keeps for itself, in any ASCII case and with
 * the dots and spaces Windows would drop.
 */
const RESERVED_KEY_SEGMENT = /\.bookclerk-meta\.json[. ]*$/i;

/** Longest list cursor the host's bucket route forwards, in bytes. */
const MAX_BUCKET_CURSOR_BYTES = 4096;

/** Largest chunk of a read, as the host streams it. */
const READ_CHUNK_BYTES = 64 * 1024;

/** Write options a bucket refuses: it can't stage, check a digest or be conditional. */
const REFUSED_WRITE_OPTIONS = ["ifMatch", "ifNoneMatch", "stageOnly", "commitToken", "sha256"];

/** One stored object. */
interface StoredObject {
  /** The object's bytes. */
  bytes: Uint8Array;
  /** MIME type it was written with. */
  contentType?: string;
  /** Entity tag: equal exactly when the bytes are. */
  etag: string;
  /** When it was written, in milliseconds since the Unix epoch. */
  modifiedAtMs: number;
}

/** Options for {@link createTestBucket}. */
export interface TestBucketOptions {
  /** Clock in milliseconds since the Unix epoch (default `Date.now`). */
  now?: () => number;
}

/** Operations a test can make fail once with {@link TestBucket.failNext}. */
export type TestBucketOperation = "head" | "list" | "get" | "put" | "delete";

/** A `[[buckets]]` binding held in memory, with test controls. */
export interface TestBucket extends StorageBinding {
  /**
   * Make the next call of `op` reject with `error` instead of running, such
   * as `unavailable` for a destination that is not deployed.
   *
   * @param op - The operation.
   * @param error - What it rejects with.
   */
  failNext(op: TestBucketOperation, error: PluginError): void;
  /**
   * Every object's bytes, for assertions.
   *
   * @returns Key to a copy of its bytes, in key order.
   */
  snapshot(): Map<string, Uint8Array>;
}

/**
 * Builds the error the host answers for a refused argument.
 *
 * @param message - What was wrong.
 * @returns The error to throw.
 */
function invalid(message: string): PluginError {
  return PluginError.fromWire("invalid_params", message);
}

/**
 * Whether `text` holds a backslash or a control character (Unicode `Cc`).
 *
 * @param text - A key, prefix or segment.
 * @returns True when it does.
 */
function hasForbiddenCharacter(text: string): boolean {
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    if (char === "\\" || code < 0x20 || (code >= 0x7f && code < 0xa0)) return true;
  }
  return false;
}

/**
 * Checks a key, or the prefix of a listing, the way the host does.
 *
 * @param what - `key` or `list prefix`; a list prefix may be empty and may
 *   end part way through a segment.
 * @param text - The text the plugin sent.
 * @throws {PluginError} `invalid_params` when it is too long, or has an
 *   empty or dot segment, a backslash or a control character, or is a key
 *   with a segment a destination keeps for itself.
 */
function checkName(what: "key" | "list prefix", text: string): void {
  if (typeof text !== "string") throw invalid(`bucket ${what} must be a string`);
  const isKey = what === "key";
  if (isKey && text === "") throw invalid("bucket key is empty");
  if (new TextEncoder().encode(text).length > MAX_BUCKET_KEY_BYTES) {
    throw invalid(`bucket ${what} is longer than ${MAX_BUCKET_KEY_BYTES} bytes`);
  }
  if (hasForbiddenCharacter(text)) {
    throw invalid(`bucket ${what} holds a backslash or a control character`);
  }
  const segments = text.split("/");
  for (const [index, segment] of segments.entries()) {
    const partial = !isKey && index === segments.length - 1;
    if ((segment === "" && !partial) || segment === "." || segment === "..") {
      throw invalid(`bucket ${what} has an empty or dot segment`);
    }
    if (isKey && RESERVED_KEY_SEGMENT.test(segment)) {
      throw invalid("bucket key has a segment ending in the reserved .bookclerk-meta.json");
    }
  }
}

/**
 * Hashes bytes or text.
 *
 * @param data - What to hash.
 * @returns Lowercase hex SHA-256.
 */
function digest(data: Uint8Array | string): string {
  return createHash("sha256").update(data).digest("hex");
}

/**
 * Orders two keys by their UTF-8 bytes, as a listing does.
 *
 * @param a - One key.
 * @param b - The other.
 * @returns Negative, zero or positive.
 */
function byteOrder(a: string, b: string): number {
  return Buffer.compare(Buffer.from(a), Buffer.from(b));
}

/**
 * Picks the bytes a ranged read answers.
 *
 * @param bytes - The whole object.
 * @param range - The range asked for, if any.
 * @param range.offset - First byte.
 * @param range.length - Bytes to read, to the end when left out.
 * @returns The selected bytes.
 * @throws {PluginError} `invalid_params` for an empty window or one past
 *   the object.
 */
function window(bytes: Uint8Array, range?: { offset: number; length?: number }): Uint8Array {
  if (!range) return bytes;
  // Rounded as the binding rounds them before they reach the host.
  const start = Math.max(0, Math.floor(range.offset || 0));
  const length =
    range.length == null ? bytes.length - start : Math.max(0, Math.floor(range.length));
  const empty = range.length != null && length === 0;
  // Written so that `NaN` is refused too.
  if (empty || !(start <= bytes.length) || !(start + length <= bytes.length)) {
    throw invalid(
      `bucket range (offset ${range.offset}, length ${range.length}) is empty or past the object's ${bytes.length} bytes`,
    );
  }
  return bytes.subarray(start, start + length);
}

/**
 * Streams `bytes` in chunks no larger than the host's.
 *
 * @param bytes - What to stream.
 * @returns The stream.
 */
function streamed(bytes: Uint8Array): ReadableStream<Uint8Array> {
  let at = 0;
  return new ReadableStream<Uint8Array>({
    pull(controller): void {
      if (at >= bytes.length) {
        controller.close();
        return;
      }
      controller.enqueue(bytes.slice(at, at + READ_CHUNK_BYTES));
      at += READ_CHUNK_BYTES;
    },
  });
}

/**
 * Creates an in-memory bucket that answers as the host's does.
 *
 * A list cursor is opaque and stands for the last key of its page: once
 * that key is deleted the cursor answers `invalid_cursor`, as on a
 * local-disk destination, so a plugin that deletes while it lists has to
 * start over.
 *
 * @param options - The clock.
 * @returns The binding.
 */
export function createTestBucket(options: TestBucketOptions = {}): TestBucket {
  const now = options.now ?? Date.now;
  const objects = new Map<string, StoredObject>();
  const failures = new Map<TestBucketOperation, PluginError>();

  const failure = (op: TestBucketOperation): void => {
    const err = failures.get(op);
    if (err !== undefined) {
      failures.delete(op);
      throw err;
    }
  };
  const sortedKeys = (): string[] => [...objects.keys()].sort(byteOrder);

  return {
    async head(key): Promise<ObjectMetadata | null> {
      failure("head");
      checkName("key", key);
      const object = objects.get(key);
      if (object === undefined) return null;
      const { bytes, ...meta } = object;
      return { key, size: bytes.length, ...meta };
    },
    async list(listOptions = {}): Promise<ListPage> {
      failure("list");
      const prefix = listOptions.prefix ?? "";
      const cursor = listOptions.cursor ?? "";
      const limit = Math.max(0, Math.floor(Number(listOptions.limit ?? 0) || 0));
      checkName("list prefix", prefix);
      if (new TextEncoder().encode(cursor).length > MAX_BUCKET_CURSOR_BYTES) {
        throw invalid(`bucket list cursor is longer than ${MAX_BUCKET_CURSOR_BYTES} bytes`);
      }
      if (limit > MAX_LIST_PAGE) {
        throw invalid(`bucket list limit of ${limit} exceeds ${MAX_LIST_PAGE}`);
      }
      let keys = sortedKeys();
      if (cursor !== "") {
        const last = keys.findIndex((key) => digest(key) === cursor);
        if (last < 0) {
          throw PluginError.fromWire(
            "invalid_cursor",
            "list cursor is not valid; list again from the start",
          );
        }
        keys = keys.slice(last + 1);
      }
      keys = keys.filter((key) => key.startsWith(prefix));
      const page = keys.slice(0, limit || MAX_LIST_PAGE);
      const last = page.at(-1);
      return {
        objects: page.map((key) => {
          const { bytes, etag, modifiedAtMs } = objects.get(key) as StoredObject;
          return { key, size: bytes.length, etag, modifiedAtMs };
        }),
        ...(last !== undefined && page.length < keys.length ? { nextCursor: digest(last) } : {}),
      };
    },
    async get(key, readOptions): Promise<ReadResult> {
      failure("get");
      checkName("key", key);
      const object = objects.get(key);
      if (object === undefined) {
        throw PluginError.fromWire("not_found", "bucket object not found");
      }
      const body = streamed(window(object.bytes, readOptions?.range));
      const { bytes, contentType, etag } = object;
      return {
        meta: { key, size: bytes.length, ...(contentType ? { contentType } : {}), etag },
        body,
      };
    },
    async put(key, body, writeOptions = {}): Promise<PutResult> {
      failure("put");
      const given = writeOptions as Record<string, unknown>;
      for (const field of REFUSED_WRITE_OPTIONS) {
        const value = given[field];
        if (value != null && value !== false) {
          throw PluginError.fromWire("unsupported", `a bucket write does not take \`${field}\``);
        }
      }
      checkName("key", key);
      const bytes = new Uint8Array(await new Response(body).arrayBuffer());
      const { contentType, contentLength } = writeOptions;
      if (contentLength != null && contentLength !== bytes.length) {
        throw invalid("the object body did not match its declared length");
      }
      const etag = digest(bytes);
      objects.set(key, {
        bytes,
        ...(contentType ? { contentType } : {}),
        etag,
        modifiedAtMs: now(),
      });
      return { key, bytesWritten: bytes.length, etag };
    },
    async delete(key): Promise<void> {
      failure("delete");
      checkName("key", key);
      objects.delete(key);
    },
    failNext(op, error): void {
      failures.set(op, error);
    },
    snapshot(): Map<string, Uint8Array> {
      return new Map(
        sortedKeys().map((key) => [key, (objects.get(key) as StoredObject).bytes.slice()]),
      );
    },
  };
}

/**
 * Creates an empty {@link TestBucket} for each `[[buckets]]` row of a
 * manifest, ready to spread into a test's `env`.
 *
 * @param pluginToml - The text of the plugin's `plugin.toml`.
 * @param options - Options every bucket gets.
 * @returns The buckets by binding name; empty when the manifest declares none.
 * @throws {Error} When the host would refuse the manifest.
 */
export function createTestBuckets(
  pluginToml: string,
  options: TestBucketOptions = {},
): Record<string, TestBucket> {
  const manifest = readManifestText(pluginToml).view;
  validateManifest(manifest);
  return Object.fromEntries(
    (manifest.buckets ?? []).map((row) => [String(row.binding), createTestBucket(options)]),
  );
}
