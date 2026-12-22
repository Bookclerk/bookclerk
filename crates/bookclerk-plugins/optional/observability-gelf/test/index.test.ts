/**
 * The entrypoint: building GELF messages and sending them over HTTP or
 * TCP, with the SDK's isolate module, `fetch` and `connect()` replaced by
 * stand-ins.
 */

import assert from "node:assert/strict";
import { gunzipSync } from "node:zlib";
import { test } from "node:test";

import "./sdk.ts";
import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";
import { fakeConnect } from "./socket.ts";

const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");
const { joinMessages } = await import("../src/gelf.ts");
const { VERSION } = await import("../src/version.ts");

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit }[] = [];
/** What the input answers. */
let answer: () => Response = () => new Response(null, { status: 202 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), init: init ?? {} });
  return Promise.resolve(answer());
};

/** Both destinations approved. */
const APPROVED = {
  outbound: true,
  domains: [],
  tcp: [],
  settings: [
    { key: "url", network: "fetch", destination: "https://graylog.example:443", state: "approved" },
    { key: "server", network: "tcp", destination: "graylog.example:12201", state: "approved" },
  ],
};

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG` over the defaults.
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
      CONFIG: {
        transport: "http",
        url: "https://graylog.example",
        auth_header: "Authorization",
        server: "graylog.example",
        tls: true,
        ...config,
      },
      SECRETS: secrets,
      NETWORK: network,
    } as never,
  );
}

/** A records document with two records. */
const DOCUMENT = {
  resource: { "service.name": "bookclerkd", "host.name": "node-1" },
  records: [
    {
      timeUnixNano: "1700000000123000000",
      observedTimeUnixNano: "1700000000123000000",
      severityNumber: 9,
      severityText: "INFO",
      body: "hello\nsecond line",
      attributes: { id: "x", count: 3 },
      traceId: "ab".repeat(16),
      scope: "bookclerk::scan",
    },
    {
      timeUnixNano: "1700000000000000002",
      observedTimeUnixNano: "1700000000000000002",
      severityNumber: 17,
      severityText: "ERROR",
      body: "nul \u0000 inside",
      attributes: {},
      scope: "bookclerk::scan",
    },
  ],
};

/**
 * A batch.
 *
 * @param doc - The document.
 * @param encoding - The encoding the host names.
 * @returns The batch.
 */
function batch(
  doc: unknown = DOCUMENT,
  encoding: ObservabilityBatch["encoding"] = "records",
): ObservabilityBatch {
  return {
    signal: "logs",
    encoding,
    body: new TextEncoder().encode(JSON.stringify(doc)),
    recordCount: 2,
    attempt: 1,
    firstTimeUnixNano: 1n,
    lastTimeUnixNano: 2n,
    temporality: "cumulative",
  };
}

test("HTTP sends one gzipped bulk body of GELF messages", async () => {
  seen.length = 0;
  answer = () => new Response(null, { status: 202 });
  const outcome = await destination({}, { auth_value: "Bearer s3cret" }).logs(batch());
  assert.deepEqual(outcome, { kind: "ok" });
  assert.equal(seen.length, 1);
  const { url, init } = seen[0]!;
  assert.equal(url, "https://graylog.example/gelf");
  const headers = new Headers(init.headers);
  assert.equal(headers.get("authorization"), "Bearer s3cret");
  assert.equal(headers.get("content-encoding"), "gzip");
  assert.equal(headers.get("user-agent"), `bookclerk-gelf/${VERSION}`);
  const text = gunzipSync(init.body as Uint8Array).toString("utf8");
  const lines = text.split("\n");
  assert.equal(lines.length, 2);
  const first = JSON.parse(lines[0]!);
  assert.deepEqual(first, {
    version: "1.1",
    host: "node-1",
    short_message: "hello",
    full_message: "hello\nsecond line",
    timestamp: 1700000000.123,
    level: 6,
    _id_: "x",
    _count: 3,
    _severity: "info",
    _trace_id: "ab".repeat(16),
    _scope: "bookclerk::scan",
  });
  assert.equal(JSON.parse(lines[1]!).level, 3);
});

test("HTTP answers map to outcomes", async () => {
  const cases: [number, string][] = [
    [202, "ok"],
    [400, "failed"],
    [401, "failed"],
    [503, "retry"],
  ];
  for (const [status, kind] of cases) {
    answer = () => new Response("nope", { status });
    assert.equal((await destination().logs(batch())).kind, kind, String(status));
  }
  answer = () => new Response(null, { status: 202 });
});

test("TCP sends null-terminated messages with the host setting", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const outcome = await destination({ transport: "tcp", tls: false, host: "library" }).logs(
    batch(),
  );
  assert.deepEqual(outcome, { kind: "ok" });
  assert.deepEqual(fake.log.calls, [
    {
      address: { hostname: "graylog.example", port: 12201 },
      options: { secureTransport: "off", allowHalfOpen: false },
    },
  ]);
  const bytes = fake.log.written[0]![0]!;
  assert.equal(bytes[bytes.length - 1], 0);
  const messages = new TextDecoder().decode(bytes).split("\u0000");
  assert.equal(messages.length, 3);
  assert.equal(messages[2], "");
  assert.equal(JSON.parse(messages[0]!).host, "library");
  assert.equal(JSON.parse(messages[1]!).short_message, "nul \u0000 inside");
});

test("TCP connection failures map to outcomes", async () => {
  const cases: [Parameters<typeof fakeConnect>[0], string][] = [
    [{ throwOnConnect: new Error("network_not_granted") }, "failed"],
    [{ rejectOpen: new Error("connection refused") }, "retry"],
  ];
  for (const [behaviour, kind] of cases) {
    ObservabilityDestination.connect = fakeConnect(behaviour).connect;
    const outcome = await destination({ transport: "tcp" }).logs(batch());
    assert.equal(outcome.kind, kind);
  }
});

test("an empty batch sends nothing", async () => {
  seen.length = 0;
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const empty = batch({ resource: {}, records: [] });
  assert.deepEqual(await destination().logs(empty), { kind: "ok" });
  assert.deepEqual(await destination({ transport: "tcp" }).logs(empty), { kind: "ok" });
  assert.equal(seen.length, 0);
  assert.equal(fake.log.calls.length, 0);
});

test("settings that cannot work fail without sending", async () => {
  seen.length = 0;
  const cases: [Record<string, unknown>, Record<string, string>, unknown, RegExp][] = [
    [{}, {}, { ...APPROVED, settings: [] }, /set url/],
    [{ transport: "tcp" }, {}, { ...APPROVED, settings: [] }, /set server/],
    [{ transport: "udp" }, {}, APPROVED, /transport must be http or tcp/],
    [{ url: "ftp://graylog.example" }, {}, APPROVED, /http:\/\/ or https:\/\//],
    [{ auth_header: "Bad Header" }, { auth_value: "v" }, APPROVED, /not a header name/],
    [{ auth_header: "Content-Type" }, { auth_value: "v" }, APPROVED, /may not be Content-Type/],
    [{}, { auth_value: "line\nbreak" }, APPROVED, /printable ASCII/],
  ];
  for (const [config, secrets, network, message] of cases) {
    const outcome = await destination(config, secrets, network).logs(batch());
    assert.equal(outcome.kind, "failed");
    assert.match(String(outcome.value), message);
    assert.equal((await destination(config, secrets, network).health()).ok, false);
  }
  assert.equal(seen.length, 0);
});

test("a header name falls back to Authorization", async () => {
  seen.length = 0;
  answer = () => new Response(null, { status: 202 });
  await destination({ auth_header: " " }, { auth_value: "token" }).logs(batch());
  assert.equal(new Headers(seen[0]!.init.headers).get("authorization"), "token");
  await destination({ auth_header: "X-Graylog-Key" }, { auth_value: "token" }).logs(batch());
  assert.equal(new Headers(seen[1]!.init.headers).get("x-graylog-key"), "token");
});

test("a batch in another encoding fails", async () => {
  const outcome = await destination().logs(batch(DOCUMENT, "otlpProtobuf"));
  assert.equal(outcome.kind, "failed");
});

test("health names the input without sending", async () => {
  seen.length = 0;
  assert.deepEqual(await destination().health(), {
    ok: true,
    detail: "posts logs to https://graylog.example/gelf",
  });
  assert.deepEqual(await destination({ transport: "tcp" }).health(), {
    ok: true,
    detail: "sends logs to graylog.example:12201 over TLS",
  });
  const v6 = {
    ...APPROVED,
    settings: [
      { key: "server", network: "tcp", destination: "[2001:db8::2]:12201", state: "approved" },
    ],
  };
  assert.deepEqual(await destination({ transport: "tcp", tls: false }, {}, v6).health(), {
    ok: true,
    detail: "sends logs to [2001:db8::2]:12201 over plain TCP",
  });
  assert.equal(seen.length, 0);
});

test("joinMessages separates and terminates", () => {
  const decode = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
  assert.equal(decode(joinMessages(["a", "b"], "http")), "a\nb");
  assert.equal(decode(joinMessages(["a", "b"], "tcp")), "a\u0000b\u0000");
  assert.equal(joinMessages([], "http").length, 0);
  assert.equal(joinMessages([], "tcp").length, 0);
});

test("describe names the plugin", async () => {
  const plugin = new Plugin({} as never, {} as never);
  assert.deepEqual(await plugin.describe(), { displayName: "GELF (Graylog)" });
});
