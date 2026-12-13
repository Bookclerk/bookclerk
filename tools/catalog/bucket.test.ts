// The B2 bucket client against a fake S3 endpoint: signed requests, range
// reads, listing pages, deletes, the settings check, and the cached block
// reader over a bucket.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  b2Bucket,
  bucketConfig,
  MAX_OBJECT_BYTES,
  type BucketConfig,
  type CatalogBucket,
} from "./bucket.ts";
import { escapeXmlText } from "./s3-list.ts";
import { BLOCK, bucketBlocks } from "./storage.ts";
import { memoryBucket } from "./test-support/memory-bucket.ts";

/** Well-formed settings. */
const ENV = {
  B2_ENDPOINT: "https://s3.us-west-004.backblazeb2.com",
  B2_BUCKET: "bookclerk-catalog",
  B2_KEY_ID: "004key",
  B2_APPLICATION_KEY: "secret-key",
};

/** The checked settings. */
const CONFIG: BucketConfig = bucketConfig(ENV);

/** One request the fake saw. */
interface Seen {
  /** HTTP method. */
  readonly method: string;
  /** The URL. */
  readonly url: URL;
  /** The request headers. */
  readonly headers: Headers;
}

/**
 * A fake S3 endpoint over a map of objects.
 *
 * @param objects - The objects, by key.
 * @param override - Answers a request instead of the fake, when it returns one.
 * @returns The fetch double and the requests it saw.
 */
function fakeS3(
  objects: Map<string, Uint8Array>,
  override: (seen: Seen) => Response | undefined = () => undefined,
): { fetcher: typeof fetch; seen: Seen[] } {
  const seen: Seen[] = [];
  const fetcher = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = {
      method: init?.method ?? "GET",
      url: new URL(String(input)),
      headers: new Headers(init?.headers),
    };
    seen.push(request);
    const answer = override(request);
    if (answer !== undefined) return answer;
    assert.match(
      request.headers.get("authorization") ?? "",
      /^AWS4-HMAC-SHA256 Credential=004key\//,
    );
    const prefix = `/${CONFIG.bucket}/`;
    const key = decodeURIComponent(request.url.pathname.slice(prefix.length));
    if (request.method === "PUT") {
      objects.set(key, new Uint8Array(await new Response(init?.body).arrayBuffer()));
      return new Response(null, { status: 200 });
    }
    if (request.method === "DELETE") {
      const existed = objects.delete(key);
      return new Response(null, { status: existed ? 204 : 404 });
    }
    if (key === "") {
      const p = request.url.searchParams;
      const keys = [...objects.keys()].filter((k) => k.startsWith(p.get("prefix") ?? "")).sort();
      const start = Number(p.get("continuation-token") ?? "0");
      const page = keys.slice(start, start + 2);
      const more = start + 2 < keys.length;
      const xml =
        `<?xml version="1.0" encoding="UTF-8"?><ListBucketResult>` +
        page.map((k) => `<Contents><Key>${escapeXmlText(k)}</Key></Contents>`).join("") +
        `<IsTruncated>${more}</IsTruncated>` +
        (more ? `<NextContinuationToken>${start + 2}</NextContinuationToken>` : "") +
        `</ListBucketResult>`;
      return new Response(xml, { status: 200 });
    }
    const bytes = objects.get(key);
    if (bytes === undefined) return new Response("no such key", { status: 404 });
    const range = /^bytes=(\d+)-(\d+)$/.exec(request.headers.get("range") ?? "");
    if (range === null) return new Response(bytes, { status: 200 });
    const start = Number(range[1]);
    const end = Math.min(Number(range[2]), bytes.length - 1);
    return new Response(bytes.slice(start, end + 1), {
      status: 206,
      headers: { "content-range": `bytes ${start}-${end}/${bytes.length}` },
    });
  }) as typeof fetch;
  return { fetcher, seen };
}

describe("bucketConfig", () => {
  it("reads the host, region and keys", () => {
    assert.equal(CONFIG.host, "s3.us-west-004.backblazeb2.com");
    assert.equal(CONFIG.region, "us-west-004");
    assert.equal(CONFIG.bucket, "bookclerk-catalog");
    assert.equal(bucketConfig({ ...ENV, B2_ENDPOINT: `${ENV.B2_ENDPOINT}/` }).host, CONFIG.host);
  });

  it("names a bad setting without its value", () => {
    for (const [name, value] of [
      ["B2_ENDPOINT", "http://s3.us-west-004.backblazeb2.com"],
      ["B2_ENDPOINT", "https://example.com"],
      ["B2_BUCKET", "Bad_Bucket"],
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
  it("writes, reads whole objects and ranges, and answers undefined for a missing key", async () => {
    const objects = new Map<string, Uint8Array>();
    const { fetcher, seen } = fakeS3(objects);
    const bucket = b2Bucket(CONFIG, fetcher, () => Date.UTC(2026, 11, 13));
    await bucket.put("index/g/0 1.parquet", Uint8Array.of(1, 2, 3, 4, 5));
    assert.deepEqual(objects.get("index/g/0 1.parquet"), Uint8Array.of(1, 2, 3, 4, 5));
    // The key is percent-encoded in the path, slashes kept.
    assert.equal(seen[0]?.url.pathname, "/bookclerk-catalog/index/g/0%201.parquet");
    assert.equal(seen[0]?.headers.get("x-amz-date"), "20261213T000000Z");
    assert.deepEqual(await bucket.get("index/g/0 1.parquet"), Uint8Array.of(1, 2, 3, 4, 5));
    assert.deepEqual(
      await bucket.get("index/g/0 1.parquet", { offset: 1, length: 2 }),
      Uint8Array.of(2, 3),
    );
    assert.equal(await bucket.get("missing"), undefined);
    assert.equal(await bucket.get("missing", { offset: 0, length: 1 }), undefined);
  });

  it("lists in pages and deletes, ignoring missing keys", async () => {
    const objects = new Map<string, Uint8Array>();
    for (const key of ["p/a", "p/b", "p/c&d", "q/a"]) objects.set(key, Uint8Array.of(1));
    const bucket = b2Bucket(CONFIG, fakeS3(objects).fetcher);
    const first = await bucket.list("p/");
    assert.deepEqual(first, { keys: ["p/a", "p/b"], cursor: "2" });
    assert.deepEqual(await bucket.list("p/", first.cursor), { keys: ["p/c&d"] });
    await bucket.delete(["p/a", "p/c&d", "gone"]);
    assert.deepEqual([...objects.keys()], ["p/b", "q/a"]);
  });

  it("refuses a range reply that is not the range asked for", async () => {
    const objects = new Map([["f", Uint8Array.of(1, 2, 3, 4)]]);
    const whole = fakeS3(objects, (s) =>
      s.headers.has("range") ? new Response(objects.get("f"), { status: 200 }) : undefined,
    );
    await assert.rejects(
      b2Bucket(CONFIG, whole.fetcher).get("f", { offset: 1, length: 2 }),
      /did not honour the range/,
    );
    const shifted = fakeS3(
      objects,
      () =>
        new Response(Uint8Array.of(3), {
          status: 206,
          headers: { "content-range": "bytes 2-2/4" },
        }),
    );
    await assert.rejects(
      b2Bucket(CONFIG, shifted.fetcher).get("f", { offset: 1, length: 1 }),
      /did not honour the range/,
    );
    // A server sending more than the range gets cut at the range's length.
    const longer = fakeS3(
      objects,
      () =>
        new Response(Uint8Array.of(2, 3, 4), {
          status: 206,
          headers: { "content-range": "bytes 1-1/4" },
        }),
    );
    assert.deepEqual(
      await b2Bucket(CONFIG, longer.fetcher).get("f", { offset: 1, length: 1 }),
      Uint8Array.of(2),
    );
  });

  it("fails on error statuses without the reply body, and on oversized or malformed replies", async () => {
    const failing = fakeS3(new Map(), () => new Response("secret detail", { status: 403 }));
    const bucket = b2Bucket(CONFIG, failing.fetcher);
    await assert.rejects(
      bucket.get("f"),
      (e: Error) => /HTTP 403/.test(e.message) && !/secret/.test(e.message),
    );
    await assert.rejects(bucket.put("f", Uint8Array.of(1)), /write of f failed: HTTP 403/);
    await assert.rejects(bucket.list("p/"), /listing of p\/ failed/);
    await assert.rejects(bucket.delete(["f"]), /delete of f failed/);
    const huge = fakeS3(new Map(), () => new Response(new Uint8Array(MAX_OBJECT_BYTES + 1)));
    await assert.rejects(b2Bucket(CONFIG, huge.fetcher).get("f"), /longer than/);
    const garbled = fakeS3(new Map(), () => new Response("<nope", { status: 200 }));
    await assert.rejects(b2Bucket(CONFIG, garbled.fetcher).list("p/"), /malformed/);
    const empty = fakeS3(new Map(), () => new Response(null, { status: 200 }));
    assert.deepEqual(await b2Bucket(CONFIG, empty.fetcher).get("f"), new Uint8Array(0));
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
    assert.deepEqual(await read("index/g/000.parquet", 1, file.length), file.slice(BLOCK));
    assert.deepEqual(await read("index/g/000.parquet", 1, file.length), file.slice(BLOCK));
    assert.deepEqual(reads, [`index/g/000.parquet@${BLOCK}`]);
    await assert.rejects(read("index/g/001.parquet", 0, 5), /missing catalog file/);
  });
});
