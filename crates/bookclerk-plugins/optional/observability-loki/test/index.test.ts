/**
 * The entrypoint: building the push and judging Loki's answer, with the
 * SDK's isolate module replaced by stand-ins.
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";
import { test } from "node:test";

import "./sdk.ts";
import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";

const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");
const { VERSION } = await import("../src/version.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit }[] = [];
/** What Loki answers. */
let answer: () => Response = () => new Response(null, { status: 204 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), init: init ?? {} });
  return Promise.resolve(answer());
};

/** An approved `url` destination. */
const APPROVED = {
  outbound: true,
  domains: [],
  tcp: [],
  settings: [
    { key: "url", network: "fetch", destination: "https://loki.example:443", state: "approved" },
  ],
};

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG` over a URL.
 * @param secrets - `env.SECRETS`.
 * @param network - `env.NETWORK`.
 * @returns The entrypoint.
 */
function destination(
  config: Record<string, unknown> = {},
  secrets: Record<string, string> = {},
  network: unknown = APPROVED,
) {
  return new ObservabilityDestination(
    {} as never,
    {
      CONFIG: { url: "https://loki.example", structured_metadata: true, ...config },
      SECRETS: secrets,
      NETWORK: network,
    } as never,
  );
}

/** A records document with two records. */
const DOCUMENT = {
  resource: { "service.name": "bookclerkd" },
  records: [
    {
      timeUnixNano: "1700000000000000001",
      observedTimeUnixNano: "1700000000000000001",
      severityNumber: 9,
      severityText: "INFO",
      body: "hello",
      attributes: { "bookclerk.plugin": "audible", book: "b-1" },
      traceId: "ab".repeat(16),
      scope: "bookclerk::scan",
    },
    {
      timeUnixNano: "1700000000000000002",
      observedTimeUnixNano: "1700000000000000002",
      severityNumber: 17,
      severityText: "ERROR",
      body: "broke",
      attributes: {},
      scope: "bookclerk::scan",
    },
  ],
};

/**
 * A logs batch.
 *
 * @param body - The body; the document above by default.
 * @param encoding - The body's encoding.
 * @returns The batch.
 */
function batch(
  body: unknown = DOCUMENT,
  encoding: ObservabilityBatch["encoding"] = "records",
): ObservabilityBatch {
  return {
    signal: "logs",
    encoding,
    body: new TextEncoder().encode(JSON.stringify(body)),
    recordCount: 2,
    attempt: 1,
    firstTimeUnixNano: 1n,
    lastTimeUnixNano: 2n,
    temporality: "cumulative",
  };
}

/** The last request, its body unzipped and parsed. */
function lastPush(): { url: string; headers: Headers; body: unknown } {
  const last = seen.at(-1);
  assert.ok(last, "a request was made");
  return {
    url: last.url,
    headers: new Headers(last.init.headers),
    body: JSON.parse(gunzipSync(last.init.body as Uint8Array).toString("utf8")),
  };
}

test("a batch becomes one gzipped push of streams by level", async () => {
  seen.length = 0;
  answer = () => new Response(null, { status: 204 });
  assert.deepEqual(await destination({ labels: "bookclerk.plugin" }).logs(batch()), { kind: "ok" });
  const push = lastPush();
  assert.equal(push.url, "https://loki.example/loki/api/v1/push");
  assert.equal(push.headers.get("content-type"), "application/json");
  assert.equal(push.headers.get("content-encoding"), "gzip");
  assert.equal(push.headers.get("user-agent"), `bookclerk-loki/${VERSION}`);
  assert.equal(push.headers.get("authorization"), null);
  assert.deepEqual(push.body, {
    streams: [
      {
        stream: { service_name: "bookclerkd", level: "info", bookclerk_plugin: "audible" },
        values: [
          [
            "1700000000000000001",
            "hello",
            { book: "b-1", trace_id: "ab".repeat(16), scope_name: "bookclerk::scan" },
          ],
        ],
      },
      {
        stream: { service_name: "bookclerkd", level: "error" },
        values: [["1700000000000000002", "broke", { scope_name: "bookclerk::scan" }]],
      },
    ],
  });
});

test("sign-in, tenant and a URL with its own path", async () => {
  seen.length = 0;
  await destination(
    { url: "http://loki.lan:3100/custom/push", username: "123", tenant_id: "team-a" },
    { password: "pä" },
  ).logs(batch());
  let push = lastPush();
  assert.equal(push.url, "http://loki.lan:3100/custom/push");
  assert.equal(
    push.headers.get("authorization"),
    `Basic ${Buffer.from("123:pä").toString("base64")}`,
  );
  assert.equal(push.headers.get("x-scope-orgid"), "team-a");
  await destination({ structured_metadata: false }, { password: "tok" }).logs(batch());
  push = lastPush();
  assert.equal(push.headers.get("authorization"), "Bearer tok");
  const streams = (push.body as { streams: { values: unknown[][] }[] }).streams;
  assert.deepEqual(streams[0]?.values[0], ["1700000000000000001", "hello"]);
});

test("Loki's answers become outcomes", async () => {
  answer = () => new Response("entry too far behind", { status: 400 });
  assert.deepEqual(await destination().logs(batch()), {
    kind: "failed",
    value: "HTTP 400: entry too far behind",
  });
  answer = () => new Response(null, { status: 429, headers: { "retry-after": "3" } });
  assert.deepEqual(await destination().logs(batch()), {
    kind: "retry",
    value: { retryAfterMs: 3000, message: "HTTP 429" },
  });
  answer = () => new Response(null, { status: 302, headers: { location: "https://x" } });
  assert.equal((await destination().logs(batch())).kind, "failed");
  globalThis.fetch = () => Promise.reject(new TypeError("connection reset"));
  assert.equal((await destination().logs(batch())).kind, "retry");
  globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
    seen.push({ url: String(input), init: init ?? {} });
    return Promise.resolve(answer());
  };
});

test("settings and batches that cannot work fail without a request", async () => {
  seen.length = 0;
  const failed = async (dest: ReturnType<typeof destination>, b = batch()) =>
    (await dest.logs(b)) as { kind: string; value?: string };
  const pending = { ...APPROVED, settings: [{ key: "url", network: "fetch", state: "pending" }] };
  assert.match((await failed(destination({}, {}, pending))).value ?? "", /awaits approval/);
  assert.match(
    (await failed(destination({}, {}, { ...APPROVED, settings: [] }))).value ?? "",
    /set url/,
  );
  assert.match((await failed(destination({ url: "ftp://x" }))).value ?? "", /http/);
  assert.match((await failed(destination({ url: "https://u:p@x" }))).value ?? "", /user name/);
  assert.match((await failed(destination({ username: "a" }))).value ?? "", /set password/);
  assert.match(
    (await failed(destination({ username: "a:b" }, { password: "p" }))).value ?? "",
    /colon/,
  );
  assert.match((await failed(destination({ tenant_id: "a b" }))).value ?? "", /tenant_id/);
  assert.match(
    (await failed(destination({ labels: "a,b,c,d,e,f,g,h,i" }))).value ?? "",
    /more than 8/,
  );
  assert.match((await failed(destination(), batch(DOCUMENT, "otlpJson"))).value ?? "", /records/);
  assert.match((await failed(destination(), batch({ records: [] }))).value ?? "", /did not parse/);
  assert.equal(seen.length, 0);
});

test("health checks the settings without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination().health(), {
    ok: true,
    detail: "pushes logs to https://loki.example/loki/api/v1/push",
  });
  assert.deepEqual(await destination({ url: "nope nope" }).health(), {
    ok: false,
    detail: "url is not a URL",
  });
  assert.equal(seen.length, 0);
});

test("the plugin describes itself", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Grafana Loki",
  });
});

test("a bug, not a setting, propagates rather than becoming an outcome", async () => {
  const secrets = Object.defineProperty({}, "password", {
    get: (): never => {
      throw new RangeError("bug");
    },
  });
  await assert.rejects(async () => destination({}, secrets).health(), RangeError);
  await assert.rejects(destination({}, secrets).logs(batch()), RangeError);
});

test("the version matches plugin.toml", () => {
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  const top = manifest.split(/^\[/m)[0] ?? "";
  assert.equal(/^version\s*=\s*"([^"]*)"\s*$/m.exec(top)?.[1], VERSION);
});
