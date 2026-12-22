/**
 * The entrypoint: formatting, framing and writing a batch, with the SDK's
 * isolate module and `connect()` replaced by stand-ins.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import "./sdk.ts";
import type { ObservabilityBatch } from "@bookclerk/plugin-sdk/workerd";
import { fakeConnect } from "./socket.ts";

const { ObservabilityDestination, default: Plugin } = await import("../src/index.ts");

/** An approved `server` destination. */
const APPROVED = {
  outbound: true,
  domains: [],
  tcp: [],
  settings: [
    { key: "server", network: "tcp", destination: "logs.example:6514", state: "approved" },
  ],
};

/**
 * A destination with these settings.
 *
 * @param config - `env.CONFIG` over the defaults.
 * @param network - `env.NETWORK`.
 * @returns The entrypoint.
 */
function destination(config: Record<string, unknown> = {}, network: unknown = APPROVED) {
  return new ObservabilityDestination(
    {} as never,
    {
      CONFIG: {
        server: "logs.example",
        tls: true,
        facility: "local0",
        max_bytes: 8192,
        ...config,
      },
      SECRETS: {},
      NETWORK: network,
    } as never,
  );
}

/** A records document with two records. */
const DOCUMENT = {
  resource: { "service.name": "bookclerkd", "host.name": "node-1" },
  records: [
    {
      timeUnixNano: "1700000000000000001",
      observedTimeUnixNano: "1700000000000000001",
      severityNumber: 9,
      severityText: "INFO",
      body: "hello",
      attributes: { book: "b-1" },
      traceId: "ab".repeat(16),
      scope: "bookclerk::scan",
    },
    {
      timeUnixNano: "1700000000000000002",
      observedTimeUnixNano: "1700000000000000002",
      severityNumber: 17,
      severityText: "ERROR",
      body: "broke ünïcode",
      attributes: {},
      scope: "bookclerk::scan",
    },
  ],
};

/**
 * A records batch.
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

/**
 * Splits octet-counted frames.
 *
 * @param bytes - The stream.
 * @returns Each message.
 */
function unframe(bytes: Uint8Array): string[] {
  const out: string[] = [];
  let at = 0;
  while (at < bytes.length) {
    const space = bytes.indexOf(0x20, at);
    const length = Number(new TextDecoder().decode(bytes.subarray(at, space)));
    out.push(new TextDecoder().decode(bytes.subarray(space + 1, space + 1 + length)));
    at = space + 1 + length;
  }
  return out;
}

test("a batch goes out as framed RFC 5424 messages over TLS", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const outcome = await destination().logs(batch());
  assert.deepEqual(outcome, { kind: "ok" });
  assert.deepEqual(fake.log.calls, [
    {
      address: { hostname: "logs.example", port: 6514 },
      options: { secureTransport: "on", allowHalfOpen: false },
    },
  ]);
  assert.equal(fake.log.closed, 1);
  const bytes = fake.log.written[0]!;
  assert.equal(bytes.length, 1, "one write per batch");
  const messages = unframe(bytes[0]!);
  assert.equal(messages.length, 2);
  assert.match(
    messages[0]!,
    /^<134>1 2023-11-14T22:13:20\.000000Z node-1 bookclerkd - - \[bookclerk@32473 trace_id="(ab){16}" scope="bookclerk::scan" book="b-1"\] hello$/,
  );
  assert.match(messages[1]!, /^<131>1 .* broke ünïcode$/);
});

test("header settings and plain TCP reach the messages", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const outcome = await destination({
    tls: false,
    facility: "user",
    hostname: " library ",
    app_name: "clerk",
    msgid: "LOG",
  }).logs(batch());
  assert.deepEqual(outcome, { kind: "ok" });
  assert.deepEqual(fake.log.calls[0]!.options, { secureTransport: "off", allowHalfOpen: false });
  const messages = unframe(fake.log.written[0]![0]!);
  assert.match(messages[0]!, /^<14>1 \S+ library clerk - LOG \[/);
});

test("max_bytes cuts long messages", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const long = structuredClone(DOCUMENT);
  long.records[0]!.body = "x".repeat(2000);
  const outcome = await destination({ max_bytes: 480 }).logs(batch(long));
  assert.deepEqual(outcome, { kind: "ok" });
  const messages = unframe(fake.log.written[0]![0]!);
  assert.equal(new TextEncoder().encode(messages[0]!).length, 480);
});

test("an empty batch opens no connection", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const outcome = await destination().logs(batch({ resource: {}, records: [] }));
  assert.deepEqual(outcome, { kind: "ok" });
  assert.equal(fake.log.calls.length, 0);
});

test("settings that cannot work fail without connecting", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  const cases: [Record<string, unknown>, unknown, RegExp][] = [
    [{}, { outbound: true, domains: [], tcp: [], settings: [] }, /set server/],
    [
      {},
      { ...APPROVED, settings: [{ key: "server", network: "tcp", state: "pending" }] },
      /awaits approval/,
    ],
    [
      {},
      {
        ...APPROVED,
        settings: [{ key: "server", network: "tcp", state: "invalid", error: "bad port" }],
      },
      /names no usable server: bad port/,
    ],
    [{ facility: "kern" }, APPROVED, /facility/],
    [{ facility: "constructor" }, APPROVED, /facility/],
    [{ max_bytes: 100 }, APPROVED, /max_bytes must be 480 to 65536/],
    [{ max_bytes: 70000 }, APPROVED, /max_bytes/],
  ];
  for (const [config, network, message] of cases) {
    const outcome = await destination(config, network).logs(batch());
    assert.equal(outcome.kind, "failed");
    assert.match(String(outcome.value), message);
    const health = await destination(config, network).health();
    assert.equal(health.ok, false);
  }
  assert.equal(fake.log.calls.length, 0);
});

test("a batch in another encoding fails", async () => {
  const outcome = await destination().logs(batch(DOCUMENT, "otlpProtobuf"));
  assert.equal(outcome.kind, "failed");
});

test("connection failures map to retry or failed", async () => {
  const cases: [Parameters<typeof fakeConnect>[0], string][] = [
    [{ throwOnConnect: new Error("network_not_granted: logs.example:6514") }, "failed"],
    [{ rejectOpen: new Error("TLS handshake failed: certificate expired") }, "failed"],
    [{ rejectOpen: new Error("connection refused") }, "retry"],
    [{ failWrite: new Error("reset by peer") }, "retry"],
  ];
  for (const [behaviour, kind] of cases) {
    const fake = fakeConnect(behaviour);
    ObservabilityDestination.connect = fake.connect;
    const outcome = await destination().logs(batch());
    assert.equal(outcome.kind, kind, JSON.stringify(behaviour));
  }
});

test("health names the receiver without connecting", async () => {
  const fake = fakeConnect();
  ObservabilityDestination.connect = fake.connect;
  assert.deepEqual(await destination().health(), {
    ok: true,
    detail: "sends logs to logs.example:6514 over TLS",
  });
  const v6 = {
    ...APPROVED,
    settings: [
      { key: "server", network: "tcp", destination: "[2001:db8::1]:601", state: "approved" },
    ],
  };
  assert.deepEqual(await destination({ tls: false }, v6).health(), {
    ok: true,
    detail: "sends logs to [2001:db8::1]:601 over plain TCP",
  });
  assert.equal(fake.log.calls.length, 0);
});

test("describe names the plugin", async () => {
  const plugin = new Plugin({} as never, {} as never);
  assert.deepEqual(await plugin.describe(), { displayName: "Syslog" });
});
