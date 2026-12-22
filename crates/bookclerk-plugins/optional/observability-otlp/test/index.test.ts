/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module replaced
 * by stand-ins (the real one imports `cloudflare:workers`, which only exists
 * inside workerd). The OTLP helpers are the SDK's own, from its build.
 */

import assert from "node:assert/strict";
import { gunzipSync } from "node:zlib";
import { mock, test } from "node:test";

import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";
import * as otlpHelpers from "@bookclerk/plugin-sdk/otlp";

/** Stand-in for the SDK's entrypoint base classes. */
class Entrypoint {
  /** Bindings. */
  readonly env: unknown;

  /**
   * Keeps the bindings, as `WorkerEntrypoint` does.
   *
   * @param _ctx - Execution context (unused).
   * @param env - Bindings.
   */
  constructor(_ctx: unknown, env: unknown) {
    this.env = env;
  }
}

mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: {
    BookclerkEntrypoint: Entrypoint,
    ObservabilityDestinationEntrypoint: Entrypoint,
    gzip: otlpHelpers.gzip,
    outcomeFromNetworkError: otlpHelpers.outcomeFromNetworkError,
    outcomeFromOtlpResponse: otlpHelpers.outcomeFromOtlpResponse,
  },
});
const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit | undefined }[] = [];
/** What the stubbed global `fetch` does next. */
let reply: () => Response | Promise<Response> = () => new Response(null, { status: 200 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), init });
  return Promise.resolve().then(reply);
};

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG`.
 * @param secrets - `env.SECRETS`.
 * @returns The entrypoint.
 */
function destination(config: Record<string, unknown>, secrets: Record<string, string> = {}) {
  return new ObservabilityDestination(
    {} as never,
    { CONFIG: { gzip: true, ...config }, SECRETS: secrets } as never,
  );
}

/**
 * A batch of `signal`.
 *
 * @param signal - The signal.
 * @param body - The body.
 * @returns The batch.
 */
function batch(signal: ObservabilityBatch["signal"], body = "payload"): ObservabilityBatch {
  return {
    signal,
    encoding: "otlpProtobuf",
    body: new TextEncoder().encode(body),
    recordCount: 1,
    attempt: 1,
    firstTimeUnixNano: 1n,
    lastTimeUnixNano: 2n,
    temporality: "cumulative",
  };
}

test("a batch is posted gzipped with the preset's headers", async () => {
  seen.length = 0;
  reply = () => new Response(null, { status: 200 });
  const outcome = await destination({ preset: "new-relic" }, { token: "nr" }).logs(batch("logs"));
  assert.deepEqual(outcome, { kind: "ok" });
  assert.equal(seen.length, 1);
  const [{ url, init }] = seen as [{ url: string; init: RequestInit }];
  assert.equal(url, "https://otlp.nr-data.net/v1/logs");
  assert.equal(init.method, "POST");
  assert.equal(init.redirect, "manual");
  const headers = new Headers(init.headers);
  assert.equal(headers.get("api-key"), "nr");
  assert.equal(headers.get("content-type"), "application/x-protobuf");
  assert.equal(headers.get("content-encoding"), "gzip");
  assert.match(headers.get("user-agent") ?? "", /^bookclerk-otlp\//);
  assert.equal(gunzipSync(init.body as Uint8Array).toString(), "payload");
});

test("gzip off sends the body as is", async () => {
  seen.length = 0;
  await destination({ endpoint: "http://collector:4318", gzip: false }).traces(
    batch("traces", "raw"),
  );
  const init = seen[0]?.init as RequestInit;
  assert.equal(new Headers(init.headers).get("content-encoding"), null);
  assert.equal(new TextDecoder().decode(init.body as Uint8Array), "raw");
});

test("the receiver's answer becomes the outcome", async () => {
  const send = () => destination({ endpoint: "https://c.example" }).metrics(batch("metrics"));
  reply = () => new Response(null, { status: 429, headers: { "retry-after": "3" } });
  assert.deepEqual(await send(), {
    kind: "retry",
    value: { retryAfterMs: 3000, message: "HTTP 429" },
  });
  reply = () => new Response("nope", { status: 401, headers: { "content-type": "text/plain" } });
  assert.deepEqual(await send(), { kind: "failed", value: "HTTP 401: nope" });
  reply = () => new Response(null, { status: 307, headers: { location: "https://elsewhere" } });
  assert.equal((await send()).kind, "failed");
  reply = () => Promise.reject(new TypeError("fetch failed"));
  assert.deepEqual(await send(), { kind: "retry", value: { message: "network: fetch failed" } });
  // A body that breaks off after the headers is a network failure too.
  reply = () =>
    new Response(
      new ReadableStream({
        start(controller) {
          controller.error(new TypeError("body stream broke"));
        },
      }),
      { status: 200 },
    );
  assert.deepEqual(await send(), {
    kind: "retry",
    value: { message: "network: body stream broke" },
  });
});

test("settings that cannot work fail the batch without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination({ preset: "datadog" }).logs(batch("logs")), {
    kind: "failed",
    value: "Datadog needs the token setting",
  });
  assert.equal(seen.length, 0);
  const json = { ...batch("logs"), encoding: "otlpJson" as const };
  assert.equal((await destination({ endpoint: "https://c.example" }).logs(json)).kind, "failed");
});

test("health checks the settings without a request", async () => {
  seen.length = 0;
  assert.deepEqual(
    await destination({ preset: "prometheus", endpoint: "http://p:9090" }).health(),
    {
      ok: true,
      detail: "takes metrics",
    },
  );
  assert.deepEqual(await destination({ preset: "honeycomb" }).health(), {
    ok: false,
    detail: "Honeycomb needs the token setting",
  });
  assert.equal(seen.length, 0);
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), { displayName: "OTLP" });
});
