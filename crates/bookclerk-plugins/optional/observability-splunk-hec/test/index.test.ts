/**
 * The entrypoint: building HEC events and judging the collector's answer,
 * with the SDK's isolate module replaced by stand-ins.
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
/** What the collector answers. */
let answer: () => Response = () => Response.json({ text: "Success", code: 0 });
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
    { key: "url", network: "fetch", destination: "https://splunk.example:8088", state: "approved" },
  ],
};

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG` over a URL.
 * @param secrets - `env.SECRETS` over a token.
 * @param network - `env.NETWORK`.
 * @returns The entrypoint.
 */
function destination(
  config: Record<string, unknown> = {},
  secrets: Record<string, string> = { token: "11111111-2222" },
  network: unknown = APPROVED,
) {
  return new ObservabilityDestination(
    {} as never,
    {
      CONFIG: { url: "https://splunk.example:8088", sourcetype: "bookclerk:log", ...config },
      SECRETS: secrets,
      NETWORK: network,
    } as never,
  );
}

/** A records document with two records. */
const DOCUMENT = {
  resource: { "service.name": "bookclerkd", "service.instance.id": "node-1" },
  records: [
    {
      timeUnixNano: "1700000000123000000",
      observedTimeUnixNano: "1700000000123000000",
      severityNumber: 13,
      severityText: "WARN",
      body: "slow",
      attributes: { "bookclerk.plugin": "audible" },
      spanId: "cd".repeat(8),
      scope: "bookclerk::scan",
    },
    {
      timeUnixNano: "1700000001000000000",
      observedTimeUnixNano: "1700000001000000000",
      severityNumber: 9,
      severityText: "INFO",
      body: "done",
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

/** The last request, its body unzipped and split into events. */
function lastSend(): { url: string; headers: Headers; events: unknown[] } {
  const last = seen.at(-1);
  assert.ok(last, "a request was made");
  const text = gunzipSync(last.init.body as Uint8Array).toString("utf8");
  return {
    url: last.url,
    headers: new Headers(last.init.headers),
    events: text.split("\n").map((line) => JSON.parse(line) as unknown),
  };
}

test("a batch becomes one gzipped request of HEC events", async () => {
  seen.length = 0;
  answer = () => Response.json({ text: "Success", code: 0 });
  assert.deepEqual(await destination({ index: " main " }).logs(batch()), { kind: "ok" });
  const sent = lastSend();
  assert.equal(sent.url, "https://splunk.example:8088/services/collector/event");
  assert.equal(sent.headers.get("authorization"), "Splunk 11111111-2222");
  assert.equal(sent.headers.get("content-encoding"), "gzip");
  assert.equal(sent.headers.get("user-agent"), `bookclerk-splunk-hec/${VERSION}`);
  assert.deepEqual(sent.events, [
    {
      time: 1700000000.123,
      sourcetype: "bookclerk:log",
      event: "slow",
      fields: {
        "bookclerk.plugin": "audible",
        severity: "warn",
        span_id: "cd".repeat(8),
        scope: "bookclerk::scan",
      },
      host: "node-1",
      source: "bookclerkd",
      index: "main",
    },
    {
      time: 1700000001,
      sourcetype: "bookclerk:log",
      event: "done",
      fields: { severity: "info", scope: "bookclerk::scan" },
      host: "node-1",
      source: "bookclerkd",
      index: "main",
    },
  ]);
  await destination({ source: "lib", host: "h", sourcetype: "" }).logs(batch());
  const [first] = lastSend().events as Record<string, unknown>[];
  assert.equal(first?.["source"], "lib");
  assert.equal(first?.["host"], "h");
  assert.equal(first?.["sourcetype"], "bookclerk:log");
  assert.equal(first?.["index"], undefined);
});

test("an empty batch sends nothing", async () => {
  seen.length = 0;
  assert.deepEqual(await destination().logs(batch({ resource: {}, records: [] })), { kind: "ok" });
  assert.equal(seen.length, 0);
});

test("the collector's answers become outcomes", async () => {
  answer = () =>
    Response.json(
      { text: "Invalid data format", code: 6, "invalid-event-number": 1 },
      { status: 400 },
    );
  assert.deepEqual(await destination().logs(batch()), {
    kind: "partial",
    value: { rejectedRecords: 1, message: "HTTP 400: Invalid data format (event 1)" },
  });
  answer = () => Response.json({ text: "Server is busy", code: 9 }, { status: 503 });
  assert.deepEqual(await destination().logs(batch()), {
    kind: "retry",
    value: { message: 'HTTP 503: {"text":"Server is busy","code":9}' },
  });
  answer = () => Response.json({ text: "Invalid token", code: 4 }, { status: 403 });
  assert.equal((await destination().logs(batch())).kind, "failed");
  globalThis.fetch = () => Promise.reject(new TypeError("reset"));
  assert.equal((await destination().logs(batch())).kind, "retry");
  globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
    seen.push({ url: String(input), init: init ?? {} });
    return Promise.resolve(answer());
  };
});

test("settings and batches that cannot work fail without a request", async () => {
  seen.length = 0;
  const failed = async (dest: ReturnType<typeof destination>, b = batch()) =>
    ((await dest.logs(b)) as { value?: string }).value ?? "";
  assert.match(await failed(destination({}, {})), /set token/);
  assert.match(await failed(destination({}, { token: "a b" })), /printable/);
  assert.match(await failed(destination({}, undefined, { ...APPROVED, settings: [] })), /set url/);
  assert.match(await failed(destination(), batch(DOCUMENT, "otlpProtobuf")), /records/);
  assert.equal(seen.length, 0);
});

test("health checks the settings without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await destination().health(), {
    ok: true,
    detail: "sends logs to https://splunk.example:8088/services/collector/event",
  });
  assert.deepEqual(await destination({}, {}).health(), {
    ok: false,
    detail: "set token, the collector token",
  });
  assert.equal(seen.length, 0);
});

test("the plugin describes itself", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Splunk HTTP Event Collector",
  });
});

test("a bug, not a setting, propagates rather than becoming an outcome", async () => {
  const secrets = Object.defineProperty({}, "token", {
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
