/**
 * The entrypoint: SigV4-signed and API-key sends, credential failures and
 * `health`, with the SDK's isolate module replaced by stand-ins.
 */

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { gunzipSync } from "node:zlib";
import { test } from "node:test";

import "./sdk.ts";
import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";

const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit }[] = [];
/** What the stubbed global `fetch` answers. */
let reply: (url: string) => Response = () => new Response(null, { status: 200 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), init: init ?? {} });
  return Promise.resolve(reply(String(input)));
};

/** A static key, as the destination's secrets hold it. */
const KEY = { access_key_id: "AKIAOWN00000000001", secret_access_key: "secret" };

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG`.
 * @param secrets - `env.SECRETS`.
 * @param hostEnv - `env.HOST_ENV`.
 * @returns The entrypoint.
 */
function destination(
  config: Record<string, unknown>,
  secrets: Record<string, string> = KEY,
  hostEnv: Record<string, string> = {},
) {
  return new ObservabilityDestination(
    {} as never,
    {
      CONFIG: {
        region: "us-east-1",
        log_stream: "bookclerk",
        traces_log_stream: "bookclerk",
        ...config,
      },
      SECRETS: secrets,
      HOST_ENV: hostEnv,
    } as never,
  );
}

/**
 * A batch of `signal`.
 *
 * @param signal - The signal.
 * @param encoding - The host's encoding.
 * @returns The batch.
 */
function batch(
  signal: ObservabilityBatch["signal"],
  encoding: ObservabilityBatch["encoding"] = "otlpProtobuf",
): ObservabilityBatch {
  return {
    signal,
    encoding,
    body: new TextEncoder().encode("payload"),
    recordCount: 1,
    attempt: 1,
    firstTimeUnixNano: 1n,
    lastTimeUnixNano: 2n,
    temporality: "cumulative",
  };
}

/** The one request the last send made. */
function lastRequest(): { url: string; headers: Headers; body: Uint8Array } {
  const last = seen.at(-1);
  assert.ok(last !== undefined);
  return {
    url: last.url,
    headers: new Headers(last.init.headers),
    body: last.init.body as Uint8Array,
  };
}

test("logs are gzipped and signed for the logs service", async () => {
  seen.length = 0;
  reply = () => new Response(null, { status: 200 });
  const outcome = await destination({ log_group: "/bookclerk" }).logs(batch("logs"));
  assert.deepEqual(outcome, { kind: "ok" });
  const { url, headers, body } = lastRequest();
  assert.equal(url, "https://logs.us-east-1.amazonaws.com/v1/logs");
  assert.equal(new TextDecoder().decode(gunzipSync(body)), "payload");
  assert.equal(headers.get("content-type"), "application/x-protobuf");
  assert.equal(headers.get("content-encoding"), "gzip");
  assert.equal(headers.get("x-aws-log-group"), "/bookclerk");
  assert.equal(headers.get("x-aws-log-stream"), "bookclerk");
  assert.match(headers.get("user-agent") ?? "", /^bookclerk-cloudwatch\//);
  assert.equal(
    headers.get("x-amz-content-sha256"),
    createHash("sha256").update(body).digest("hex"),
  );
  const auth = headers.get("authorization") ?? "";
  assert.match(
    auth,
    /^AWS4-HMAC-SHA256 Credential=AKIAOWN00000000001\/\d{8}\/us-east-1\/logs\/aws4_request, /,
  );
  assert.match(auth, /SignedHeaders=[^,]*content-encoding;content-type;[^,]*x-aws-log-group/);
});

test("spans and metrics sign for xray and monitoring", async () => {
  seen.length = 0;
  reply = () => new Response(null, { status: 200 });
  const dest = destination({});
  assert.deepEqual(await dest.traces(batch("traces")), { kind: "ok" });
  assert.match(lastRequest().headers.get("authorization") ?? "", /\/us-east-1\/xray\/aws4_request/);
  assert.deepEqual(await dest.metrics(batch("metrics")), { kind: "ok" });
  assert.match(
    lastRequest().headers.get("authorization") ?? "",
    /\/us-east-1\/monitoring\/aws4_request/,
  );
  assert.equal(lastRequest().url, "https://monitoring.us-east-1.amazonaws.com/v1/metrics");
});

test("a session token is sent and signed", async () => {
  seen.length = 0;
  reply = () => new Response(null, { status: 200 });
  await destination({}, { ...KEY, session_token: "session" }).metrics(batch("metrics"));
  const { headers } = lastRequest();
  assert.equal(headers.get("x-amz-security-token"), "session");
  assert.match(headers.get("authorization") ?? "", /x-amz-security-token/);
});

test("an API key is a Bearer token and nothing is signed", async () => {
  seen.length = 0;
  reply = () => new Response(null, { status: 200 });
  await destination({}, { metrics_api_key: "cw-key" }).metrics(batch("metrics"));
  const { headers } = lastRequest();
  assert.equal(headers.get("authorization"), "Bearer cw-key");
  assert.equal(headers.get("x-amz-date"), null);
});

test("CloudWatch's answers map to outcomes", async () => {
  reply = () => new Response(null, { status: 503, headers: { "retry-after": "7" } });
  const retry = await destination({}).metrics(batch("metrics"));
  assert.equal(retry.kind, "retry");
  reply = () => new Response("denied", { status: 403 });
  assert.equal((await destination({}).metrics(batch("metrics"))).kind, "failed");
  reply = () => {
    throw new TypeError("connection reset");
  };
  assert.equal((await destination({}).metrics(batch("metrics"))).kind, "retry");
});

test("settings that cannot work fail the batch without a request", async () => {
  seen.length = 0;
  const outcome = await destination({}).logs(batch("logs"));
  assert.equal(outcome.kind, "failed");
  assert.match((outcome as { value: string }).value, /log_group/);
  const json = await destination({}).metrics(batch("metrics", "otlpJson"));
  assert.equal(json.kind, "failed");
  const half = await destination({}, { access_key_id: "AKIAOWN00000000001" }).metrics(
    batch("metrics"),
  );
  assert.equal(half.kind, "failed");
  assert.match((half as { value: string }).value, /^cloudwatch destination: /);
  assert.equal(seen.length, 0);
});

test("an unreachable credentials endpoint is retried", async () => {
  seen.length = 0;
  reply = (url) =>
    url.startsWith("http://169.254.170.2")
      ? new Response(null, { status: 503 })
      : new Response(null, { status: 200 });
  const outcome = await destination(
    {},
    {},
    { AWS_CONTAINER_CREDENTIALS_RELATIVE_URI: "/v2/credentials/id" },
  ).metrics(batch("metrics"));
  assert.equal(outcome.kind, "retry");
  assert.equal(seen.length, 1);
});

test("health checks the settings and credentials without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination({ log_group: "g" }).health(), {
    ok: true,
    detail: "takes logs, traces, metrics",
  });
  assert.deepEqual(await destination({}).health(), { ok: true, detail: "takes traces, metrics" });
  const badGroup = await destination({ log_group: "my group" }).health();
  assert.equal(badGroup.ok, false, "a malformed log group is reported, not skipped");
  const noRegion = await destination({ region: "" }).health();
  assert.equal(noRegion.ok, false);
  const badKey = await destination({}, { access_key_id: "x" }).health();
  assert.equal(badKey.ok, false);
  assert.match(badKey.detail ?? "", /^cloudwatch destination: /);
  const keys = { logs_api_key: "a", traces_api_key: "b", metrics_api_key: "c" };
  assert.equal((await destination({ log_group: "g" }, keys).health()).ok, true);
  assert.equal(seen.length, 0);
});

test("describe names the plugin", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Amazon CloudWatch",
  });
});

test("a bug, not a setting, propagates rather than becoming an outcome", async () => {
  const broken = (): never => {
    throw new RangeError("bug");
  };
  const hostEnv = Object.defineProperty({}, "AWS_PROFILE", { enumerable: true, get: broken });
  const config = Object.defineProperty({ region: "us-east-1" }, "log_group", { get: broken });
  await assert.rejects(async () => destination({}, {}, hostEnv).health(), RangeError);
  await assert.rejects(
    new ObservabilityDestination({} as never, { CONFIG: config, SECRETS: {} } as never).logs(
      batch("logs"),
    ),
    RangeError,
  );
});
