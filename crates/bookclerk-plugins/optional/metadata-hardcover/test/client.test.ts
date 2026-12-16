/**
 * Unit tests for the Hardcover client against a scripted `fetch`.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  MAX_BODY_BYTES,
  editions,
  lookup,
  post,
  readCapped,
  search,
  type ClientOptions,
  type Fetch,
} from "../src/client.ts";
import { GRAPHQL_URL, ProviderFailure } from "../src/hardcover.ts";

/** The credential a provider without a lookup account receives. */
const NO_ACCOUNT = { accountId: "", credentials: new Uint8Array(), refreshKeptElsewhere: false };

/** One request the scripted `fetch` saw. */
interface Seen {
  /** Requested URL. */
  url: string;
  /** Request method. */
  method: string | undefined;
  /** Request headers. */
  headers: Headers;
  /** Parsed request body. */
  body: unknown;
  /** Abort signal the request was sent with. */
  signal: AbortSignal | null | undefined;
}

/**
 * Client options whose `fetch` answers with `reply` and records each call.
 *
 * @param reply - Builds the response, or throws to simulate a network error.
 * @param accessToken - The linked account's access token.
 * @returns The options and the list of requests seen.
 */
function scripted(
  reply: () => Response,
  accessToken: string | undefined = "test-token-123",
): { options: ClientOptions; seen: Seen[] } {
  const seen: Seen[] = [];
  const fetch: Fetch = (url, init) => {
    seen.push({
      url,
      method: init.method,
      headers: new Headers(init.headers),
      body: JSON.parse(String(init.body)) as unknown,
      signal: init.signal,
    });
    return Promise.resolve().then(reply);
  };
  return { options: { fetch, version: "0.1.0", accessToken }, seen };
}

/**
 * A JSON response with the given body.
 *
 * @param name - Fixture file name under `test/fixtures/`.
 * @returns A builder for the response.
 */
function fixtureReply(name: string): () => Response {
  const body = readFileSync(new URL(`fixtures/${name}`, import.meta.url), "utf8");
  return () => new Response(body, { headers: { "content-type": "application/json" } });
}

/**
 * Asserts that `promise` rejects with a `ProviderFailure` of `code`.
 *
 * @param promise - The call under test.
 * @param code - Expected failure code.
 * @param message - Pattern the message must match.
 * @returns The failure, for further checks.
 */
async function rejectsWith(
  promise: Promise<unknown>,
  code: string,
  message: RegExp,
): Promise<ProviderFailure> {
  let caught: ProviderFailure | undefined;
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof ProviderFailure);
    assert.equal(err.code, code);
    assert.match(err.message, message);
    caught = err;
    return true;
  });
  assert.ok(caught);
  return caught;
}

test("lookup posts one authenticated GraphQL request", async () => {
  const { options, seen } = scripted(fixtureReply("lookup.json"));
  const records = await lookup(options, {
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "isbn", value: "9780593135204" }],
  });
  assert.equal(records.length, 2);
  assert.equal(seen.length, 1);
  const [request] = seen;
  assert.equal(request?.url, GRAPHQL_URL);
  assert.equal(request?.method, "POST");
  assert.equal(request?.headers.get("authorization"), "Bearer test-token-123");
  assert.equal(request?.headers.get("content-type"), "application/json");
  assert.match(request?.headers.get("user-agent") ?? "", /^Bookclerk-Hardcover\/0\.1\.0 /);
  assert.ok(request?.signal);
  assert.match(String((request?.body as { query: string }).query), /BookclerkLookup/);
});

test("lookup without a served identifier makes no request", async () => {
  const { options, seen } = scripted(fixtureReply("lookup.json"));
  const records = await lookup(options, {
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "openLibraryWork", value: "OL1W" }],
  });
  assert.deepEqual(records, []);
  assert.equal(seen.length, 0);
});

test("search and editions each make one request", async () => {
  const s = scripted(fixtureReply("search.json"));
  const hits = await search(s.options, { credential: NO_ACCOUNT, title: "Project Hail Mary" });
  assert.equal(hits.length, 2);
  assert.equal(s.seen.length, 1);

  const e = scripted(fixtureReply("placement.json"));
  const placed = await editions(e.options, {
    credential: NO_ACCOUNT,
    identifiers: [{ scheme: "isbn", value: "9780593135204" }],
    mediaKinds: ["audio"],
  });
  assert.equal(placed.groups.length, 1);
  assert.equal(e.seen.length, 1);

  const none = scripted(fixtureReply("placement.json"));
  assert.deepEqual(
    await editions(none.options, {
      credential: NO_ACCOUNT,
      identifiers: [{ scheme: "openLibraryWork", value: "OL1W" }],
      mediaKinds: [],
    }),
    { groups: [] },
  );
  assert.equal(none.seen.length, 0);
});

test("a missing linked account fails before any request", async () => {
  const { options, seen } = scripted(fixtureReply("lookup.json"), "");
  await rejectsWith(
    lookup(options, {
      credential: NO_ACCOUNT,
      identifiers: [{ scheme: "isbn", value: "9780593135204" }],
    }),
    "unauthorized",
    /linked account/,
  );
  assert.equal(seen.length, 0);
});

test("HTTP failures map to provider failures", async () => {
  const request = { query: "{ x }", variables: {} };
  for (const status of [401, 403]) {
    const { options } = scripted(() => new Response("no", { status }));
    await rejectsWith(post(options, request), "unauthorized", new RegExp(`HTTP ${status}`));
  }
  const limited = scripted(
    () => new Response("slow down", { status: 429, headers: { "retry-after": "12" } }),
  );
  const failure = await rejectsWith(post(limited.options, request), "rate_limited", /429/);
  assert.equal(failure.retryAfterMs, 12_000);
  const broken = scripted(() => new Response("oops", { status: 502 }));
  await rejectsWith(post(broken.options, request), "unavailable", /HTTP 502/);
  const offline = scripted(() => {
    throw new TypeError("network down");
  });
  await rejectsWith(post(offline.options, request), "unavailable", /network down/);
  const thrown = scripted(() => {
    throw "plain";
  });
  await rejectsWith(post(thrown.options, request), "unavailable", /plain/);
});

test("bodies that are too large or not JSON are refused", async () => {
  const request = { query: "{ x }", variables: {} };
  const declared = scripted(
    () => new Response("{}", { headers: { "content-length": String(MAX_BODY_BYTES + 1) } }),
  );
  await rejectsWith(post(declared.options, request), "unavailable", /too large/);
  const streamed = scripted(() => new Response(new Uint8Array(MAX_BODY_BYTES + 1)));
  await rejectsWith(post(streamed.options, request), "unavailable", /too large/);
  const garbage = scripted(() => new Response("<html>"));
  await rejectsWith(post(garbage.options, request), "unavailable", /not JSON/);
  const failing = scripted(
    () =>
      new Response(
        new ReadableStream({
          pull(controller) {
            controller.error(new Error("reset"));
          },
        }),
      ),
  );
  await rejectsWith(post(failing.options, request), "unavailable", /reset/);
  const failingPlain = scripted(
    () =>
      new Response(
        new ReadableStream({
          pull(controller) {
            controller.error("plain reset");
          },
        }),
      ),
  );
  await rejectsWith(post(failingPlain.options, request), "unavailable", /plain reset/);
});

test("readCapped reads whole bodies and stops past the cap", async () => {
  assert.deepEqual(await readCapped(new Response(null), 10), new Uint8Array());
  assert.deepEqual(await readCapped(new Response("abc"), 10), new TextEncoder().encode("abc"));
  assert.equal(await readCapped(new Response("abcdef"), 3), undefined);
});
