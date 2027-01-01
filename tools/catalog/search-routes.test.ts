// Every way into the search: the REST route, the MCP tool and our own
// Workers' entrypoint, over one published set.

import assert from "node:assert/strict";
import { describe, it, vi } from "vitest";

import { importSecret, signToken } from "./access.ts";
import { MCP_VERSION, META_CAPABILITIES, META_VERSION } from "./mcp-request.ts";
import { rowBytes, TermFile, writeSearchRow } from "./search-files.ts";
import { termHash } from "./search-terms.ts";
import { routingKey } from "./search-routing.ts";
import { EPISODE_SETS_KEY, episodeSetsBytes, setPiecePath, writeGone } from "./episode-sets.ts";
import { buildMoments } from "./moment-build.ts";
import { MOMENTS_KEY, momentPath } from "./moment-search.ts";
import { SEARCH_FILES, SEARCH_MANIFEST_KEY, searchFilePath } from "./search-files.ts";
import { FIELD_MAP, DISPLAY, ENTRY, fieldTerms } from "./field-search.ts";
import { REF_BYTES } from "./book-evidence.ts";
import { MAX_SEARCH } from "./search.ts";
import { bucketRanges } from "./storage.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { DIMS, keyOf, REVISION, searchSet, vectorOf } from "./test-support/search-set.ts";
import {
  EPISODE_SEARCH_PATH,
  FIELD_PATH,
  handle,
  MCP_PATH,
  MOMENT_SEARCH_PATH,
  PODCAST_SEARCH_PATH,
  SEARCH_PATH,
  searchForWorker,
  type Deps,
  type Env,
  type SearchWordsService,
} from "./worker.ts";

/** Token secret. */
const SECRET = "test-secret-that-is-long-enough-for-hmac";

/** The clock, moved on by an hour for each set so no manifest is still cached. */
let now = 1_796_000_000;

/** A published set: two works about loss, one of which says so. */
const { files } = searchSet([
  { n: 1, title: "Tide", authors: ["Ann Ito"], description: "Grief at sea", near: { 0: 1 } },
  { n: 2, title: "After", description: "A widow alone", near: { 0: 1 } },
  ...Array.from({ length: 60 }, (_, i) => ({
    n: 10 + i,
    title: `Volume ${i}`,
    description: "Forms",
    near: { [4 + (i % 9)]: 1 },
  })),
]);

/** A service that makes the vector for loss, whatever the words. */
const loss: SearchWordsService = {
  vector: async () => ({
    ok: true,
    model: "tiny",
    revision: REVISION,
    vector: vectorOf({ 0: 1 }),
  }),
};

/**
 * The bindings a search uses.
 *
 * @param words - The vector service, where one is bound.
 * @returns The bindings.
 */
function env(words?: SearchWordsService): Env {
  const limiter = { limit: async () => ({ success: true }) };
  return {
    B2_BUCKET: "bookclerk-catalog",
    B2_KEY_ID: "id",
    B2_APPLICATION_KEY: "key",
    TOKEN_SECRET: SECRET,
    LIMIT_BASIC: limiter,
    LIMIT_CONTRIBUTOR: limiter,
    LIMIT_STEWARD: limiter,
    ...(words === undefined ? {} : { SEARCH_WORDS: words }),
  };
}

/**
 * Dependencies over some objects, at an hour of their own.
 *
 * @param objects - The bucket's objects.
 * @returns The dependencies.
 */
function depsOver(objects: Map<string, Uint8Array>): Deps {
  now += 3600;
  const at = now;
  return {
    bucket: memoryBucket(objects),
    readBlock: () => Promise.reject(new Error("no blocks here")),
    readRange: memoryRanges(objects),
    now: () => at,
  };
}

/**
 * Posts to a route with a token.
 *
 * @param path - The route.
 * @param body - The JSON body.
 * @param bindings - The bindings.
 * @param deps - The dependencies.
 * @param headers - More headers.
 * @returns The response.
 */
async function post(
  path: string,
  body: unknown,
  bindings: Env,
  deps: Deps,
  headers: Record<string, string> = {},
): Promise<Response> {
  const token = await signToken(await importSecret(SECRET), {
    key: "plugin-1",
    tier: "basic",
    expires: deps.now() + 60,
  });
  const request = new Request(`https://api.bookclerk.app${path}`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${token}`,
      ...headers,
    },
    body: JSON.stringify(body),
  });
  return handle(request, bindings, deps);
}

/** What a search answers, as far as these tests look. */
interface Answer {
  /** The books. */
  readonly books: readonly { title: string }[];
  /** Whether meaning was compared. */
  readonly meaning: boolean;
}

/**
 * The titles found.
 *
 * @param answer - A search's answer.
 * @returns Them, best first.
 */
function titles(answer: Answer): string[] {
  return answer.books.map((b) => b.title);
}

describe("POST /catalog/v1/search", () => {
  it("answers works by words and meaning", async () => {
    const response = await post(SEARCH_PATH, { text: "grief" }, env(loss), depsOver(files));
    assert.equal(response.status, 200);
    const answer = (await response.json()) as Answer;
    assert.equal(answer.meaning, true);
    assert.deepEqual(titles(answer).slice(0, 2), ["Tide", "After"]);
  });

  it("rejects invalid fields, and never drops a condition when metadata is unavailable", async () => {
    for (const fields of [{ token: "x" }, {}, null, [], { language: 2 }]) {
      const result = await post(SEARCH_PATH, { text: "grief", fields }, env(loss), depsOver(files));
      assert.deepEqual([result.status, await result.json()], [400, { error: "invalid_filters" }]);
    }
    const unavailable = await post(
      SEARCH_PATH,
      { text: "grief", fields: { language: "English" } },
      env(loss),
      depsOver(files),
    );
    assert.equal(unavailable.status, 503);
    const excluded = await post(
      SEARCH_PATH,
      { text: "grief -author:Ito" },
      env(loss),
      depsOver(files),
    );
    assert.equal(excluded.status, 503);
    const named = await post(SEARCH_PATH, { text: "author:Ito" }, env(loss), depsOver(files));
    assert.deepEqual(titles((await named.json()) as Answer), ["Tide"]);
  });

  it("checks the same work metadata for semantic and lexical results without exposing evidence", async () => {
    const objects = new Map(files);
    const root = "fields/v1/work/ranked/";
    const id = "W00000000000000000000000001";
    const encode = (value: string) => new TextEncoder().encode(value);
    const sizes = new Uint8Array(FIELD_MAP);
    const view = new DataView(sizes.buffer);
    view.setUint32(FIELD_MAP - 4, 1);
    for (const term of [
      "identifier\0" + id.toLowerCase(),
      ...fieldTerms("media", "audio"),
      ...fieldTerms("media", "print"),
      ...fieldTerms("language", "eng"),
    ]) {
      const key = new Uint8Array(await crypto.subtle.digest("SHA-256", encode(term)));
      const index = new DataView(key.buffer).getUint16(0);
      view.setUint32(index * 12 + 4, ENTRY);
      view.setUint32(index * 12 + 8, ENTRY);
      const entry = new Uint8Array(ENTRY);
      entry.set(key.subarray(0, 16));
      new DataView(entry.buffer).setUint32(32, 4);
      const file = root + (index >>> 4).toString(16).padStart(3, "0") + ".idx";
      assert.ok(!objects.has(file));
      objects.set(file, entry);
    }
    objects.set(root + "sizes.bin", sizes);
    const evidence = encode(
      " " +
        JSON.stringify([
          id,
          false,
          [
            { title: ["Tide"], author: ["Ann Ito"] },
            { media: ["audio"], language: ["eng"] },
            { media: ["print"], language: ["fre"] },
          ],
        ]),
    );
    objects.set(root + "evidence-0.bin", evidence);
    const row = new Uint8Array(DISPLAY);
    row.set(encode(JSON.stringify([id, "Tide"])));
    const ref = new DataView(row.buffer, DISPLAY - REF_BYTES);
    ref.setUint8(0, 1);
    ref.setUint32(1, evidence.length - 1);
    ref.setUint32(9, 1);
    objects.set(root + "rows-0.bin", row);
    const bindings = { ...env(loss), FIELD_GENERATIONS: { work: "ranked" } };
    const request = (media: string) =>
      post(
        SEARCH_PATH,
        { text: "grief", fields: { language: "English", media } },
        bindings,
        depsOver(objects),
      );
    const audio = await request("audio");
    assert.equal(audio.status, 200);
    assert.equal(audio.headers.get("cache-control"), "no-store");
    const answer = (await audio.json()) as Answer;
    assert.deepEqual(titles(answer), ["Tide"]);
    assert.equal(answer.meaning, true);
    assert.deepEqual(Object.keys(answer.books[0]!).sort(), ["authors", "id", "score", "title"]);
    const print = await request("print");
    assert.deepEqual(titles((await print.json()) as Answer), []);
    const filter = (media: string) =>
      post(
        FIELD_PATH,
        { collection: "work", fields: { language: "English", media } },
        bindings,
        depsOver(objects),
      );
    for (const media of ["audio", "print"]) {
      const result = await filter(media);
      assert.equal(result.status, 200);
      const body = (await result.json()) as { results: unknown[] };
      assert.deepEqual(body.results, media === "audio" ? [{ id, title: "Tide" }] : []);
    }
    objects.delete(root + "evidence-0.bin");
    assert.equal((await request("audio")).status, 503);
    assert.equal((await filter("audio")).status, 503);
  });

  it("keeps the same response with whole cluster cache fills enabled", async () => {
    const run = async (settings: Env) =>
      (await post(SEARCH_PATH, { text: "grief" }, settings, depsOver(files))).json();
    const ordinary = await run(env(loss));
    assert.deepEqual(await run({ ...env(loss), ALIGN_BOOK_CLUSTERS: "on" }), ordinary);
  });

  it("answers text without spaces by meaning, however long", async () => {
    const text =
      "一位灯塔看守人在妻子去世之后独自面对大海与漫长的冬天并慢慢学会重新与村里的人们说话的故事";
    assert.ok(text.length > 40);
    const response = await post(SEARCH_PATH, { text }, env(loss), depsOver(files));
    assert.equal(response.status, 200);
    const answer = (await response.json()) as Answer;
    assert.equal(answer.meaning, true);
    assert.deepEqual(titles(answer).toSorted(), ["After", "Tide"]);
  });

  it("goes by words alone when the vector fails, is refused or takes too long", async () => {
    const deps = depsOver(files);
    const services: SearchWordsService[] = [
      { vector: () => Promise.reject(new Error("stopped")) },
      { vector: async () => ({ ok: false, reason: "not_loaded" }) },
      { vector: () => new Promise(() => {}) },
    ];
    for (const bound of [undefined, ...services]) {
      const response = await post(SEARCH_PATH, { text: "grief" }, env(bound), deps);
      const answer = (await response.json()) as Answer;
      assert.deepEqual([titles(answer), answer.meaning], [["Tide"], false]);
    }
  });

  it("refuses a bad body, a missing token and an unpublished or damaged set", async () => {
    const deps = depsOver(files);
    const bad = await post(SEARCH_PATH, { text: "..." }, env(), deps);
    assert.deepEqual([bad.status, await bad.json()], [400, { error: "text" }]);
    const bare = new Request(`https://api.bookclerk.app${SEARCH_PATH}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: '{"text":"grief"}',
    });
    assert.equal((await handle(bare, env(), deps)).status, 401);
    for (const manifest of [undefined, "{", '{"version":2}']) {
      const objects = new Map(files);
      objects.delete(SEARCH_MANIFEST_KEY);
      if (manifest !== undefined)
        objects.set(SEARCH_MANIFEST_KEY, new TextEncoder().encode(manifest));
      const response = await post(SEARCH_PATH, { text: "grief" }, env(), depsOver(objects));
      assert.equal(response.status, 503);
    }
  });
});

describe("search_books", () => {
  /**
   * Calls the tool.
   *
   * @param args - Its arguments.
   * @param deps - The dependencies.
   * @returns The tool's result.
   */
  async function call(
    args: Record<string, unknown>,
    deps: Deps,
  ): Promise<{ isError: boolean; structuredContent?: Answer; content: { text: string }[] }> {
    const body = {
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: {
        name: "search_books",
        arguments: args,
        _meta: { [META_VERSION]: MCP_VERSION, [META_CAPABILITIES]: {} },
      },
    };
    const response = await post(MCP_PATH, body, env(loss), deps, {
      "mcp-method": "tools/call",
      "mcp-name": "search_books",
      "mcp-protocol-version": MCP_VERSION,
    });
    assert.equal(response.status, 200);
    return ((await response.json()) as { result: never }).result;
  }

  it("answers the same works as the route", async () => {
    const got = await call({ text: "grief", limit: 1 }, depsOver(files));
    assert.equal(got.isError, false);
    assert.deepEqual(got.structuredContent && titles(got.structuredContent), ["Tide"]);
  });

  it("says what is wrong", async () => {
    const deps = depsOver(new Map());
    for (const [args, says] of [
      [{ text: "grief", limit: 0 }, /limit must be/],
      [{ text: "" }, /text must hold/],
      [{ text: "grief", kind: "title" }, /Only text and limit/],
      [{ text: "grief" }, /No search files/],
    ] as const) {
      const got = await call(args, deps);
      assert.equal(got.isError, true);
      assert.match(got.content[0]?.text ?? "", says);
    }
  });
});

describe("searchForWorker", () => {
  it("describes fiction only when a Worker requests recommendations", async () => {
    const vector = vi.fn(loss.vector);
    const bindings = env({ vector });
    const deps = depsOver(files);
    const text = "cult classic sci-fi";
    const recommended = await searchForWorker(text, 5, bindings, deps, { recommend: true });
    assert.ok(recommended.ok && recommended.value.meaning);
    await searchForWorker(text, 5, bindings, deps);
    await searchForWorker("Red Rising", 5, bindings, deps, { recommend: true });
    await searchForWorker("a spaceship lost on Mars", 5, bindings, deps, { recommend: true });
    const response = await post(SEARCH_PATH, { text }, bindings, deps);
    assert.equal(response.status, 200);
    assert.deepEqual(vector.mock.calls, [
      ["a cult classic science fiction novel exploring alien worlds and dystopian technology"],
      [text],
      ["Red Rising"],
      ["a spaceship lost on Mars"],
      [text],
    ]);
  });

  it("bends what it is given to a search it can answer", async () => {
    const deps = depsOver(files);
    const long = `grief ${"tide ".repeat(MAX_SEARCH)}`;
    for (const [text, limit, count] of [
      ["grief", 1, 1],
      ["grief", 0, 1],
      [long, 1000, 2],
      ["grief", Number.NaN, 2],
    ] as const) {
      const got = await searchForWorker(text, limit, env(loss), deps);
      assert.ok(got.ok);
      assert.ok(got.value.books.length >= count);
    }
    assert.deepEqual(await searchForWorker(" ? ", 5, env(), deps), {
      ok: false,
      reason: "invalid",
    });
  });

  it("answers not_loaded without a set", async () => {
    const got = await searchForWorker("grief", 5, env(), depsOver(new Map()));
    assert.deepEqual(got, { ok: false, reason: "not_loaded" });
  });
});

describe("bucketRanges", () => {
  it("reads a range once and refuses a short one", async () => {
    let reads = 0;
    const inner = memoryBucket(new Map([["search/x/works.bin", Uint8Array.of(1, 2, 3, 4)]]));
    const read = bucketRanges(
      {
        ...inner,
        get: (key, range) => {
          reads++;
          return inner.get(key, range);
        },
      },
      caches.default,
    );
    for (let i = 0; i < 2; i++)
      assert.deepEqual([...(await read("search/x/works.bin", 1, 2))], [2, 3]);
    assert.equal(reads, 1);
    await assert.rejects(read("search/x/works.bin", 3, 2), /missing catalog file/);
    await assert.rejects(read("search/x/none.bin", 0, 2), /missing catalog file/);
  });
});

describe("the podcast search routes", () => {
  it("searches released passages independently of episode words, and withdraws them immediately", async () => {
    const revision = "4".repeat(32);
    const words: SearchWordsService = {
      vector: async () => ({ ok: true, model: "tiny", revision, vector: vectorOf({ 0: 1 }) }),
    };
    const number = (7n << 64n) + 1n;
    const episode = keyOf(number);
    const other = keyOf(number + 1n);
    const own = searchSet([
      { n: number, title: "Tide", near: { 1: 1 } },
      { n: number + 1n, title: "Sky", near: { 1: 1 } },
    ]);
    const set = { name: "seed-00", about: 0, gone: 0, search: own.manifest };
    const sets = [set];
    const objects = new Map([[EPISODE_SETS_KEY, episodeSetsBytes({ sets, retired: [] })]]);
    const file = own.files.get(searchFilePath(own.manifest.generation, "works"));
    assert.ok(file);
    objects.set(setPiecePath(set, "works", 0), file);
    const deps = depsOver(objects);
    const ask = (bindings = env(words)) =>
      post(MOMENT_SEARCH_PATH, { text: "the printing press" }, bindings, deps);
    assert.equal((await ask()).status, 503);
    assert.equal(
      (
        await post(MOMENT_SEARCH_PATH, { text: "a" }, env(words), deps, {
          authorization: "invalid",
        })
      ).status,
      401,
    );
    assert.equal((await post(MOMENT_SEARCH_PATH, { text: "" }, env(words), deps)).status, 400);
    const grant = { set: set.name, generation: set.search.generation, row: 0, positions: true };
    const grants = new Map([
      [episode, grant],
      [other, { ...grant, row: 1, positions: false }],
    ]);
    const vector = (second: number) =>
      Int8Array.from({ length: DIMS }, (_, i) => (i === 0 ? 100 : i === 1 ? second : 0));
    const passages = [
      { key: episode, vector: vector(60), startMs: 200 },
      { key: episode, vector: vector(0), startMs: 25300 },
      { key: other, vector: vector(75), startMs: 45 },
    ];
    const build = { generation: "trial", revision, sets, grants, passages, read: deps.readRange };
    await assert.rejects(buildMoments({ ...build, passages: [] }), /unsupported/);
    await assert.rejects(buildMoments({ ...build, grants: new Map() }), /no release/);
    await assert.rejects(
      buildMoments({ ...build, grants: new Map([["wrong", grant]]) }),
      /invalid episode/,
    );
    await assert.rejects(
      buildMoments({ ...build, grants: new Map([[episode, { ...grant, generation: "old" }]]) }),
      /stale/,
    );
    await assert.rejects(
      buildMoments({
        ...build,
        passages: [...passages, { key: episode, vector: new Int8Array(DIMS) }],
      }),
      /bad passage vector/,
    );
    await assert.rejects(
      buildMoments({
        ...build,
        passages: [...passages, { key: episode, vector: vector(0), startMs: -1 }],
      }),
      /bad cue/,
    );
    await assert.rejects(
      buildMoments({
        ...build,
        grants: new Map([
          [episode, { ...grant, row: 1 }],
          [other, grant],
        ]),
      }),
      /different episode/,
    );
    const newer = { ...set, name: "2026-12", gone: 1 };
    objects.set(setPiecePath(newer, "gone", 0), new Uint8Array(0));
    await assert.rejects(buildMoments({ ...build, sets: [set, newer] }), /short episode/);
    objects.set(setPiecePath(newer, "gone", 0), new Uint8Array(16));
    await assert.rejects(
      buildMoments({ ...build, sets: [set, { ...newer, gone: 2 }] }),
      /unsorted episode/,
    );
    objects.set(setPiecePath(newer, "gone", 0), writeGone([episode.slice(0, 16)]));
    await assert.rejects(buildMoments({ ...build, sets: [set, newer] }), /no longer live/);
    const { manifest, centers, rows } = await buildMoments(build);
    objects.set(momentPath(manifest, "centers"), centers);
    objects.set(momentPath(manifest, "rows"), rows);
    objects.set(MOMENTS_KEY, new TextEncoder().encode(JSON.stringify(manifest)));
    const res = await ask();
    assert.equal(res.status, 200);
    assert.deepEqual(await res.json(), {
      meaning: true,
      moments: [
        { show: 7, id: episode.slice(16), score: 1, startMs: 25300 },
        { show: 7, id: other.slice(16), score: 0.8 },
      ],
    });
    assert.equal((await ask(env())).status, 503);
    assert.equal((await ask(env(loss))).status, 503);
    objects.delete(EPISODE_SETS_KEY);
    assert.equal((await ask()).status, 503);
    objects.set(EPISODE_SETS_KEY, episodeSetsBytes({ sets: [set, newer], retired: [] }));
    assert.equal((await ask()).status, 503);
    objects.set(EPISODE_SETS_KEY, episodeSetsBytes({ sets, retired: [] }));
    objects.delete(MOMENTS_KEY);
    assert.equal((await ask()).status, 503);
    objects.set(MOMENTS_KEY, new Uint8Array([1]));
    assert.equal((await ask()).status, 503);
  });

  /**
   * A set of one show's episodes, published as the only set.
   *
   * @param name - The set's name.
   * @returns The bucket's objects.
   */
  const published = (name = "2026-12"): Map<string, Uint8Array> => {
    const own = searchSet([
      { n: 1, title: "Tide", authors: ["1798000000", "Sea Talk"], near: { 0: 1 } },
      ...Array.from({ length: 60 }, (_, i) => ({
        n: 10 + i,
        title: `Part ${i}`,
        authors: ["-", "Sea Talk"],
        near: { [4 + (i % 9)]: 1 },
      })),
    ]);
    const set = { name, gone: 0, about: 0, search: own.manifest };
    const objects = new Map([[EPISODE_SETS_KEY, episodeSetsBytes({ sets: [set], retired: [] })]]);
    for (const file of SEARCH_FILES)
      objects.set(
        setPiecePath(set, file, 0),
        own.files.get(searchFilePath(own.manifest.generation, file)) ?? new Uint8Array(),
      );
    return objects;
  };

  it("answers episodes with their show, id and date", async () => {
    const deps = depsOver(published());
    const response = await post(EPISODE_SEARCH_PATH, { text: "tide", limit: 1 }, env(loss), deps);
    assert.equal(response.status, 200);
    const { episodes, meaning } = (await response.json()) as {
      episodes: Record<string, unknown>[];
      meaning: boolean;
    };
    assert.equal(meaning, true);
    const { score, ...episode } = episodes[0] ?? {};
    assert.ok(typeof score === "number" && score > 0.5);
    assert.deepEqual(
      [episode, episodes.length],
      [
        {
          show: 0,
          id: "1".padStart(16, "0"),
          title: "Tide",
          podcast: "Sea Talk",
          at: 1_798_000_000,
        },
        1,
      ],
    );
  });

  it("answers shows from their own set, and each route only its own kind", async () => {
    const deps = depsOver(published("shows"));
    const response = await post(PODCAST_SEARCH_PATH, { text: "tide", limit: 1 }, env(loss), deps);
    assert.equal(response.status, 200);
    const { podcasts } = (await response.json()) as { podcasts: Record<string, unknown>[] };
    const { score, ...show } = podcasts[0] ?? {};
    assert.ok(typeof score === "number" && score > 0.5);
    assert.deepEqual([show, podcasts.length], [{ show: 0, title: "Tide" }, 1]);
    assert.equal((await post(EPISODE_SEARCH_PATH, { text: "tide" }, env(), deps)).status, 503);
    const episodes = depsOver(published());
    assert.equal((await post(PODCAST_SEARCH_PATH, { text: "tide" }, env(), episodes)).status, 503);
  });

  it("refuses a bad request, and answers 503 while no set is live", async () => {
    const live = depsOver(published());
    assert.equal((await post(EPISODE_SEARCH_PATH, { text: "" }, env(), live)).status, 400);
    const none = [
      new Map<string, Uint8Array>(),
      new Map([[EPISODE_SETS_KEY, new TextEncoder().encode("{}")]]),
      new Map([[EPISODE_SETS_KEY, new TextEncoder().encode("{")]]),
      new Map([[EPISODE_SETS_KEY, episodeSetsBytes({ sets: [], retired: [] })]]),
    ];
    for (const objects of none)
      assert.equal(
        (await post(EPISODE_SEARCH_PATH, { text: "tide" }, env(), depsOver(objects))).status,
        503,
      );
  });
});

it("reads the snapshot map whole and only the requested slice of a title object", async () => {
  const root = "titles/v2/" + "a".repeat(64);
  const key = root + "/shards.bin";
  const object = "titles/objects/v2/" + "b".repeat(64) + ".bin";
  const inner = memoryBucket(
    new Map([
      [key, new Uint8Array([3, 4])],
      [object, new Uint8Array([1, 2, 3])],
    ]),
  );
  const operations: unknown[] = [];
  const read = bucketRanges(
    {
      ...inner,
      get: (name, range) => {
        operations.push([name, range]);
        return inner.get(name, range);
      },
    },
    caches.default,
  );
  assert.deepEqual([...(await read(key, 0, 2))], [3, 4]);
  assert.deepEqual([...(await read(object, 0, 2))], [1, 2]);
  assert.deepEqual(operations, [
    [key, undefined],
    [object, { offset: 0, length: 2 }],
  ]);
});

it("uses a whole B2 GET only for a complete search object", async () => {
  const operations: unknown[] = [];
  const key = "search/fixture/centers.bin";
  const inner = memoryBucket(new Map([[key, Uint8Array.of(11, 22, 33)]]));
  const read = bucketRanges(
    {
      ...inner,
      get: (path, range) => {
        operations.push(range);
        return inner.get(path, range);
      },
    },
    caches.default,
  );
  assert.deepEqual([...(await read(key, 0, 3, 3))], [11, 22, 33]);
  assert.deepEqual([...(await read(key, 0, 2, 3))], [11, 22]);
  await assert.rejects(read(key, 0, 4, 4), /missing catalog file/);
  assert.deepEqual(operations, [undefined, { offset: 0, length: 2 }, undefined]);
});

it("authorizes filters and serves JSON without returning any posting keys", async () => {
  const route = "https://api.bookclerk.app" + FIELD_PATH;
  const objects = new Map<string, Uint8Array>();
  const deps = depsOver(objects);
  const bindings = { ...env(), FIELD_GENERATIONS: { show: "test" } };
  const body = { collection: "show", fields: { author: "Anne" } };
  assert.equal(
    (
      await handle(
        new Request(route, { method: "POST", body: JSON.stringify(body) }),
        bindings,
        deps,
      )
    ).status,
    401,
  );
  assert.equal(
    (await post(FIELD_PATH, { ...body, fields: { token: "secret" } }, bindings, deps)).status,
    400,
  );
  assert.equal((await post(FIELD_PATH, body, env(), deps)).status, 503);
  const root = "fields/v1/show/test/";
  const key = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode("author\0anne")),
  );
  const index = new DataView(key.buffer).getUint16(0);
  const sizes = new Uint8Array(FIELD_MAP);
  const view = new DataView(sizes.buffer);
  view.setUint32(FIELD_MAP - 4, 1);
  view.setUint32(index * 12 + 4, ENTRY);
  view.setUint32(index * 12 + 8, ENTRY);
  objects.set(root + "sizes.bin", sizes);
  const entry = new Uint8Array(ENTRY);
  entry.set(key.subarray(0, 16));
  new DataView(entry.buffer).setUint32(32, 4);
  objects.set(root + (index >>> 4).toString(16).padStart(3, "0") + ".idx", entry);
  const row = new Uint8Array(DISPLAY);
  row.set(new TextEncoder().encode('["4","Ocean"]'));
  objects.set(root + "rows-0.bin", row);
  const response = await post(FIELD_PATH, body, bindings, deps);
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("cache-control"), "no-store");
  assert.deepEqual(await response.json(), {
    collection: "show",
    generation: "test",
    matchedFields: ["author"],
    next: null,
    results: [{ id: "4", title: "Ocean" }],
  });
  objects.delete(root + "rows-0.bin");
  assert.equal((await post(FIELD_PATH, body, bindings, deps)).status, 503);
});

it("pins the manifest, files and centers together for REST and Discord and never falls back on a bad pin", async () => {
  const bytes = files.get(SEARCH_MANIFEST_KEY)!;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(bytes)));
  const pin = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
  const root = "book-search/v1/" + pin + "/";
  const objects = new Map([...files].map(([path, value]) => [root + path, value]));
  const deps = depsOver(objects);
  const selected = { ...env(loss), BOOK_SEARCH: pin };
  assert.equal((await post(SEARCH_PATH, { text: "grief" }, selected, deps)).status, 200);
  assert.equal((await searchForWorker("grief", 5, selected, deps)).ok, true);
  assert.equal((await post(SEARCH_PATH, { text: "grief" }, env(loss), deps)).status, 503);
  for (const bad of ["../", "b".repeat(64)]) {
    objects.set("book-search/v1/" + bad + "/" + SEARCH_MANIFEST_KEY, bytes);
    assert.equal(
      (await post(SEARCH_PATH, { text: "grief" }, { ...selected, BOOK_SEARCH: bad }, deps)).status,
      503,
    );
  }
});

it("serves one routed selection for REST and the Discord binding and never revives removed books", async () => {
  const objects = new Map(files);
  const bytes = (text: string) => new TextEncoder().encode(text);
  const block = async (value: Uint8Array) => {
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new Uint8Array(value)));
    const id = Array.from(digest, (n) => n.toString(16).padStart(2, "0")).join("");
    objects.set(routingKey(id), value);
    return { id, bytes: value.length };
  };
  const row = new Uint8Array(rowBytes(16));
  writeSearchRow(
    { title: "Atlas", authors: ["Ana"], id: new Uint8Array(16), vector: new Int8Array(16) },
    row,
  );
  const terms = new TermFile();
  terms.add(termHash("=atlas"), { works: 1, offset: 0, length: 8 });
  const pages = terms.bytes();
  const term = new Uint8Array(pages.length + 8);
  term.set(pages);
  term.set([0, 0, 2, 0, 0, 0, 0, 255], pages.length);
  const base = {
    rows: [await block(row)],
    terms: [{ ...(await block(term)), pages: pages.length }],
    replaces: [],
    router: {
      // One coarse center and one leaf, each spanning [0, 1).
      root: await block(Uint8Array.from({ length: 48 }, (_, i) => Number(i === 4))),
      leaves: await block(Uint8Array.from({ length: 26 }, (_, i) => Number(i === 6))),
      works: 1,
      clusters: 1,
      sample: 1,
    },
  };
  const pin = async (layers: unknown[]) => {
    const data = await block(
      bytes(
        JSON.stringify({ version: 1, model: "tiny", revision: "1".repeat(32), dims: 16, layers }),
      ),
    );
    return { ...env(), SEARCH_ROUTING: data.id + "." + data.bytes };
  };
  const deps = depsOver(objects);
  const selected = await pin([base]);
  const rest = await post(SEARCH_PATH, { text: "Atlas" }, selected, deps);
  assert.equal(rest.status, 200);
  assert.equal(rest.headers.get("cache-control"), "no-store");
  const discord = await searchForWorker("Atlas", 10, selected, deps);
  assert.ok(discord.ok);
  assert.equal(discord.value.books[0]?.title, "Atlas");
  assert.deepEqual(await rest.json(), discord.value);
  // A new model isolate can take longer than a single-set query's allowance.
  // Warm the routing manifest above, then drive both sides of the deadline.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    for (const latency of [2499, 2501]) {
      const service: SearchWordsService = {
        async vector() {
          await new Promise<void>((resolve) => setTimeout(resolve, latency));
          return { ok: true, model: "tiny", revision: "1".repeat(32), vector: vectorOf({ 0: 1 }) };
        },
      };
      const search = searchForWorker("Atlas", 10, { ...selected, SEARCH_WORDS: service }, deps);
      await vi.advanceTimersByTimeAsync(2500);
      const answer = await search;
      assert.ok(answer.ok);
      assert.equal(answer.value.meaning, latency < 2500);
      assert.equal(answer.value.books[0]?.title, "Atlas");
      await vi.advanceTimersByTimeAsync(1);
    }
  } finally {
    vi.useRealTimers();
  }
  const deleted = await pin([
    base,
    { rows: [], terms: [], router: null, replaces: ["0".repeat(32)] },
  ]);
  assert.deepEqual(await searchForWorker("Atlas", 10, deleted, deps), {
    ok: true,
    value: { books: [], meaning: false },
  });
  assert.deepEqual(await searchForWorker("Atlas", 10, selected, deps), discord);
  const bad = { ...selected, SEARCH_ROUTING: "../../manifest.json" };
  assert.equal((await post(SEARCH_PATH, { text: "grief" }, bad, deps)).status, 503);
  assert.deepEqual(await searchForWorker("grief", 10, bad, deps), {
    ok: false,
    reason: "not_loaded",
  });
});
