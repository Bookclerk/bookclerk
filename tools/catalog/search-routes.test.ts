// Every way into the search: the REST route, the MCP tool and our own
// Workers' entrypoint, over one published set.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { importSecret, signToken } from "./access.ts";
import { MCP_VERSION, META_CAPABILITIES, META_VERSION } from "./mcp-request.ts";
import { SEARCH_MANIFEST_KEY } from "./search-files.ts";
import { MAX_SEARCH } from "./search.ts";
import { bucketRanges } from "./storage.ts";
import { memoryBucket, memoryRanges } from "./test-support/memory-bucket.ts";
import { REVISION, searchSet, vectorOf } from "./test-support/search-set.ts";
import {
  handle,
  MCP_PATH,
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
