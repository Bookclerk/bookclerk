// Worker routes: health, robots.txt, refusals, headers, and the batched
// lookup against an in-memory bucket.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { importSecret, signToken, type Tier } from "./access.ts";
import stage from "./title-stage.ts";
import { CONTEXT } from "./test-support/context.ts";
import { INDEX_SHARDS } from "./identifiers.ts";
import { keyPrefix, prefixShard, writeIndexFile, type IndexRow } from "./parquet-index.ts";
import { nameFiles, RECORD_LAYOUT, type NameFile } from "./name-files.ts";
import { nameFilePath } from "./name-import.ts";
import { buildNameRun, type NameEntry } from "./name-runs.ts";
import { NAME_KINDS } from "./names.ts";
import { formatId } from "./ids.ts";
import { LIBRIVOX_MANIFEST_KEY, librivoxFilePath } from "./librivox-records.ts";
import {
  keyBytes as keyBytesOf,
  LINK_NAME,
  RECORD_KINDS,
  recordKey,
  type RecordAnswer,
} from "./records.ts";
import {
  dequantize,
  parseVectorManifest,
  quantize,
  VECTOR_MANIFEST_KEY,
  vectorFilePath,
  writeVectorFile,
  type VectorRow,
} from "./vector-files.ts";
import {
  BLOCK,
  blockFile,
  FooterCache,
  indexPath,
  lookupRecords,
  MANIFEST_KEY,
  parseManifest,
  RECORD_GROUPS_PER_PREFIX,
} from "./storage.ts";
import { rng, seed } from "./test-support/fuzz.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import type { CatalogBucket } from "./bucket.ts";
import { factEntries, factFilePath, FACTS_MANIFEST_KEY } from "./wikidata-facts.ts";
import { indexKey } from "./identifiers.ts";
import type { WikidataEntity } from "./wikidata-dump.ts";
import worker, {
  FACTS_PATH,
  handle,
  LOOKUP_PATH,
  NAMES_PATH,
  readCapped,
  RECORDS_PATH,
  SESSION_PATH,
  MCP_PATH,
  VECTORS_PATH,
  type Deps,
  type Env,
} from "./worker.ts";

/** Signing secret used throughout. */
const SECRET = "s".repeat(40);

/** Fixed clock: 2026-12-09. */
const NOW = 1_796_800_000;

/**
 * Random 16 bytes from a PRNG.
 *
 * @param rand - PRNG.
 * @returns The bytes.
 */
function bytes16(rand: () => number): Uint8Array {
  return Uint8Array.from({ length: 16 }, () => Math.floor(rand() * 256));
}

/**
 * Bytes as lowercase hex.
 *
 * @param bytes - The bytes.
 * @returns The hex text.
 */
function hex(bytes: Uint8Array): string {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

// One index shard (0x123) with 3,000 rows, served from memory.
const rand = rng(7);
const rows: IndexRow[] = Array.from({ length: 3000 }, () => {
  const key = bytes16(rand);
  key[0] = 0x12;
  key[1] = (0x30 | ((key[1] ?? 0) & 0x0f)) & 0xff;
  return { key, scheme: 1, cid: bytes16(rand) };
});
const shard = 0x123;
const generation = "ol-2026-12-01";
const file = new Uint8Array(writeIndexFile(rows, 500));
const files = new Map<string, Uint8Array>([[indexPath(generation, shard), file]]);
const sizes = Array.from({ length: INDEX_SHARDS }, (_, i) => (i === shard ? file.length : 0));

// Autocomplete files: titles and people by spelling, over two small files.
const entries: NameEntry[] = [
  ...["hobbit", "hobbit and the lord", "holes", "home", "tolkien"].map((key, i) => ({
    key,
    name: "",
    kind: NAME_KINDS.title,
    cid: Uint8Array.from({ length: 16 }, () => i),
  })),
  { key: "jrr tolkien", name: "", kind: NAME_KINDS.person, cid: new Uint8Array(16).fill(9) },
  { key: "tolkien", name: "", kind: NAME_KINDS.person, cid: new Uint8Array(16).fill(8) },
];
const nameList = [...nameFiles(buildNameRun(entries), 3)].map(({ first, bytes }, i) => {
  const path = nameFilePath(generation, "names", 0, i);
  files.set(path, bytes);
  return { path, first, size: bytes.length };
});
// Record files: an edition and its work under one prefix, a person under
// another, and a work known only from its edition's link.
const edition = Uint8Array.of(0xab, 0xcd, 0xe1, ...new Array<number>(13).fill(1));
const work = Uint8Array.of(0xab, 0xcd, 0xe0, ...new Array<number>(13).fill(2));
const person = Uint8Array.of(0x12, 0x34, 0x50, ...new Array<number>(13).fill(3));
const orphanWork = Uint8Array.of(0x12, 0x34, 0x5f, ...new Array<number>(13).fill(4));
const recordEntries: NameEntry[] = [
  {
    key: recordKey(edition),
    name: JSON.stringify({ title: "The Hobbit", work: formatId({ kind: "work", bytes: work }) }),
    kind: RECORD_KINDS.edition,
    cid: edition,
  },
  { key: recordKey(work), name: '{"title":"The Hobbit"}', kind: RECORD_KINDS.work, cid: work },
  { key: recordKey(work), name: LINK_NAME, kind: RECORD_KINDS.editionOf, cid: edition },
  { key: recordKey(person), name: '{"name":"Tolkien"}', kind: RECORD_KINDS.person, cid: person },
  { key: recordKey(orphanWork), name: "", kind: RECORD_KINDS.editionOf, cid: edition },
  { key: recordKey(person).slice(0, 5) + "f".repeat(27), name: "{", kind: 1, cid: person },
];
const recordList = [...nameFiles(buildNameRun(recordEntries), 2)].map(({ first, bytes }, i) => {
  const path = nameFilePath(generation, "records", 0, i);
  files.set(path, bytes);
  return { path, first, size: bytes.length };
});
const manifestJson = {
  version: 1,
  generation,
  indexSizes: sizes,
  names: { names: nameList, sounds: [] },
  records: recordList,
};

// Vectors: two works under prefix "abcde" (one of them `work`) and one
// elsewhere, for model "test-model" of 16 dimensions.
const vectorWork = Uint8Array.of(0xab, 0xcd, 0xef, ...new Array<number>(13).fill(6));
const farWork = Uint8Array.of(0x00, 0x00, 0x10, ...new Array<number>(13).fill(7));
const vectorRows: VectorRow[] = [farWork, work, vectorWork]
  .map((bytes, i) => ({
    key: recordKey(bytes),
    ...quantize(Array.from({ length: 16 }, (_, d) => (d - 8) * (i + 1))),
  }))
  .sort((a, b) => (a.key < b.key ? -1 : 1));
const vectorPath = vectorFilePath("v1", "test-model", 0);
files.set(vectorPath, new Uint8Array(writeVectorFile(vectorRows, 16, 2)));
const vectorManifestJson = {
  version: 1,
  generation: "v1",
  models: {
    "test-model": {
      dims: 16,
      text_format: 4,
      revision: "00112233445566778899aabbccddeeff",
      files: [
        {
          path: vectorPath,
          first: vectorRows[0]?.key ?? "",
          size: files.get(vectorPath)?.length ?? 0,
        },
      ],
    },
  },
};

// Wikidata facts: one book filed under its ISBN and its Open Library work
// id, and one person under their Open Library author id.
const factBook: WikidataEntity = {
  qid: "Q74287",
  label: "The Hobbit",
  instanceOf: ["Q7725634"],
  identifiers: [
    { scheme: "isbn", value: "9780261102217" },
    { scheme: "olid", value: "OL27482W" },
  ],
  authors: ["Q892"],
  series: [],
  genres: [],
  awards: [],
  viaf: [],
  isni: [],
  pseudonyms: [],
};
const factPerson: WikidataEntity = {
  qid: "Q892",
  label: "J. R. R. Tolkien",
  instanceOf: ["Q5"],
  identifiers: [{ scheme: "olid", value: "OL26320A" }],
  authors: [],
  series: [],
  genres: [],
  awards: [],
  viaf: ["95218067"],
  isni: [],
  pseudonyms: [],
};
const factLinked = new Map([["Q892", factPerson]]);
const factRun = buildNameRun([
  ...(await factEntries(factBook, "book", factLinked)),
  ...(await factEntries(factPerson, "person", factLinked)),
]);
const factList = [...nameFiles(factRun, 2, undefined, RECORD_LAYOUT)].map(({ first, bytes }, i) => {
  const path = factFilePath("wd-2026-12", i);
  files.set(path, bytes);
  return { path, first, size: bytes.length };
});
const factManifestJson = { version: 1, generation: "wd-2026-12", files: factList };

/**
 * A bucket holding the three manifests.
 *
 * @param manifest - Manifest JSON, or null for none.
 * @param vectorManifest - Vector manifest JSON, or null for none.
 * @param factManifest - Facts manifest JSON, or null for none.
 * @returns The bucket.
 */
function manifests(
  manifest: unknown = manifestJson,
  vectorManifest: unknown = vectorManifestJson,
  factManifest: unknown = factManifestJson,
): CatalogBucket {
  const objects = new Map<string, Uint8Array>();
  const utf8 = new TextEncoder();
  for (const [key, value] of [
    [MANIFEST_KEY, manifest],
    [VECTOR_MANIFEST_KEY, vectorManifest],
    [FACTS_MANIFEST_KEY, factManifest],
  ] as const)
    if (value !== null) objects.set(key, utf8.encode(JSON.stringify(value)));
  return memoryBucket(objects);
}

/**
 * Bindings with a limiter that refuses one key; the bucket settings are
 * well formed but never used, since tests pass their own bucket.
 *
 * @returns The bindings.
 */
function env(): Env {
  const limiter = {
    limit: async ({ key }: { key: string }) => ({ success: key !== "over" }),
  };
  return {
    B2_BUCKET: "bookclerk-catalog",
    B2_KEY_ID: "key-id",
    B2_APPLICATION_KEY: "key",
    TOKEN_SECRET: SECRET,
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
  };
}

/** Block reads counted, so tests can see the cache path is used. */
let blocksRead = 0;

/** Test dependencies: blocks from memory, fixed clock. */
const deps: Deps = {
  bucket: manifests(),
  readRange: memoryRanges(files),
  readBlock: async (path, index, _size, count) => {
    blocksRead++;
    const bytes = files.get(path);
    if (bytes === undefined) throw new Error("missing");
    return bytes.subarray(index * BLOCK, (index + count) * BLOCK);
  },
  now: () => NOW,
};

/**
 * A signed bearer header.
 *
 * @param key - Key id.
 * @param tier - Tier.
 * @param expires - Expiry.
 * @returns The header value.
 */
async function bearer(
  key = "plugin-1",
  tier: Tier = "basic",
  expires = NOW + 3600,
): Promise<string> {
  return `Bearer ${await signToken(await importSecret(SECRET), { key, tier, expires })}`;
}

/**
 * A lookup request.
 *
 * @param body - JSON body.
 * @param authorization - Authorization header, if any.
 * @returns The request.
 */
function lookupRequest(body: unknown, authorization?: string): Request {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (authorization !== undefined) headers["authorization"] = authorization;
  return new Request(`https://api.bookclerk.app${LOOKUP_PATH}`, {
    method: "POST",
    headers,
    body: JSON.stringify(body),
  });
}

describe("worker", () => {
  it("answers health checks under the base path", async () => {
    const response = await handle(
      new Request("https://api.bookclerk.app/catalog/health"),
      env(),
      deps,
    );
    assert.equal(response.status, 200);
    assert.equal(await response.text(), "ok\n");
    assert.equal(response.headers.get("x-content-type-options"), "nosniff");
    assert.equal(response.headers.get("cache-control"), "no-store");
  });

  it("requires both the preview key and normal catalog authentication", async () => {
    const preview = {
      ...env(),
      STAGE_KEY: "a".repeat(64),
      STAGE_UNTIL: String(Date.now() + 60000),
    };
    const check = async (path: string, key: string, bindings = preview) => {
      const req = new Request("https://preview.invalid" + path, {
        method: "POST",
        headers: { "content-type": "application/json", "x-stage-key": key },
        body: "{}",
      });
      return (await stage.fetch(req, bindings, CONTEXT)).status;
    };
    assert.equal(await check(LOOKUP_PATH, "b".repeat(64)), 404);
    assert.equal(await check("/catalog/v1/claims", preview.STAGE_KEY), 404);
    assert.equal(
      await check(LOOKUP_PATH, preview.STAGE_KEY, { ...preview, STAGE_UNTIL: String(Date.now()) }),
      404,
    );
    assert.equal(await check(LOOKUP_PATH, preview.STAGE_KEY), 401);
  });

  it("builds the B2 bucket only for catalog routes and refuses bad settings", async () => {
    const post = new Request(`https://api.bookclerk.app${LOOKUP_PATH}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: "{}",
    });
    // The token check comes before any bucket read.
    assert.equal((await worker.fetch(post.clone(), env(), CONTEXT)).status, 401);
    await assert.rejects(
      worker.fetch(post, { ...env(), B2_BUCKET: "bad_bucket" }, CONTEXT),
      /B2_BUCKET/,
    );
    const health = new Request("https://api.bookclerk.app/catalog/health");
    assert.equal((await worker.fetch(health, { ...env(), B2_BUCKET: "" }, CONTEXT)).status, 200);
  });

  it("keeps crawlers out", async () => {
    const response = await worker.fetch(
      new Request("https://api.bookclerk.app/robots.txt"),
      env(),
      CONTEXT,
    );
    assert.equal(await response.text(), "User-agent: *\nDisallow: /\n");
  });

  it("refuses other paths and methods", async () => {
    assert.equal(
      (await handle(new Request("https://api.bookclerk.app/health"), env(), deps)).status,
      404,
    );
    const post = await handle(
      new Request("https://api.bookclerk.app/catalog/health", { method: "POST" }),
      env(),
      deps,
    );
    assert.equal(post.status, 405);
    assert.equal(post.headers.get("allow"), "GET, HEAD");
    const get = await handle(new Request(`https://api.bookclerk.app${LOOKUP_PATH}`), env(), deps);
    assert.equal(get.status, 405);
    assert.equal(get.headers.get("allow"), "POST");
  });

  it("answers a batch with every row under each prefix", async () => {
    const wanted = rows.slice(0, 5).map((r) => keyPrefix(r.key));
    const missing = 0xfffff; // an empty shard
    const response = await handle(
      lookupRequest(
        { prefixes: [...wanted, missing].map((p) => p.toString(16).padStart(5, "0")) },
        await bearer(),
      ),
      env(),
      deps,
    );
    assert.equal(response.status, 200);
    const body = (await response.json()) as {
      generation: string;
      rows: Record<string, [string, number, string][]>;
    };
    assert.equal(body.generation, generation);
    for (const prefix of wanted) {
      const expected = rows
        .filter((r) => keyPrefix(r.key) === prefix)
        .map((r) => hex(r.key))
        .sort();
      const got = (body.rows[prefix.toString(16).padStart(5, "0")] ?? []).map((r) => r[0]).sort();
      assert.deepEqual(got, expected);
      assert.equal(prefixShard(prefix), shard);
    }
    assert.deepEqual(body.rows["fffff"], []);
    assert.ok(blocksRead > 0);
  });

  it("refuses requests without a valid token, over the limit, or malformed", async () => {
    const body = { prefixes: ["12345"] };
    assert.equal((await handle(lookupRequest(body), env(), deps)).status, 401);
    assert.equal(
      (await handle(lookupRequest(body, await bearer("plugin-1", "basic", NOW)), env(), deps))
        .status,
      401,
    );
    assert.equal(
      (await handle(lookupRequest(body, await bearer("over", "steward")), env(), deps)).status,
      429,
    );
    const bad = await handle(lookupRequest({ prefixes: ["XYZ"] }, await bearer()), env(), deps);
    assert.equal(bad.status, 400);
    assert.deepEqual(await bad.json(), { error: "prefix" });
    const plain = new Request(`https://api.bookclerk.app${LOOKUP_PATH}`, {
      method: "POST",
      headers: { authorization: await bearer(), "content-type": "text/plain" },
      body: "{}",
    });
    assert.equal((await handle(plain, env(), deps)).status, 415);
    const large = new Request(`https://api.bookclerk.app${LOOKUP_PATH}`, {
      method: "POST",
      headers: {
        authorization: await bearer("plugin-2"),
        "content-type": "application/json",
        "content-length": "99999",
      },
      body: "{}",
    });
    assert.equal((await handle(large, env(), deps)).status, 413);
    // A streamed body without a Content-Length stops at the cap too.
    const chunk = new TextEncoder().encode(" ".repeat(1024));
    let sent = 0;
    const stream = new ReadableStream<Uint8Array>({
      pull(controller) {
        sent++;
        if (sent > 100) controller.close();
        else controller.enqueue(chunk);
      },
    });
    const streamed = new Request(`https://api.bookclerk.app${LOOKUP_PATH}`, {
      method: "POST",
      headers: { authorization: await bearer("plugin-3"), "content-type": "application/json" },
      body: stream,
      duplex: "half",
    } as RequestInit);
    assert.equal(streamed.headers.get("content-length"), null);
    assert.equal((await handle(streamed, env(), deps)).status, 413);
    assert.ok(sent < 100, `read ${sent} chunks`);
  });

  it("signs a plugin in and takes the token it gave", async () => {
    // The corpus seed was signed at this time.
    const at: Deps = { ...deps, now: () => 1_796_800_000 };
    const signIn = (body: string, type = "application/json"): Promise<Response> =>
      handle(
        new Request(`https://api.bookclerk.app${SESSION_PATH}`, {
          method: "POST",
          headers: { "content-type": type },
          body,
        }),
        env(),
        at,
      );
    const signed = seed("session_request", "signed.json");
    const answer = await signIn(signed);
    assert.equal(answer.status, 200);
    assert.equal(answer.headers.get("cache-control"), "no-store");
    const { token, tier, expires_in } = (await answer.json()) as Record<string, unknown>;
    assert.equal(tier, "basic");
    assert.equal(expires_in, 3600);
    const found = await handle(
      lookupRequest({ prefixes: ["12345"] }, `Bearer ${String(token)}`),
      env(),
      at,
    );
    assert.equal(found.status, 200);

    const refused = await signIn(seed("session_request", "wrong_signature.json"));
    assert.equal(refused.status, 403);
    assert.deepEqual(await refused.json(), { error: "signature" });
    const malformed = await signIn("{}");
    assert.equal(malformed.status, 400);
    assert.deepEqual(await malformed.json(), { error: "shape" });
    assert.equal((await signIn(signed, "text/plain")).status, 415);
    assert.equal((await signIn(signed + " ".repeat(2000))).status, 413);
  });

  it("reads an empty body as empty text", async () => {
    assert.equal(await readCapped(new Request("https://x/", { method: "POST" }), 10), "");
  });

  it("accepts the auth scheme in any case", async () => {
    const lower = (await bearer()).replace("Bearer ", "bearer ");
    const response = await handle(lookupRequest({ prefixes: ["00000"] }, lower), env(), deps);
    assert.equal(response.status, 200);
  });

  it("answers autocomplete by prefix, kind and limit", async () => {
    const ask = async (body: unknown): Promise<Response> =>
      handle(
        new Request(`https://api.bookclerk.app${NAMES_PATH}`, {
          method: "POST",
          headers: { authorization: await bearer("plugin-4"), "content-type": "application/json" },
          body: JSON.stringify(body),
        }),
        env(),
        deps,
      );
    const all = await ask({ prefix: "Ho" });
    assert.equal(all.status, 200);
    const got = (await all.json()) as { entries: [string, number, string][] };
    assert.deepEqual(
      got.entries.map((e) => e[0]),
      ["hobbit", "hobbit and the lord", "holes", "home"],
    );
    const people = (await (await ask({ prefix: "J.R.R. T", kind: "person" })).json()) as {
      entries: [string, number, string][];
    };
    assert.deepEqual(people.entries, [["jrr tolkien", NAME_KINDS.person, "09".repeat(16)]]);
    const titles = (await (await ask({ prefix: "tolkien", kind: "title" })).json()) as {
      entries: [string, number, string][];
    };
    assert.deepEqual(
      titles.entries.map((e) => e[1]),
      [NAME_KINDS.title],
    );
    const limited = (await (await ask({ prefix: "h", limit: 2 })).json()) as {
      entries: unknown[];
    };
    assert.equal(limited.entries.length, 2);
    const sounds = (await (await ask({ prefix: "hobbit", match: "sound" })).json()) as {
      entries: unknown[];
    };
    assert.deepEqual(sounds.entries, []);
    assert.equal((await ask({ prefix: "!!" })).status, 400);
    const get = await handle(new Request(`https://api.bookclerk.app${NAMES_PATH}`), env(), deps);
    assert.equal(get.status, 405);
  });

  it("answers MCP over stateless HTTP with plain JSON", async () => {
    const meta = {
      "io.modelcontextprotocol/protocolVersion": "2026-07-28",
      "io.modelcontextprotocol/clientCapabilities": {},
    };
    const post = async (
      body: Record<string, unknown>,
      extra: Record<string, string> = {},
    ): Promise<Response> => {
      const method = typeof body["method"] === "string" ? body["method"] : "";
      const params = (body["params"] ?? {}) as Record<string, unknown>;
      return handle(
        new Request(`https://api.bookclerk.app${MCP_PATH}`, {
          method: "POST",
          headers: {
            authorization: await bearer("plugin-7"),
            "content-type": "application/json",
            accept: "application/json, text/event-stream",
            "mcp-method": method,
            "mcp-protocol-version": "2026-07-28",
            ...(typeof params["name"] === "string" ? { "mcp-name": params["name"] } : {}),
            ...extra,
          },
          body: JSON.stringify(body),
        }),
        env(),
        deps,
      );
    };
    const list = await post({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/list",
      params: { _meta: meta },
    });
    assert.equal(list.status, 200);
    assert.equal(list.headers.get("mcp-session-id"), null);
    const listed = (await list.json()) as { id: number; result: { tools: { name: string }[] } };
    assert.equal(listed.id, 1);
    assert.equal(listed.result.tools.length, 5);
    const search = await post({
      jsonrpc: "2.0",
      id: "s",
      method: "tools/call",
      params: { name: "search_names", arguments: { text: "hob" }, _meta: meta },
    });
    const found = (await search.json()) as {
      result: { isError: boolean; structuredContent: { names: { name: string }[] } };
    };
    assert.equal(found.result.isError, false);
    assert.ok(found.result.structuredContent.names.length > 0);
    const notification = await post({
      jsonrpc: "2.0",
      method: "notifications/cancelled",
      params: {},
    });
    assert.equal(notification.status, 202);
    assert.equal(await notification.text(), "");
    const mismatch = await post(
      { jsonrpc: "2.0", id: 2, method: "tools/list", params: { _meta: meta } },
      { "mcp-method": "tools/call" },
    );
    assert.equal(mismatch.status, 400);
    assert.equal(((await mismatch.json()) as { error: { code: number } }).error.code, -32020);
    const unknown = await post({
      jsonrpc: "2.0",
      id: 3,
      method: "prompts/list",
      params: { _meta: meta },
    });
    assert.equal(unknown.status, 404);
    const browser = await post(
      { jsonrpc: "2.0", id: 4, method: "tools/list", params: { _meta: meta } },
      { origin: "https://evil.example" },
    );
    assert.equal(browser.status, 403);
    const get = await handle(new Request(`https://api.bookclerk.app${MCP_PATH}`), env(), deps);
    assert.equal(get.status, 405);
    const anonymous = await handle(
      new Request(`https://api.bookclerk.app${MCP_PATH}`, { method: "POST", body: "{}" }),
      env(),
      deps,
    );
    assert.equal(anonymous.status, 401);
  });

  it("answers vector reads by work id prefix", async () => {
    const ask = async (body: unknown, at = NOW, bucket = manifests()): Promise<Response> =>
      handle(
        new Request(`https://api.bookclerk.app${VECTORS_PATH}`, {
          method: "POST",
          headers: {
            authorization: await bearer("plugin-6", "basic", at + 3600),
            "content-type": "application/json",
          },
          body: JSON.stringify(body),
        }),
        env(),
        { ...deps, bucket, now: () => at },
      );
    const response = await ask({ model: "test-model", prefixes: ["abcde", "99999"] });
    assert.equal(response.status, 200);
    const got = (await response.json()) as {
      generation: string;
      model: string;
      dims: number;
      text_format: number | null;
      revision: string | null;
      vectors: Record<string, [string, string, number][]>;
      truncated: string[];
    };
    assert.equal(got.generation, "v1");
    assert.equal(got.dims, 16);
    assert.equal(got.text_format, 4);
    assert.equal(got.revision, "00112233445566778899aabbccddeeff");
    assert.deepEqual(got.truncated, []);
    assert.deepEqual(got.vectors["99999"], []);
    const found = got.vectors["abcde"] ?? [];
    assert.deepEqual(
      found.map(([id]) => id),
      [formatId({ kind: "work", bytes: work }), formatId({ kind: "work", bytes: vectorWork })],
    );
    for (const [id, bytes, scale] of found) {
      const row = vectorRows.find(
        (r) => formatId({ kind: "work", bytes: keyBytesOf(r.key) }) === id,
      );
      const vector = Int8Array.from(atob(bytes), (c) => (c.charCodeAt(0) << 24) >> 24);
      assert.deepEqual(dequantize({ vector, scale }), dequantize(row ?? { vector, scale: 0 }));
    }
    // A manifest that does not state them is served, and says so.
    const { dims, files: list } = vectorManifestJson.models["test-model"];
    const bare = { ...vectorManifestJson, models: { "test-model": { dims, files: list } } };
    const unstated = (await (
      await ask(
        { model: "test-model", prefixes: ["abcde"] },
        NOW + 5_000,
        manifests(manifestJson, bare),
      )
    ).json()) as { text_format: unknown; revision: unknown };
    assert.deepEqual([unstated.text_format, unstated.revision], [null, null]);
    assert.equal((await ask({ model: "nope", prefixes: ["abcde"] })).status, 404);
    assert.equal((await ask({ model: "constructor", prefixes: ["abcde"] })).status, 404);
    assert.equal((await ask({ model: "test-model", prefixes: [] })).status, 400);
    // A missing vector manifest is read again after the cache expires.
    const later = NOW + 10_000;
    assert.equal(
      (
        await ask(
          { model: "test-model", prefixes: ["abcde"] },
          later,
          manifests(manifestJson, null),
        )
      ).status,
      503,
    );
  });

  it("answers Wikidata facts by index key prefix", async () => {
    const ask = async (body: unknown, at = NOW, bucket = manifests()): Promise<Response> =>
      handle(
        new Request(`https://api.bookclerk.app${FACTS_PATH}`, {
          method: "POST",
          headers: {
            authorization: await bearer("plugin-8", "basic", at + 3600),
            "content-type": "application/json",
          },
          body: JSON.stringify(body),
        }),
        env(),
        { ...deps, bucket, now: () => at },
      );
    const isbn = hex(await indexKey({ scheme: "isbn", value: "9780261102217" }));
    const author = hex(await indexKey({ scheme: "olid", value: "OL26320A" }));
    const response = await ask({ prefixes: [isbn.slice(0, 5), author.slice(0, 5)] });
    assert.equal(response.status, 200);
    const got = (await response.json()) as {
      generation: string;
      facts: Record<string, { key: string; type: string; facts: Record<string, unknown> }[]>;
      truncated: string[];
    };
    assert.equal(got.generation, "wd-2026-12");
    assert.deepEqual(got.truncated, []);
    const book = got.facts[isbn.slice(0, 5)]?.find((f) => f.key === isbn);
    assert.equal(book?.type, "edition");
    assert.equal(book?.facts["qid"], "Q74287");
    assert.deepEqual(book?.facts["authors"], [{ qid: "Q892", label: "J. R. R. Tolkien" }]);
    const tolkien = got.facts[author.slice(0, 5)]?.find((f) => f.key === author);
    assert.equal(tolkien?.type, "person");
    assert.deepEqual(tolkien?.facts["viaf"], ["95218067"]);
    assert.equal((await ask({ prefixes: [] })).status, 400);
    // A missing facts manifest is read again after the cache expires.
    const later = NOW + 20_000;
    assert.equal(
      (await ask({ prefixes: ["00000"] }, later, manifests(manifestJson, vectorManifestJson, null)))
        .status,
      503,
    );
  });

  it("validates vector manifests", () => {
    assert.ok(parseVectorManifest(vectorManifestJson));
    const bad = (models: unknown) => parseVectorManifest({ version: 1, generation: "v1", models });
    assert.equal(bad({ "Bad Name": { dims: 16, files: [] } }), undefined);
    assert.equal(bad({ m: { dims: 8, files: [] } }), undefined);
    assert.equal(
      bad({
        m: { dims: 16, files: [{ path: "vectors/v2/m/000-000.parquet", first: "a", size: 1 }] },
      }),
      undefined,
    );
    assert.equal(
      bad({
        m: {
          dims: 16,
          files: [
            { path: "vectors/v1/m/000-000.parquet", first: "b", size: 1 },
            { path: "vectors/v1/m/000-001.parquet", first: "a", size: 1 },
          ],
        },
      }),
      undefined,
      "first keys must not fall",
    );
    assert.equal(
      bad({
        m: { dims: 16, files: [{ path: "vectors/v1/m/000-000.parquet", first: "a", size: 0 }] },
      }),
      undefined,
    );
    assert.equal(bad([]), undefined);
    assert.equal(parseVectorManifest({ version: 2, generation: "v1", models: {} }), undefined);
    assert.equal(parseVectorManifest(null), undefined);
  });

  it("reads a batch in a few waits, however many prefixes and sources it has", async () => {
    // Eight prefixes in each of three sources, every source one file.
    const local = new Map<string, Uint8Array>();
    const prefixes = Array.from({ length: 8 }, (_, i) => 0x10000 * (i + 1));
    const source = (name: string): NameFile[] => {
      const entries = prefixes.flatMap((prefix) =>
        Array.from({ length: RECORD_LAYOUT.rowGroup }, (_, i): NameEntry => {
          const cid = new Uint8Array(16);
          new DataView(cid.buffer).setUint32(0, prefix * 4096 + i);
          return {
            key: recordKey(cid),
            name: `{"name":"${name}"}`,
            kind: RECORD_KINDS.person,
            cid,
          };
        }),
      );
      return [...nameFiles(buildNameRun(entries), 60_000, undefined, RECORD_LAYOUT)].map(
        ({ first, bytes }, i) => {
          const path = nameFilePath(name, "records", 0, i);
          local.set(path, bytes);
          return { path, first, size: bytes.length };
        },
      );
    };
    const manifest = {
      generation: "g-a",
      indexSizes: [],
      names: { names: [], sounds: [] },
      records: source("g-a"),
    };
    // Every read under way ends at the same time: one wait.
    let waits = 0;
    let gate: Promise<void> | undefined;
    const read = async (
      path: string,
      index: number,
      _size: number,
      count: number,
    ): Promise<Uint8Array> => {
      gate ??= new Promise((resolve) =>
        setTimeout(() => {
          waits++;
          gate = undefined;
          resolve();
        }, 5),
      );
      await gate;
      return (local.get(path) ?? new Uint8Array()).subarray(index * BLOCK, (index + count) * BLOCK);
    };
    const layers = [source("g-b"), source("g-c")];
    const footers = new FooterCache();
    const got = await lookupRecords(prefixes, manifest, read, footers, layers);
    assert.deepEqual([...got.keys()], prefixes);
    for (const found of got.values()) assert.equal(found.records.length, RECORD_LAYOUT.rowGroup);
    // The footers, then the rows. One after another it was 27 waits.
    assert.ok(waits <= 4, `${waits} waits`);
  });

  it("parses a footer once for the reads of one request, and once more for another's", async () => {
    const bytes = new Uint8Array(
      writeIndexFile([{ key: new Uint8Array(16).fill(1), scheme: 1, cid: new Uint8Array(16) }], 1),
    );
    const footers = new FooterCache();
    const request = (): (() => Promise<unknown>) => {
      const read = async (
        _: string,
        index: number,
        _size: number,
        count: number,
      ): Promise<Uint8Array> => bytes.subarray(index * BLOCK, (index + count) * BLOCK);
      return () => footers.get("a", blockFile("a", bytes.length, read));
    };
    const [one, other] = [request(), request()];
    const [first, second, third] = await Promise.all([one(), one(), other()]);
    assert.equal(first, second);
    assert.notEqual(first, third);
  });

  it("keeps the footers used last, within the capacity", async () => {
    const bytes = writeIndexFile(
      [1, 2, 3, 4].map((n) => ({
        key: new Uint8Array(16).fill(n),
        scheme: 1,
        cid: new Uint8Array(16),
      })),
      1,
    );
    let reads = 0;
    const file = {
      byteLength: bytes.byteLength,
      slice: (start: number, end?: number) => {
        reads++;
        return bytes.slice(start, end);
      },
    };
    // Four row groups of three columns: two footers fit.
    const footers = new FooterCache(24);
    const readsFor = async (path: string): Promise<number> => {
      const before = reads;
      await footers.get(path, file);
      return reads - before;
    };
    assert.ok((await readsFor("a")) > 0);
    assert.ok((await readsFor("b")) > 0);
    assert.equal(await readsFor("a"), 0);
    assert.ok((await readsFor("c")) > 0);
    assert.equal(await readsFor("a"), 0, "used after b");
    assert.ok((await readsFor("b")) > 0, "went first");
  });

  it("gives each prefix its own read budget and flags a cut-short read", async () => {
    // Prefix "aaaaa" holds more rows than its budget reads; "bbbbb" one.
    const dense = Array.from({ length: RECORD_LAYOUT.rowGroup * 3 }, (_, i): NameEntry => {
      const cid = Uint8Array.of(
        0xaa,
        0xaa,
        0xa0,
        i >> 8,
        i & 0xff,
        ...new Array<number>(11).fill(0),
      );
      return { key: recordKey(cid), name: '{"name":"x"}', kind: RECORD_KINDS.person, cid };
    });
    const lone = Uint8Array.of(0xbb, 0xbb, 0xb0, ...new Array<number>(13).fill(5));
    const entries = [
      ...dense,
      { key: recordKey(lone), name: '{"name":"y"}', kind: RECORD_KINDS.person, cid: lone },
    ];
    const local = new Map<string, Uint8Array>();
    const list = [...nameFiles(buildNameRun(entries), 10_000, undefined, RECORD_LAYOUT)].map(
      ({ first, bytes }, i) => {
        const path = nameFilePath("g-budget", "records", 0, i);
        local.set(path, bytes);
        return { path, first, size: bytes.length };
      },
    );
    const manifest = {
      generation: "g-budget",
      indexSizes: [],
      names: { names: [], sounds: [] },
      records: list,
    };
    const read = async (
      path: string,
      index: number,
      _size: number,
      count: number,
    ): Promise<Uint8Array> =>
      (local.get(path) ?? new Uint8Array()).subarray(index * BLOCK, (index + count) * BLOCK);
    const got = await lookupRecords([0xaaaaa, 0xbbbbb], manifest, read, new FooterCache());
    const denseAnswer = got.get(0xaaaaa);
    assert.equal(denseAnswer?.records.length, RECORD_LAYOUT.rowGroup * RECORD_GROUPS_PER_PREFIX);
    assert.equal(denseAnswer?.truncated, true);
    assert.equal(
      got.get(0xbbbbb)?.records.length,
      1,
      "the dense prefix spends only its own budget",
    );
    assert.equal(got.get(0xbbbbb)?.truncated, false);

    // The same files as changes over a base: a record they were not read as
    // far as may be out of date, so the base's is left out.
    const old = (fourth: number, fifth: number): NameEntry => {
      const cid = Uint8Array.of(0xaa, 0xaa, 0xa0, fourth, fifth, ...new Array<number>(11).fill(0));
      return { key: recordKey(cid), name: '{"name":"old"}', kind: RECORD_KINDS.person, cid };
    };
    const [baseFile] = nameFiles(
      buildNameRun([old(0, 0), old(0xff, 0)]),
      10_000,
      undefined,
      RECORD_LAYOUT,
    );
    assert.ok(baseFile !== undefined);
    const path = nameFilePath("g-old", "records", 0, 0);
    local.set(path, baseFile.bytes);
    const over = {
      ...manifest,
      generation: "g-old",
      records: [{ path, first: baseFile.first, size: baseFile.bytes.length }],
      changes: manifest,
    };
    const joined = (await lookupRecords([0xaaaaa], over, read, new FooterCache())).get(0xaaaaa);
    assert.equal(joined?.truncated, true);
    assert.equal(joined?.records.length, RECORD_LAYOUT.rowGroup * RECORD_GROUPS_PER_PREFIX);
    assert.ok(!JSON.stringify(joined?.records).includes("old"));
  });

  it("answers record reads by id prefix", async () => {
    const ask = async (body: unknown): Promise<Response> =>
      handle(
        new Request(`https://api.bookclerk.app${RECORDS_PATH}`, {
          method: "POST",
          headers: { authorization: await bearer("plugin-5"), "content-type": "application/json" },
          body: JSON.stringify(body),
        }),
        env(),
        deps,
      );
    const response = await ask({ prefixes: ["abcde", "12345", "00000"] });
    assert.equal(response.status, 200);
    const got = (await response.json()) as {
      generation: string;
      records: Record<string, { id: string; type: string; data?: unknown; editions?: string[] }[]>;
      truncated: string[];
    };
    assert.equal(got.generation, generation);
    const editionId = formatId({ kind: "edition", bytes: edition });
    assert.deepEqual(got.records["abcde"], [
      {
        id: formatId({ kind: "work", bytes: work }),
        type: "work",
        data: { title: "The Hobbit" },
        editions: [editionId],
      },
      {
        id: editionId,
        type: "edition",
        data: { title: "The Hobbit", work: formatId({ kind: "work", bytes: work }) },
      },
    ]);
    assert.deepEqual(got.records["12345"], [
      {
        id: formatId({ kind: "person", bytes: person }),
        type: "person",
        data: { name: "Tolkien" },
      },
      { id: formatId({ kind: "work", bytes: orphanWork }), type: "work", editions: [editionId] },
    ]);
    assert.deepEqual(got.records["00000"], []);
    assert.deepEqual(got.truncated, []);
    assert.equal((await ask({ prefixes: ["xyz"] })).status, 400);
    const get = await handle(new Request(`https://api.bookclerk.app${RECORDS_PATH}`), env(), deps);
    assert.equal(get.status, 405);
  });

  it("validates the manifest's record files", () => {
    const with_ = (records: unknown): unknown => ({ ...manifestJson, records });
    assert.deepEqual(parseManifest(with_(undefined))?.records, []);
    const good = { path: `records/${generation}/000-000.parquet`, first: "00", size: 1 };
    assert.ok(parseManifest(with_([good])));
    for (const bad of [
      3,
      [{ ...good, path: `names/${generation}/names/000-000.parquet` }],
      [{ ...good, path: `records/other/000-000.parquet` }],
      [{ ...good, path: `records/${generation}/x.parquet` }],
    ])
      assert.equal(parseManifest(with_(bad)), undefined, JSON.stringify(bad));
  });

  it("validates the manifest's name files", () => {
    const with_ = (names: unknown): unknown => ({ ...manifestJson, names });
    assert.ok(parseManifest(with_(undefined)));
    assert.deepEqual(parseManifest(with_(undefined))?.names, { names: [], sounds: [] });
    const good = { path: `names/${generation}/names/000-000.parquet`, first: "a", size: 1 };
    assert.ok(parseManifest(with_({ names: [good] })));
    for (const bad of [
      3,
      null,
      [],
      { names: 3 },
      { names: [null] },
      { names: [{ ...good, path: `names/other/names/000-000.parquet` }] },
      { sounds: [good] },
      { names: [{ ...good, path: `names/${generation}/names/../x.parquet` }] },
      { names: [{ ...good, first: 3 }] },
      { names: [{ ...good, size: 0 }] },
      { names: [{ ...good, first: "b" }, good] },
    ])
      assert.equal(parseManifest(with_(bad)), undefined, JSON.stringify(bad));
  });

  it("joins LibriVox's recordings onto the records and names their generation", async () => {
    // Later than every other test: a manifest is cached until it expires.
    const at = NOW + 60_000;
    const recording = Uint8Array.of(0xab, 0xcd, 0xe2, ...new Array<number>(13).fill(5));
    const path = librivoxFilePath("lv-1", 0);
    const [file] = [
      ...nameFiles(
        buildNameRun([
          {
            key: recordKey(work),
            name: '{"audio":[["librivox","47"]]}',
            kind: RECORD_KINDS.librivoxEditionOf,
            cid: recording,
          },
          {
            key: recordKey(recording),
            name: '{"title":"The Hobbit"}',
            kind: RECORD_KINDS.librivoxEdition,
            cid: recording,
          },
        ]),
        undefined,
        undefined,
        RECORD_LAYOUT,
      ),
    ];
    assert.ok(file !== undefined);
    files.set(path, file.bytes);
    const utf8 = new TextEncoder();
    const bucket = (librivox: unknown): CatalogBucket =>
      memoryBucket(
        new Map([
          [MANIFEST_KEY, utf8.encode(JSON.stringify(manifestJson))],
          [LIBRIVOX_MANIFEST_KEY, utf8.encode(JSON.stringify(librivox))],
        ]),
      );
    const ask = async (librivox: unknown, now: number): Promise<Record<string, unknown>> => {
      const response = await handle(
        new Request(`https://api.bookclerk.app${RECORDS_PATH}`, {
          method: "POST",
          headers: {
            authorization: await bearer("plugin-9", "basic", now + 3600),
            "content-type": "application/json",
          },
          body: JSON.stringify({ prefixes: ["abcde"] }),
        }),
        env(),
        { ...deps, bucket: bucket(librivox), now: () => now },
      );
      assert.equal(response.status, 200);
      return (await response.json()) as Record<string, unknown>;
    };
    const records = [{ path, first: file.first, size: file.bytes.length }];
    const got = await ask({ version: 1, generation: "lv-1", records }, at);
    assert.deepEqual(got["sources"], { librivox: "lv-1" });
    const answers = (got["records"] as Record<string, RecordAnswer[]>)["abcde"] ?? [];
    const recordingId = formatId({ kind: "edition", bytes: recording });
    assert.deepEqual(answers.find((a) => a.type === "work")?.editions?.sort(), [
      formatId({ kind: "edition", bytes: edition }),
      recordingId,
    ]);
    assert.equal(answers.find((a) => a.id === recordingId)?.source, "librivox");
    // A malformed manifest leaves the other sources' records as they were.
    const without = await ask({ version: 9 }, at + 60_000);
    assert.equal(without["sources"], undefined);
    assert.equal((without["records"] as Record<string, unknown[]>)["abcde"]?.length, 2);
  });
});
