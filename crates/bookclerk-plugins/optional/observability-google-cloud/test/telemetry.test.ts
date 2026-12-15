/**
 * The shared `@bookclerk/cloud-telemetry` helpers this guest builds on:
 * token requests, the token cache, and posting a batch. The Azure Monitor
 * guest uses the same code; its suite covers only its own wiring.
 */

import assert from "node:assert/strict";
import { gunzipSync } from "node:zlib";
import { test } from "node:test";

import "./sdk.ts";

const {
  MAX_TOKEN_REPLY_BYTES,
  REFRESH_BEFORE_MS,
  TokenCache,
  TokenError,
  readBounded,
  requestToken,
  tokenOutcome,
} = await import("@bookclerk/cloud-telemetry/oauth");
const { postOtlp, unsupportedEncoding } = await import("@bookclerk/cloud-telemetry/send");

/** A fetcher that answers every request with `reply()`. */
const answer = (reply: () => Response) => (): Promise<Response> => Promise.resolve(reply());

test("readBounded keeps a short body and drops a long one", async () => {
  assert.deepEqual(await readBounded(new Response("abc"), 3), new TextEncoder().encode("abc"));
  assert.equal(await readBounded(new Response("abcd"), 3), null);
  assert.deepEqual(await readBounded(new Response(null), 3), new Uint8Array());
});

test("requestToken reads a token and refuses bad replies", async () => {
  const token = await requestToken(
    answer(() => Response.json({ access_token: "t", expires_in: 60 })),
    "https://login.example/token",
    { method: "POST" },
    "Example token",
    () => 1000,
  );
  assert.deepEqual(token, { value: "t", expiresAtMs: 61_000 });

  const large = "x".repeat(MAX_TOKEN_REPLY_BYTES + 1);
  await assert.rejects(
    requestToken(
      answer(() => new Response(large)),
      "u",
      {},
      "Example token",
    ),
    (err: unknown) =>
      err instanceof TokenError &&
      !err.retry &&
      err.message === "Example token: reply is too large",
  );
  await assert.rejects(
    requestToken(
      answer(() => Response.json({ token: "t" })),
      "u",
      {},
      "Example token",
    ),
    (err: unknown) =>
      err instanceof TokenError &&
      !err.retry &&
      err.message === "Example token: reply has no access_token",
  );
});

test("requestToken says which failures may pass", async () => {
  const failure = async (
    status: number,
    body: string,
  ): Promise<InstanceType<typeof TokenError>> => {
    try {
      await requestToken(
        answer(() => new Response(body, { status })),
        "u",
        {},
        "T",
      );
    } catch (err) {
      assert.ok(err instanceof TokenError);
      return err;
    }
    assert.fail("no error");
  };
  const refused = await failure(400, '{"error":"invalid_grant","error_description":"bad"}');
  assert.equal(refused.message, "T: HTTP 400 (invalid_grant: bad)");
  assert.equal(refused.retry, false);
  assert.equal((await failure(429, "")).retry, true);
  assert.equal((await failure(408, "")).retry, true);
  assert.equal((await failure(503, "")).message, "T: HTTP 503");
  assert.equal((await failure(503, "x".repeat(MAX_TOKEN_REPLY_BYTES + 1))).message, "T: HTTP 503");

  const network = await requestToken(
    () => Promise.reject(new TypeError("connection\nreset")),
    "u",
    {},
    "T",
  ).catch((err: unknown) => err);
  assert.ok(network instanceof TokenError);
  assert.equal(network.message, "T: connection reset");
  assert.equal(network.retry, true);
  const thrown = await requestToken(
    () => Promise.reject(new Error("x") as unknown as string),
    "u",
    {},
    "T",
  ).catch((err: unknown) => err);
  assert.ok(thrown instanceof TokenError && thrown.retry);
});

test("TokenCache shares one request and refreshes before expiry", async () => {
  let now = 0;
  let requests = 0;
  let release: () => void = () => {};
  const cache = new TokenCache(
    async () => {
      requests += 1;
      await new Promise<void>((resolve) => (release = resolve));
      return { value: `t${requests}`, expiresAtMs: now + 3_600_000 };
    },
    () => now,
  );
  const both = Promise.all([cache.get(), cache.get()]);
  release();
  assert.deepEqual(await both, ["t1", "t1"]);
  assert.equal(requests, 1);

  now = 3_600_000 - REFRESH_BEFORE_MS - 1;
  assert.equal(await cache.get(), "t1");
  now += 1;
  const refreshed = cache.get();
  release();
  assert.equal(await refreshed, "t2");

  cache.clear();
  const cleared = cache.get();
  release();
  assert.equal(await cleared, "t3");
});

test("TokenCache refreshes a short-lived token halfway", async () => {
  let now = 0;
  let requests = 0;
  const cache = new TokenCache(
    () => {
      requests += 1;
      return Promise.resolve({ value: `t${requests}`, expiresAtMs: now + 60_000 });
    },
    () => now,
  );
  assert.equal(await cache.get(), "t1");
  now = 29_999;
  assert.equal(await cache.get(), "t1");
  now = 30_000;
  assert.equal(await cache.get(), "t2");
});

test("TokenCache lets the next caller try again after a failure", async () => {
  let fail = true;
  const cache = new TokenCache(() =>
    fail
      ? Promise.reject(new TokenError("down", true))
      : Promise.resolve({ value: "t", expiresAtMs: Date.now() + 3_600_000 }),
  );
  await assert.rejects(cache.get(), TokenError);
  fail = false;
  assert.equal(await cache.get(), "t");
});

test("tokenOutcome maps token errors and rethrows others", () => {
  assert.deepEqual(tokenOutcome(new TokenError("later", true)), {
    kind: "retry",
    value: { message: "later" },
  });
  assert.deepEqual(tokenOutcome(new TokenError("never", false)), {
    kind: "failed",
    value: "never",
  });
  assert.throws(() => tokenOutcome(new RangeError("bug")), RangeError);
});

test("postOtlp gzips, signs and maps the answer", async () => {
  const seen: RequestInit[] = [];
  const outcome = await postOtlp(
    {
      url: "https://receiver.example/v1/logs",
      headers: [["authorization", "Bearer t"]],
      body: new Uint8Array([1, 2, 3]),
      sign: (headers, body) => {
        assert.equal(headers.get("content-encoding"), "gzip");
        assert.deepEqual(new Uint8Array(gunzipSync(body)), new Uint8Array([1, 2, 3]));
        return Promise.resolve([...headers, ["x-signed", "yes"]]);
      },
    },
    (_url, init) => {
      seen.push(init);
      return Promise.resolve(new Response(null, { status: 200 }));
    },
  );
  assert.deepEqual(outcome, { kind: "ok" });
  const headers = new Headers(seen[0]?.headers);
  assert.equal(headers.get("x-signed"), "yes");
  assert.equal(headers.get("content-type"), "application/x-protobuf");
  assert.equal(seen[0]?.redirect, "manual");

  const lost = await postOtlp({ url: "u", headers: [], body: new Uint8Array() }, () =>
    Promise.reject(new TypeError("reset")),
  );
  assert.equal(lost.kind, "retry");
});

test("unsupportedEncoding refuses anything but OTLP protobuf", () => {
  assert.equal(unsupportedEncoding({ encoding: "otlpProtobuf" } as never), undefined);
  assert.equal(unsupportedEncoding({ encoding: "otlpJson" } as never)?.kind, "failed");
});
