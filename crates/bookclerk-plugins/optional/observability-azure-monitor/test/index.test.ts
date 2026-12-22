/**
 * The entrypoint: signing in and posting, with the SDK's isolate module
 * replaced by stand-ins. Each test uses its own client secret, so the
 * isolate-wide token cache starts empty.
 */

import assert from "node:assert/strict";
import { gunzipSync } from "node:zlib";
import { test } from "node:test";

import "./sdk.ts";
import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";

const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");

/** A rule's immutable ID. */
const DCR = "dcr-0123456789abcdef0123456789abcdef";
/** A logs ingestion endpoint. */
const LOGS = "https://my-dce-a1b2.eastus-1.ingest.monitor.azure.com";
/** A metrics ingestion endpoint. */
const METRICS = "https://my-dce-a1b2.eastus-1.metrics.ingest.monitor.azure.com";
/** A GUID. */
const GUID = "11111111-2222-3333-4444-555555555555";

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit }[] = [];
/** What Azure Monitor answers. */
let ingest: () => Response = () => new Response(null, { status: 200 });
/** What the token endpoints answer. */
let tokenReply: () => Response = () => Response.json({ access_token: "tok-1", expires_in: 3600 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  const url = String(input);
  seen.push({ url, init: init ?? {} });
  return Promise.resolve(url.includes("ingest") ? ingest() : tokenReply());
};

/** Counts secrets so each test signs in afresh. */
let secrets = 0;

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG` over every endpoint and an app registration.
 * @param secret - `env.SECRETS`; a fresh client secret by default.
 * @returns The entrypoint.
 */
function destination(config: Record<string, unknown> = {}, secret?: Record<string, string>) {
  secrets += 1;
  return new ObservabilityDestination(
    {} as never,
    {
      CONFIG: {
        dcr_id: DCR,
        logs_endpoint: LOGS,
        metrics_endpoint: METRICS,
        tenant_id: GUID,
        client_id: GUID,
        ...config,
      },
      SECRETS: secret ?? { client_secret: `secret-${secrets}` },
    } as never,
  );
}

/**
 * A batch of `signal`.
 *
 * @param signal - The signal.
 * @param encoding - The body's encoding.
 * @returns The batch.
 */
function batch(
  signal: ObservabilityBatch["signal"],
  encoding: ObservabilityBatch["encoding"] = "otlpProtobuf",
): ObservabilityBatch {
  return {
    signal,
    encoding,
    body: new Uint8Array([10, 0]),
    recordCount: 1,
    attempt: 1,
    firstTimeUnixNano: 1n,
    lastTimeUnixNano: 2n,
    temporality: "delta",
  };
}

/** The requests to Azure Monitor. */
function posts(): { url: string; headers: Headers; body: Uint8Array }[] {
  return seen
    .filter(({ url }) => url.includes("ingest"))
    .map(({ url, init }) => ({
      url,
      headers: new Headers(init.headers),
      body: new Uint8Array(gunzipSync(init.body as Uint8Array)),
    }));
}

test("an app registration signs in once and the token is reused", async () => {
  seen.length = 0;
  ingest = () => new Response(null, { status: 200 });
  tokenReply = () => Response.json({ access_token: "tok-1", expires_in: 3600 });
  const dest = destination();
  assert.deepEqual(await dest.logs(batch("logs")), { kind: "ok" });
  assert.deepEqual(await dest.traces(batch("traces")), { kind: "ok" });
  assert.deepEqual(await dest.metrics(batch("metrics")), { kind: "ok" });
  assert.equal(
    seen.filter(({ url }) => url.startsWith("https://login.microsoftonline.com/")).length,
    1,
  );
  const [logs, traces, metrics] = posts();
  assert.match(logs?.url ?? "", /streams\/Microsoft-OTLP-Logs\/otlp\/v1\/logs$/);
  assert.match(traces?.url ?? "", /streams\/Microsoft-OTLP-Traces\/otlp\/v1\/traces$/);
  assert.match(
    metrics?.url ?? "",
    /^https:\/\/my-dce-a1b2\.eastus-1\.metrics\..*Custom-Metrics-Otel\/otlp\/v1\/metrics$/,
  );
  assert.equal(logs?.headers.get("authorization"), "Bearer tok-1");
  assert.equal(logs?.headers.get("content-type"), "application/x-protobuf");
  assert.match(logs?.headers.get("user-agent") ?? "", /^bookclerk-azure-monitor\//);
  assert.deepEqual(logs?.body, new Uint8Array([10, 0]));
});

test("an application ID is added to each resource of the batch", async () => {
  seen.length = 0;
  ingest = () => new Response(null, { status: 200 });
  const dest = destination({ application_id: GUID });
  assert.deepEqual(await dest.metrics(batch("metrics")), { kind: "ok" });
  const sent = new TextDecoder().decode(posts()[0]?.body);
  assert.ok(sent.includes("microsoft.applicationId"), "the attribute is sent");
  assert.ok(sent.includes(GUID), "with the application ID");
  const broken = await dest.logs({ ...batch("logs"), body: new Uint8Array([0x0b]) });
  assert.equal(broken.kind, "failed");
  assert.match((broken as { value: string }).value, /did not parse/);
});

test("without an app registration the managed identity is used", async () => {
  seen.length = 0;
  tokenReply = () =>
    Response.json({ access_token: "mi", expires_in: "86399", token_type: "Bearer" });
  const dest = destination({ tenant_id: undefined, client_id: undefined }, {});
  assert.deepEqual(await dest.logs(batch("logs")), { kind: "ok" });
  assert.match(
    seen[0]?.url ?? "",
    /^http:\/\/169\.254\.169\.254\/metadata\/identity\/oauth2\/token\?/,
  );
  assert.equal(posts()[0]?.headers.get("authorization"), "Bearer mi");
});

test("settings that cannot work fail the batch without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination({ metrics_endpoint: "" }).metrics(batch("metrics")), {
    kind: "failed",
    value: "set metrics_endpoint to send metrics",
  });
  assert.equal((await destination({ tenant_id: "" }).logs(batch("logs"))).kind, "failed");
  assert.equal((await destination().logs(batch("logs", "otlpJson"))).kind, "failed");
  assert.equal(seen.length, 0);
});

test("token failures retry or fail as the endpoint says", async () => {
  tokenReply = () => new Response(null, { status: 503 });
  assert.equal((await destination().logs(batch("logs"))).kind, "retry");
  tokenReply = () => Response.json({ error: "invalid_client" }, { status: 401 });
  assert.deepEqual(await destination().logs(batch("logs")), {
    kind: "failed",
    value: "Entra ID token: HTTP 401 (invalid_client)",
  });
});

test("a refused token is dropped and the batch sent again with a new one", async () => {
  seen.length = 0;
  tokenReply = () => Response.json({ access_token: "tok", expires_in: 3600 });
  ingest = () => new Response(null, { status: 200 });
  const dest = destination();
  assert.deepEqual(await dest.logs(batch("logs")), { kind: "ok" });
  const signIns = (): number => seen.filter(({ url }) => url.includes("login")).length;
  const before = signIns();
  ingest = () => new Response(null, { status: 401 });
  assert.equal((await dest.logs({ ...batch("logs"), attempt: 2 })).kind, "retry");
  assert.equal(
    (await dest.logs({ ...batch("logs"), attempt: 3 })).kind,
    "failed",
    "a token fetched for the send and refused fails",
  );
  ingest = () => new Response(null, { status: 200 });
  assert.deepEqual(await dest.logs(batch("logs")), { kind: "ok" });
  assert.equal(signIns(), before + 2);
});

test("a throttled batch is retried", async () => {
  tokenReply = () => Response.json({ access_token: "tok", expires_in: 3600 });
  ingest = () => new Response(null, { status: 429, headers: { "retry-after": "7" } });
  const outcome = await destination().logs(batch("logs"));
  assert.equal(outcome.kind, "retry");
});

test("health names the signals and the sign-in without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination().health(), {
    ok: true,
    detail: "sends logs, traces, metrics with an app registration",
  });
  assert.deepEqual(
    await destination({ logs_endpoint: "", tenant_id: "", client_id: "" }, {}).health(),
    {
      ok: true,
      detail: "sends metrics with the machine's managed identity",
    },
  );
  assert.deepEqual(await destination({ dcr_id: "" }).health(), {
    ok: false,
    detail: "set dcr_id, the rule's immutable ID",
  });
  assert.equal(seen.length, 0);
});

test("the plugin describes itself", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Azure Monitor",
  });
});

test("a bug, not a setting, propagates rather than becoming an outcome", async () => {
  const secrets = Object.defineProperty({}, "client_secret", {
    get: (): never => {
      throw new RangeError("bug");
    },
  });
  await assert.rejects(async () => destination({}, secrets).health(), RangeError);
  await assert.rejects(destination({}, secrets).logs(batch("logs")), RangeError);
});
