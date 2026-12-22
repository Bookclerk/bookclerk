/**
 * The entrypoint: signing in, adding resource attributes and posting, with
 * the SDK's isolate module replaced by stand-ins. Each test uses its own
 * key text, so the isolate-wide token cache starts empty.
 */

import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { gunzipSync } from "node:zlib";
import { test } from "node:test";

import "./sdk.ts";
import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";
import { KEY_FIELDS } from "./keys.ts";
import { encode, resourceAttributes } from "./proto.ts";

const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit }[] = [];
/** What the Telemetry API answers. */
let telemetry: () => Response = () => new Response(null, { status: 200 });
/** What the token endpoints answer. */
let tokenReply: () => Response = () => Response.json({ access_token: "tok-1", expires_in: 3600 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  const url = String(input);
  seen.push({ url, init: init ?? {} });
  return Promise.resolve(url.includes("telemetry") ? telemetry() : tokenReply());
};

/** Counts keys so each test signs in afresh. */
let keys = 0;

/**
 * A distinct key file's text.
 *
 * @returns The JSON.
 */
function freshKey(): string {
  keys += 1;
  return JSON.stringify({ ...KEY_FIELDS, client_id: String(keys) });
}

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG`.
 * @param secrets - `env.SECRETS`.
 * @returns The entrypoint.
 */
function destination(
  config: Record<string, unknown> = {},
  secrets: Record<string, string> = { credentials: freshKey() },
) {
  return new ObservabilityDestination({} as never, { CONFIG: config, SECRETS: secrets } as never);
}

/** A one-resource export request. */
const BODY = encode([[1, encode([[1, encode([])]])]]);

/**
 * A batch of `signal`.
 *
 * @param signal - The signal.
 * @param body - The body.
 * @returns The batch.
 */
function batch(signal: ObservabilityBatch["signal"], body: Uint8Array = BODY): ObservabilityBatch {
  return {
    signal,
    encoding: "otlpProtobuf",
    body,
    recordCount: 1,
    attempt: 1,
    firstTimeUnixNano: 1n,
    lastTimeUnixNano: 2n,
    temporality: "cumulative",
  };
}

/** The requests to the Telemetry API. */
function posts(): { url: string; headers: Headers; body: Uint8Array }[] {
  return seen
    .filter(({ url }) => url.includes("telemetry"))
    .map(({ url, init }) => ({
      url,
      headers: new Headers(init.headers),
      body: gunzipSync(init.body as Uint8Array),
    }));
}

test("a key signs in once and the token is reused", async () => {
  seen.length = 0;
  telemetry = () => new Response(null, { status: 200 });
  tokenReply = () => Response.json({ access_token: "tok-1", expires_in: 3600 });
  const dest = destination();
  assert.deepEqual(await dest.metrics(batch("metrics")), { kind: "ok" });
  assert.deepEqual(await dest.logs(batch("logs")), { kind: "ok" });
  assert.equal(seen.filter(({ url }) => url === "https://oauth2.googleapis.com/token").length, 1);
  const [metrics, logs] = posts() as [ReturnType<typeof posts>[0], ReturnType<typeof posts>[0]];
  assert.equal(metrics.url, "https://telemetry.googleapis.com/v1/metrics");
  assert.equal(metrics.headers.get("authorization"), "Bearer tok-1");
  assert.equal(metrics.headers.get("x-goog-user-project"), "my-project");
  assert.equal(metrics.headers.get("content-encoding"), "gzip");
  assert.deepEqual(resourceAttributes(metrics.body), [
    [
      ["gcp.project_id", "my-project"],
      ["cloud.region", "global"],
      ["service.instance.id", "bookclerkd"],
    ],
  ]);
  assert.deepEqual(resourceAttributes(logs.body), [[["gcp.project_id", "my-project"]]]);
});

test("without a key the metadata server's token is used", async () => {
  seen.length = 0;
  tokenReply = () => Response.json({ access_token: "meta", expires_in: 3600 });
  telemetry = () => new Response(null, { status: 200 });
  assert.deepEqual(await destination({ project_id: "own-project" }, {}).traces(batch("traces")), {
    kind: "ok",
  });
  assert.match(seen[0]?.url ?? "", /^http:\/\/169\.254\.169\.254\/computeMetadata\//);
  assert.equal(posts()[0]?.headers.get("authorization"), "Bearer meta");
});

test("a token endpoint that refuses fails, one that is down is retried", async () => {
  tokenReply = () =>
    Response.json({ error: "invalid_grant", error_description: "Invalid JWT" }, { status: 400 });
  const refused = await destination().logs(batch("logs"));
  assert.deepEqual(refused, {
    kind: "failed",
    value: "Google token: HTTP 400 (invalid_grant: Invalid JWT)",
  });
  tokenReply = () => new Response(null, { status: 503 });
  assert.equal((await destination().logs(batch("logs"))).kind, "retry");
});

test("a refused token is dropped and the batch sent again with a new one", async () => {
  seen.length = 0;
  tokenReply = () => Response.json({ access_token: "tok-2", expires_in: 3600 });
  telemetry = () => new Response(null, { status: 200 });
  const key = freshKey();
  assert.deepEqual(await destination({}, { credentials: key }).logs(batch("logs")), { kind: "ok" });
  telemetry = () => new Response("expired", { status: 401 });
  const cached = await destination({}, { credentials: key }).logs({ ...batch("logs"), attempt: 3 });
  assert.equal(cached.kind, "retry", "a cached token refused is retried on any attempt");
  const again = await destination({}, { credentials: key }).logs({ ...batch("logs"), attempt: 4 });
  assert.equal(again.kind, "failed", "a token fetched for the send and refused fails");
  telemetry = () => new Response(null, { status: 200 });
  assert.deepEqual(await destination({}, { credentials: key }).logs(batch("logs")), { kind: "ok" });
  assert.equal(seen.filter(({ url }) => url.includes("oauth2")).length, 3);
});

test("a bad key, settings or body fails without a request", async () => {
  seen.length = 0;
  const badKey = await destination({}, { credentials: "{}" }).logs(batch("logs"));
  assert.equal(badKey.kind, "failed");
  const noProject = await destination({}, {}).logs(batch("logs"));
  assert.deepEqual(noProject, {
    kind: "failed",
    value: "set project_id: without a service account key it has no default",
  });
  const json = await destination().logs({ ...batch("logs"), encoding: "otlpJson" });
  assert.equal(json.kind, "failed");
  const broken = await destination().logs(batch("logs", new Uint8Array([0x0b])));
  assert.equal(broken.kind, "failed");
  assert.match((broken as { value: string }).value, /did not parse/);
  assert.equal(seen.length, 0);
});

test("health checks the key and settings without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination().health(), {
    ok: true,
    detail: `signs in as ${KEY_FIELDS.client_email}`,
  });
  assert.deepEqual(await destination({ project_id: "own-project" }, {}).health(), {
    ok: true,
    detail: "uses the instance's service account",
  });
  assert.equal((await destination({}, {}).health()).ok, false);
  assert.equal((await destination({}, { credentials: "nope" }).health()).ok, false);
  const ec = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const ecPem = ec.privateKey.export({ type: "pkcs8", format: "pem" }).toString();
  const ecKey = JSON.stringify({ ...KEY_FIELDS, private_key: ecPem });
  assert.deepEqual(await destination({}, { credentials: ecKey }).health(), {
    ok: false,
    detail: "the key's private_key is not an RSA key",
  });
  assert.equal(seen.length, 0);
});

test("describe names the plugin", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Google Cloud Observability",
  });
});

test("a bug, not a setting, propagates rather than becoming an outcome", async () => {
  const secrets = Object.defineProperty({}, "credentials", {
    get: (): never => {
      throw new RangeError("bug");
    },
  });
  await assert.rejects(async () => destination({}, secrets).health(), RangeError);
  await assert.rejects(destination({}, secrets).logs(batch("logs")), RangeError);
});
