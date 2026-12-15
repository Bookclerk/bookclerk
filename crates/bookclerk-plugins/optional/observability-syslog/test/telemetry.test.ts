/**
 * The shared records-destination helpers of `@bookclerk/cloud-telemetry`
 * (`destination`, `stream`, `http`) at their edges; the entrypoint tests
 * of the Loki, Splunk HEC, syslog and GELF guests cover the common paths.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import "./sdk.ts";
import { fakeConnect } from "./socket.ts";

const { SettingsError, basicAuth, endpointUrl, listSetting, splitHostPort } =
  await import("@bookclerk/cloud-telemetry/destination");
const { concat, connectFailure, sendStream } = await import("@bookclerk/cloud-telemetry/stream");
const { answerText, clip, failureMessage, httpOutcome } =
  await import("@bookclerk/cloud-telemetry/http");

test("splitHostPort takes names, IPv4 and bracketed IPv6", () => {
  assert.deepEqual(splitHostPort("logs.example:6514"), { hostname: "logs.example", port: 6514 });
  assert.deepEqual(splitHostPort("192.0.2.7:1"), { hostname: "192.0.2.7", port: 1 });
  assert.deepEqual(splitHostPort("[2001:db8::1]:65535"), { hostname: "2001:db8::1", port: 65535 });
  for (const bad of [
    "",
    "logs.example",
    ":6514",
    "logs.example:",
    "logs.example:0",
    "logs.example:65536",
    "logs.example:123456",
    "logs.example:+1",
    "2001:db8::1:6514",
    "[2001:db8::1:6514",
    "[evil.example]:6514",
    "a]b:6514",
  ]) {
    assert.throws(() => splitHostPort(bad), SettingsError, bad);
  }
});

test("endpointUrl adds the default path and refuses what cannot work", () => {
  assert.equal(endpointUrl("https://h.example", "url", "/p"), "https://h.example/p");
  assert.equal(endpointUrl("h.example:8088", "url", "/p"), "https://h.example:8088/p");
  assert.equal(endpointUrl(" http://h.example/x#frag ", "url", "/p"), "http://h.example/x");
  assert.throws(() => endpointUrl("ftp://h.example", "url", "/p"), /http:\/\/ or https:\/\//);
  assert.throws(() => endpointUrl("https://u:p@h.example", "url", "/p"), /user name or password/);
  assert.throws(() => endpointUrl("https://", "url", "/p"), /not a URL/);
});

test("listSetting and basicAuth", () => {
  assert.deepEqual(listSetting(undefined), []);
  assert.deepEqual(listSetting(" a, ,b ,"), ["a", "b"]);
  assert.equal(basicAuth("ü", "p:w"), `Basic ${Buffer.from("ü:p:w").toString("base64")}`);
});

test("concat joins in order", () => {
  const out = concat([new Uint8Array([1, 2]), new Uint8Array(), new Uint8Array([3])]);
  assert.deepEqual([...out], [1, 2, 3]);
  assert.equal(concat([]).length, 0);
});

test("connectFailure tells operator fixes from transient failures", () => {
  assert.equal(connectFailure(new Error("network_not_granted")).kind, "failed");
  assert.equal(connectFailure(new Error("certificate has expired")).kind, "failed");
  assert.equal(connectFailure("ECONNRESET").kind, "retry");
  assert.equal(
    connectFailure(new Error("TLS handshake failed: received fatal alert: HandshakeFailure")).kind,
    "failed",
  );
  assert.equal(
    connectFailure(new Error("TLS handshake failed: Connection reset by peer (os error 104)")).kind,
    "retry",
  );
  assert.equal(connectFailure(new Error("TLS handshake failed: tls handshake eof")).kind, "retry");
});

test("sendStream retries a connection that never opens", async () => {
  const fake = fakeConnect({ hangOpen: true });
  const outcome = await sendStream(
    fake.connect,
    { hostname: "h.example", port: 1, tls: false },
    new Uint8Array([1]),
    20,
  );
  assert.deepEqual(outcome, { kind: "retry", value: { message: "the connection took too long" } });
  assert.equal(fake.log.closed, 1);
});

test("sendStream passes on what it does not understand", async () => {
  const boom = new TypeError("bug");
  const connect = (() => ({
    opened: Promise.resolve(),
    writable: {
      getWriter: () => {
        throw boom;
      },
    },
    close: () => Promise.resolve(),
  })) as unknown as Parameters<typeof sendStream>[0];
  await assert.rejects(
    sendStream(connect, { hostname: "h", port: 1, tls: true }, new Uint8Array()),
    boom,
  );
});

test("answers read as one clipped line", () => {
  const answer = (status: number, body: string, retryAfter: string | null = null) => ({
    status,
    retryAfter,
    contentType: null,
    bytes: new TextEncoder().encode(body),
    complete: true,
  });
  assert.equal(answerText(answer(400, " a\n\tb\u0000\u0085c ")), "a b c");
  assert.equal(failureMessage(answer(418, "")), "HTTP 418");
  assert.deepEqual(httpOutcome(answer(429, "slow", "2"), 0), {
    kind: "retry",
    value: { retryAfterMs: 2000, message: "HTTP 429: slow" },
  });
  assert.deepEqual(httpOutcome(answer(302, ""), 0), { kind: "failed", value: "HTTP 302" });
  const long = clip("é".repeat(1000));
  assert.ok(new TextEncoder().encode(long).length <= 1024);
  assert.equal(long, "é".repeat(512));
});
