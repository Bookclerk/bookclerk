// The B2 bucket client against a fake B2 native API: sign-in and its
// renewal, range reads, uploads, listing pages, deletes of every version,
// the settings check, and the cached block reader over a bucket.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import type { HttpRequest, HttpResponse, HttpTransport } from "@backblaze-labs/b2-sdk";

import {
  b2Bucket,
  bucketConfig,
  MAX_OBJECT_BYTES,
  RETRY_WAITS_MS,
  SESSION_MS,
  type BucketConfig,
  type CatalogBucket,
} from "./bucket.ts";
import { BLOCK, bucketBlocks, ReadTimes } from "./storage.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/** Well-formed settings. */
const ENV = {
  B2_BUCKET: "bookclerk-catalog",
  B2_KEY_ID: "004key",
  B2_APPLICATION_KEY: "secret-key",
};

/** The checked settings. */
const CONFIG: BucketConfig = bucketConfig(ENV);

/** The fake's hosts. */
const API = "https://api004.backblazeb2.com";
const DOWNLOAD = "https://f004.backblazeb2.com";
const UPLOAD = "https://pod-000-1000-00.backblazeb2.com/b2api/v4/b2_upload_file/bkt1/c1";

/** A B2 error reply. */
function b2Error(status: number, code: string): Response {
  return Response.json({ status, code, message: code }, { status });
}

/** A fake B2 account holding one bucket's files as versions. */
class FakeB2 implements HttpTransport {
  /** Versions by name, oldest first. */
  readonly files = new Map<string, { id: string; bytes: Uint8Array }[]>();
  /** Calls by API name. */
  readonly calls: string[] = [];
  /** Sign-ins so far; each gets a new token. */
  signIns = 0;
  /** Tokens the fake now refuses as expired. */
  readonly expired = new Set<string>();
  /** Replaces the fake's reply for a call, when it returns one. */
  override: (call: string, request: Request) => Response | undefined = () => undefined;
  /** Version ids handed out. */
  #ids = 0;

  /** The fake's current token. */
  get token(): string {
    return `tok${this.signIns}`;
  }

  /**
   * Answers one SDK request.
   *
   * @param input - The request.
   * @returns The reply.
   */
  async send(input: HttpRequest): Promise<HttpResponse> {
    const request = new Request(input.url, {
      method: input.method,
      headers: input.headers ?? {},
      ...(input.body === undefined || input.body === null ? {} : { body: input.body }),
    });
    const url = new URL(request.url);
    const call = url.pathname.startsWith("/file/")
      ? "download"
      : url.href.startsWith(UPLOAD)
        ? "upload"
        : (url.pathname.split("/").pop() ?? "");
    this.calls.push(call);
    const replaced = this.override(call, request);
    if (replaced !== undefined) return replaced;
    if (call === "b2_authorize_account") {
      this.signIns++;
      return Response.json({
        accountId: "acc",
        authorizationToken: this.token,
        applicationKeyExpirationTimestamp: null,
        apiInfo: {
          storageApi: {
            infoType: "storageApi",
            apiUrl: API,
            downloadUrl: DOWNLOAD,
            s3ApiUrl: "https://s3.us-west-004.backblazeb2.com",
            absoluteMinimumPartSize: 5_000_000,
            recommendedPartSize: 100_000_000,
            bucketId: null,
            bucketName: null,
            namePrefix: null,
            allowed: {
              capabilities: ["listFiles", "readFiles", "writeFiles", "deleteFiles"],
              buckets: [{ id: "bkt1", name: CONFIG.bucket }],
              bucketId: null,
              bucketName: null,
              namePrefix: null,
            },
          },
        },
      });
    }
    const token = request.headers.get("authorization") ?? "";
    if (call !== "upload" && this.expired.has(token)) return b2Error(401, "expired_auth_token");
    if (call !== "upload") assert.equal(token, this.token);
    switch (call) {
      case "download": {
        const name = decodeURIComponent(url.pathname.slice(`/file/${CONFIG.bucket}/`.length));
        const bytes = this.files.get(name)?.at(-1)?.bytes;
        if (bytes === undefined) return b2Error(404, "not_found");
        const headers = {
          "x-bz-file-name": encodeURIComponent(name),
          "x-bz-file-id": "id",
          "x-bz-content-sha1": "none",
          "content-type": "application/octet-stream",
        };
        const range = /^bytes=(\d+)-(\d+)$/.exec(request.headers.get("range") ?? "");
        if (range === null) return new Response(bytes, { status: 200, headers });
        const start = Number(range[1]);
        const end = Math.min(Number(range[2]), bytes.length - 1);
        return new Response(bytes.slice(start, end + 1), {
          status: 206,
          headers: { ...headers, "content-range": `bytes ${start}-${end}/${bytes.length}` },
        });
      }
      case "b2_get_upload_url":
        return Response.json({ bucketId: "bkt1", uploadUrl: UPLOAD, authorizationToken: "up" });
      case "upload": {
        assert.equal(token, "up");
        const name = decodeURIComponent(request.headers.get("x-bz-file-name") ?? "");
        const bytes = new Uint8Array(await request.arrayBuffer());
        const digest = new Uint8Array(await crypto.subtle.digest("SHA-1", bytes));
        const sha1 = [...digest].map((b) => b.toString(16).padStart(2, "0")).join("");
        assert.equal(request.headers.get("x-bz-content-sha1"), sha1);
        const id = `v${++this.#ids}`;
        this.files.set(name, [...(this.files.get(name) ?? []), { id, bytes }]);
        return Response.json({
          accountId: "acc",
          action: "upload",
          bucketId: "bkt1",
          contentLength: bytes.length,
          contentSha1: sha1,
          contentMd5: null,
          contentType: "application/octet-stream",
          fileId: id,
          fileInfo: {},
          fileName: name,
          fileRetention: { isClientAuthorizedToRead: false, value: null },
          legalHold: { isClientAuthorizedToRead: false, value: null },
          replicationStatus: null,
          serverSideEncryption: { mode: null, algorithm: null },
          uploadTimestamp: 1,
        });
      }
      case "b2_list_file_names": {
        const body = (await request.json()) as { prefix: string; startFileName?: string };
        const names = [...this.files.keys()]
          .filter((k) => k.startsWith(body.prefix) && k >= (body.startFileName ?? ""))
          .sort();
        return Response.json({
          files: names.slice(0, 2).map((fileName) => ({ fileName, fileId: "x", action: "upload" })),
          nextFileName: names[2] ?? null,
        });
      }
      case "b2_list_file_versions": {
        const body = (await request.json()) as { prefix: string; startFileName: string };
        const versions = [...this.files.entries()]
          .filter(([k]) => k.startsWith(body.prefix) && k >= body.startFileName)
          .sort(([a], [b]) => (a < b ? -1 : 1))
          .flatMap(([fileName, list]) =>
            list.map((v) => ({ fileName, fileId: v.id, action: "upload" })),
          );
        return Response.json({ files: versions, nextFileName: null, nextFileId: null });
      }
      case "b2_delete_file_version": {
        const body = (await request.json()) as { fileName: string; fileId: string };
        const list = this.files.get(body.fileName)?.filter((v) => v.id !== body.fileId);
        if (list === undefined) return b2Error(404, "file_not_present");
        if (list.length === 0) this.files.delete(body.fileName);
        else this.files.set(body.fileName, list);
        return Response.json({ fileId: body.fileId, fileName: body.fileName });
      }
      default:
        return b2Error(400, "bad_request");
    }
  }
}

describe("bucketConfig", () => {
  it("reads the bucket and keys", () => {
    assert.deepEqual(CONFIG, { bucket: "bookclerk-catalog", keyId: "004key", key: "secret-key" });
  });

  it("names a bad setting without its value", () => {
    for (const [name, value] of [
      ["B2_BUCKET", "bad_bucket"],
      ["B2_BUCKET", "short"],
      ["B2_KEY_ID", ""],
      ["B2_APPLICATION_KEY", ""],
    ] as const) {
      assert.throws(
        () => bucketConfig({ ...ENV, [name]: value }),
        (error: Error) =>
          error.message.includes(name.slice(0, 6)) && !error.message.includes("secret-key"),
      );
    }
  });
});

describe("b2Bucket", () => {
  it("checks the staging bucket id before using any upload target", async () => {
    const b2 = new FakeB2();
    await assert.rejects(
      b2Bucket({ ...CONFIG, bucketId: "other" }, b2).put("key", Uint8Array.of(0)),
    );
    assert.deepEqual(b2.calls, ["b2_authorize_account"]);
    await b2Bucket({ ...CONFIG, bucketId: "bkt1" }, b2).put("key", Uint8Array.of(0));
    assert.equal(b2.files.size, 1);
  });

  it("writes, reads whole objects and ranges, and answers undefined for a missing key", async () => {
    const b2 = new FakeB2();
    const bucket = b2Bucket(CONFIG, b2);
    await bucket.put("index/g/0 1.parquet", Uint8Array.of(1, 2, 3, 4, 5));
    await bucket.put("index/g/0 2.parquet", Uint8Array.of(6));
    // One sign-in and one upload URL serve both writes.
    assert.deepEqual(b2.calls, ["b2_authorize_account", "b2_get_upload_url", "upload", "upload"]);
    assert.deepEqual(await bucket.get("index/g/0 1.parquet"), Uint8Array.of(1, 2, 3, 4, 5));
    assert.deepEqual(
      await bucket.get("index/g/0 1.parquet", { offset: 1, length: 2 }),
      Uint8Array.of(2, 3),
    );
    assert.equal(await bucket.get("missing"), undefined);
    assert.equal(await bucket.get("missing", { offset: 0, length: 1 }), undefined);
    assert.equal(b2.signIns, 1);
  });

  it("lists in pages and deletes every version, ignoring missing keys", async () => {
    const b2 = new FakeB2();
    const bucket = b2Bucket(CONFIG, b2);
    for (const key of ["p/a", "p/b", "p/c&d", "q/a", "p/a"])
      await bucket.put(key, Uint8Array.of(1));
    const first = await bucket.list("p/");
    assert.deepEqual(first, { keys: ["p/a", "p/b"], cursor: "p/c&d" });
    assert.deepEqual(await bucket.list("p/", first.cursor), { keys: ["p/c&d"] });
    await bucket.delete(["p/a", "p/c&d", "gone"]);
    assert.deepEqual([...b2.files.keys()].sort(), ["p/b", "q/a"]);
  });

  it("signs in again when the token expires or the session is old", async () => {
    const b2 = new FakeB2();
    let now = 0;
    const bucket = b2Bucket(CONFIG, b2, () => now);
    await bucket.put("a", Uint8Array.of(1));
    b2.expired.add(b2.token);
    assert.deepEqual(await bucket.get("a"), Uint8Array.of(1));
    assert.equal(b2.signIns, 2);
    now += SESSION_MS;
    assert.deepEqual(await bucket.list(""), { keys: ["a"] });
    assert.equal(b2.signIns, 3);
  });

  it("refuses a sign-in that does not name the bucket or points elsewhere, and retries it later", async () => {
    const b2 = new FakeB2();
    let reply: unknown = { authorizationToken: "t", apiInfo: { storageApi: {} } };
    b2.override = (call) => (call === "b2_authorize_account" ? Response.json(reply) : undefined);
    const bucket = b2Bucket(CONFIG, b2);
    await assert.rejects(bucket.get("a"), /not limited to bookclerk-catalog/);
    reply = undefined;
    b2.override = () => undefined;
    assert.equal(await bucket.get("a"), undefined);
  });

  it("fails a write or delete that B2 refuses, and drops a failed upload target", async () => {
    const b2 = new FakeB2();
    const bucket = b2Bucket(CONFIG, b2);
    await bucket.put("a", Uint8Array.of(1));
    b2.override = (call) => (call === "upload" ? b2Error(403, "access_denied") : undefined);
    await assert.rejects(bucket.put("b", Uint8Array.of(2)), /access_denied|403/);
    assert.equal(b2.files.has("b"), false);
    b2.override = () => undefined;
    b2.calls.length = 0;
    await bucket.put("b", Uint8Array.of(2));
    // The refused target was dropped, so the next write asks for a new one.
    assert.deepEqual(b2.calls, ["b2_get_upload_url", "upload"]);
    b2.override = (call) =>
      call === "b2_delete_file_version" ? b2Error(403, "access_denied") : undefined;
    await assert.rejects(bucket.delete(["a"]));
    assert.equal(b2.files.has("a"), true);
  });

  it("makes a call again while B2 is busy or the connection fails, and gives up in the end", async () => {
    const b2 = new FakeB2();
    const waits: number[] = [];
    const bucket = b2Bucket(CONFIG, b2, Date.now, async (ms) => {
      waits.push(ms);
    });
    /** Fails the next calls of one name with each reply in turn. */
    const failing = (name: string, replies: (() => Response)[]): void => {
      b2.override = (call) => (call === name ? replies.shift()?.() : undefined);
    };
    const busy = (): Response => b2Error(503, "service_unavailable");
    // Signing in, writing, listing and reading all count.
    failing("b2_authorize_account", [busy]);
    await bucket.put("a", Uint8Array.of(1));
    failing("upload", [busy]);
    await bucket.put("b", Uint8Array.of(2));
    failing("b2_list_file_names", [() => b2Error(429, "too_many_requests")]);
    assert.deepEqual(await bucket.list(""), { keys: ["a", "b"] });
    failing("download", [
      busy,
      () => {
        throw new TypeError("network connection lost");
      },
      () => b2Error(401, "expired_auth_token"),
      () => b2Error(500, "internal_error"),
    ]);
    assert.deepEqual(await bucket.get("a"), Uint8Array.of(1));
    assert.equal(waits.length, 6);
    assert.equal(b2.signIns, 2);
    // Each wait is between half and all of its length.
    waits.length = 0;
    b2.calls.length = 0;
    b2.override = (call) => (call === "download" ? busy() : undefined);
    await assert.rejects(bucket.get("a"), /B2 read of a failed: HTTP 503/);
    assert.equal(b2.calls.length, RETRY_WAITS_MS.length + 1);
    assert.equal(waits.length, RETRY_WAITS_MS.length);
    for (const [i, most] of RETRY_WAITS_MS.entries())
      assert.ok((waits[i] ?? 0) >= most / 2 && (waits[i] ?? 0) <= most);
    // A refusal is an answer: it is not asked for again.
    b2.calls.length = 0;
    b2.override = (call) => (call === "download" ? b2Error(403, "access_denied") : undefined);
    await assert.rejects(bucket.get("a"), /HTTP 403/);
    assert.equal(b2.calls.length, 1);
  });

  it("signs in again when a write's token expires", async () => {
    const b2 = new FakeB2();
    const bucket = b2Bucket(CONFIG, b2);
    await bucket.put("a", Uint8Array.of(1));
    let refused = false;
    b2.override = (call) => {
      if (call !== "upload" || refused) return undefined;
      refused = true;
      return b2Error(401, "expired_auth_token");
    };
    await bucket.put("b", Uint8Array.of(2));
    assert.equal(b2.signIns, 2);
    assert.equal(b2.files.has("b"), true);
  });

  it("classifies error replies that are not JSON by status", async () => {
    const b2 = new FakeB2();
    b2.override = (call) =>
      call === "b2_list_file_names" ? new Response("<html>", { status: 500 }) : undefined;
    const bucket = b2Bucket(CONFIG, b2, Date.now, async () => undefined);
    await assert.rejects(bucket.list("p/"));
    assert.equal(b2.calls.length, RETRY_WAITS_MS.length + 2);
  });

  it("refuses a range reply that is not the range asked for", async () => {
    const b2 = new FakeB2();
    const bucket = b2Bucket(CONFIG, b2);
    await bucket.put("f", Uint8Array.of(1, 2, 3, 4));
    const headers = { "x-bz-file-name": "f", "x-bz-file-id": "id", "x-bz-content-sha1": "none" };
    b2.override = (call) =>
      call === "download" ? new Response(Uint8Array.of(1, 2, 3, 4), { headers }) : undefined;
    await assert.rejects(bucket.get("f", { offset: 1, length: 2 }), /did not honour the range/);
    b2.override = (call) =>
      call === "download"
        ? new Response(Uint8Array.of(3), {
            status: 206,
            headers: { ...headers, "content-range": "bytes 2-2/4" },
          })
        : undefined;
    await assert.rejects(bucket.get("f", { offset: 1, length: 1 }), /did not honour the range/);
    // A server sending more than the range gets cut at the range's length.
    b2.override = (call) =>
      call === "download"
        ? new Response(Uint8Array.of(2, 3, 4), {
            status: 206,
            headers: { ...headers, "content-range": "bytes 1-1/4" },
          })
        : undefined;
    assert.deepEqual(await bucket.get("f", { offset: 1, length: 1 }), Uint8Array.of(2));
  });

  it("fails on errors and on oversized or malformed replies", async () => {
    const b2 = new FakeB2();
    const bucket = b2Bucket(CONFIG, b2);
    await bucket.put("f", Uint8Array.of(1));
    b2.override = (call) =>
      call === "b2_authorize_account" ? undefined : b2Error(403, "access_denied");
    await assert.rejects(bucket.get("f"));
    await assert.rejects(bucket.list("p/"));
    await assert.rejects(bucket.delete(["f"]));
    b2.override = (call) =>
      call === "download"
        ? new Response(new Uint8Array(MAX_OBJECT_BYTES + 1), {
            headers: { "x-bz-file-name": "f", "x-bz-file-id": "id", "x-bz-content-sha1": "none" },
          })
        : undefined;
    await assert.rejects(bucket.get("f"), /longer than/);
    b2.override = (call) =>
      call === "b2_list_file_names"
        ? Response.json({ files: [{ fileName: 7 }], nextFileName: null })
        : call === "b2_list_file_versions"
          ? Response.json({ files: [{ fileName: "f" }], nextFileName: null, nextFileId: null })
          : undefined;
    await assert.rejects(bucket.list("p/"), /listing of p\/ was malformed/);
    await assert.rejects(bucket.delete(["f"]), /version listing of f was malformed/);
    const fresh = b2Bucket(CONFIG, new FakeB2());
    const target = new FakeB2();
    target.override = (call) =>
      call === "b2_get_upload_url"
        ? Response.json({ uploadUrl: "https://evil.example/u", authorizationToken: "up" })
        : undefined;
    await assert.rejects(b2Bucket(CONFIG, target).put("g", Uint8Array.of(1)), /upload URL/);
    assert.equal(await fresh.get("none"), undefined);
  });
});

describe("bucketBlocks", () => {
  it("reads a block once, then from the cache, and fails on a missing file", async () => {
    const file = Uint8Array.from({ length: BLOCK + 10 }, (_, i) => i % 251);
    const reads: string[] = [];
    const inner = memoryBucket(new Map([["index/g/000.parquet", file]]));
    const bucket: CatalogBucket = {
      ...inner,
      get: (key, range) => {
        reads.push(`${key}@${range?.offset}`);
        return inner.get(key, range);
      },
    };
    const cached = new Map<string, Response>();
    const cache = {
      match: async (url: string) => cached.get(url)?.clone(),
      put: async (url: string, response: Response) => {
        cached.set(url, response);
      },
    } as unknown as Cache;
    const read = bucketBlocks(bucket, cache);
    assert.deepEqual(await read("index/g/000.parquet", 1, file.length, 1), file.slice(BLOCK));
    assert.deepEqual(await read("index/g/000.parquet", 1, file.length, 1), file.slice(BLOCK));
    assert.deepEqual(reads, [`index/g/000.parquet@${BLOCK}`]);
    // Blocks of one read are one read of the bucket, and one answer of the cache.
    for (let i = 0; i < 2; i++)
      assert.deepEqual(await read("index/g/000.parquet", 0, file.length, 2), file);
    assert.deepEqual(reads, [`index/g/000.parquet@${BLOCK}`, "index/g/000.parquet@undefined"]);
    await assert.rejects(read("index/g/001.parquet", 0, 5, 1), /missing catalog file/);
  });

  it("reads a small podcast record file whole and rejects incomplete cache and bucket reads", async () => {
    const path = "podcast-release/v2/test/podcasts/r-123.parquet";
    const file = new Uint8Array(30426).fill(13);
    const stored: Response[] = [];
    let next = file;
    const bucket: CatalogBucket = {
      ...memoryBucket(new Map()),
      async get(key, range) {
        assert.equal(key, path);
        assert.equal(range, undefined);
        return next;
      },
    };
    const cache = {
      match: async () => new Response(file.slice(0, 3)),
      put: async (_key: string, response: Response) => {
        stored.push(response);
      },
    } as unknown as Cache;
    const read = bucketBlocks(bucket, cache);
    assert.deepEqual(await read(path, 0, file.length, 1), file);
    assert.deepEqual(new Uint8Array(await stored[0]!.arrayBuffer()), file);
    for (next of [file.slice(1), new Uint8Array(file.length + 1)])
      await assert.rejects(read(path, 0, file.length, 1), /missing catalog file/);
    assert.equal(stored.length, 1);
  });

  it("shares one bucket read among reads of a block at once, and keeps it after the answer", async () => {
    const file = new Uint8Array(BLOCK).fill(7);
    const inner = memoryBucket(new Map([["index/g/000.parquet", file]]));
    let reads = 0;
    let fail = false;
    const bucket: CatalogBucket = {
      ...inner,
      get: (key, range) => {
        reads++;
        return fail ? Promise.reject(new Error("bucket down")) : inner.get(key, range);
      },
    };
    let stored: () => void = () => undefined;
    const cache = {
      match: async () => undefined,
      put: () =>
        new Promise<void>((resolve) => {
          stored = resolve;
        }),
    } as unknown as Cache;
    const deferred: Promise<unknown>[] = [];
    const read = bucketBlocks(bucket, cache, (work) => deferred.push(work));
    const all = await Promise.all([1, 2, 3].map(() => read("index/g/000.parquet", 0, BLOCK, 1)));
    for (const bytes of all) assert.deepEqual(bytes, file);
    assert.equal(reads, 1);
    // The answers above did not wait for the cache.
    assert.equal(deferred.length, 1);
    // A later read needs no second bucket read while the cache is written.
    assert.deepEqual(await read("index/g/000.parquet", 0, BLOCK, 1), file);
    assert.equal(reads, 1);
    stored();
    await deferred[0];
    // Nothing is held once a read is over, a failed one included.
    fail = true;
    await assert.rejects(read("index/g/000.parquet", 0, BLOCK, 1), /bucket down/);
    fail = false;
    assert.deepEqual(await read("index/g/000.parquet", 0, BLOCK, 1), file);
  });

  it("counts the reads of the cache and of the bucket", async () => {
    const held = new Map<string, Response>();
    const cache = {
      match: async (url: string) => held.get(url)?.clone(),
      put: async (url: string, response: Response) => void held.set(url, response),
    } as unknown as Cache;
    const times = new ReadTimes();
    const file = new Uint8Array(BLOCK + 1);
    const read = bucketBlocks(
      memoryBucket(new Map([["index/g/000.parquet", file]])),
      cache,
      undefined,
      times,
    );
    await read("index/g/000.parquet", 0, file.length, 1);
    await read("index/g/000.parquet", 1, file.length, 1);
    await read("index/g/000.parquet", 0, file.length, 1);
    assert.deepEqual([times.cache.count, times.bucket.count], [1, 2]);
    times.cache.ms = 3;
    times.bucket.ms = 0;
    times.slowest = 0;
    times.addBucketRead(40);
    times.addBucketRead(30);
    assert.equal(
      times.header(50),
      `total;dur=50, cache;dur=3;desc="1", bucket;dur=70;desc="4", slowest;dur=40, b2bytes;desc="${BLOCK + 1}"`,
    );
  });

  it("answers although the cache refuses the block", async () => {
    const file = Uint8Array.of(1, 2, 3);
    const cache = {
      match: async () => undefined,
      put: () => Promise.reject(new Error("full")),
    } as unknown as Cache;
    const deferred: Promise<unknown>[] = [];
    const read = bucketBlocks(
      memoryBucket(new Map([["index/g/000.parquet", file]])),
      cache,
      (work) => deferred.push(work),
    );
    assert.deepEqual(await read("index/g/000.parquet", 0, 3, 1), file);
    await Promise.all(deferred);
  });
});
