import assert from "node:assert/strict";
import { gunzipSync } from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "../dist");

const {
  otlpOutcome,
  outcomeFromOtlpResponse,
  outcomeFromNetworkError,
  parseRetryAfter,
  parsePartialSuccess,
  gzip,
} = await import(join(dist, "otlp.js"));
const { MAX_OBSERVABILITY_MESSAGE_BYTES, MAX_OBSERVABILITY_RETRY_AFTER_MS } = await import(
  join(dist, "abi.js")
);

const empty = new Uint8Array();
const json = (value) => new TextEncoder().encode(JSON.stringify(value));

/**
 * Encodes one protobuf varint.
 *
 * @param {number} n - The value.
 * @returns {number[]} The bytes.
 */
function varint(n) {
  const out = [];
  let v = BigInt(n);
  do {
    let byte = Number(v & 0x7fn);
    v >>= 7n;
    if (v > 0n) byte |= 0x80;
    out.push(byte);
  } while (v > 0n);
  return out;
}

/**
 * Encodes a protobuf export response with a partial success.
 *
 * @param {number} rejected - Rejected count.
 * @param {string} message - Error message.
 * @returns {Uint8Array} The bytes.
 */
function protobufResponse(rejected, message) {
  const text = [...new TextEncoder().encode(message)];
  const inner = [0x08, ...varint(rejected), 0x12, ...varint(text.length), ...text];
  return new Uint8Array([0x0a, ...varint(inner.length), ...inner]);
}

// 2xx with no body, or an empty partial success, is ok.
assert.deepEqual(otlpOutcome(200, null, "application/x-protobuf", empty), { kind: "ok" });
assert.deepEqual(otlpOutcome(200, null, "application/json", json({})), { kind: "ok" });
assert.deepEqual(otlpOutcome(204, null, null, empty), { kind: "ok" });

// A warning (no rejected records) is still ok.
assert.deepEqual(
  otlpOutcome(
    200,
    null,
    "application/json",
    json({ partialSuccess: { errorMessage: "slow down" } }),
  ),
  { kind: "ok" },
);

// JSON partial success for each signal; int64 counts are strings in OTLP JSON.
for (const key of ["rejectedLogRecords", "rejectedSpans", "rejectedDataPoints"]) {
  assert.deepEqual(
    otlpOutcome(
      200,
      null,
      "application/json; charset=utf-8",
      json({ partialSuccess: { [key]: "3", errorMessage: "bad" } }),
    ),
    { kind: "partial", value: { rejectedRecords: 3, message: "bad" } },
  );
}

// Protobuf partial success.
assert.deepEqual(otlpOutcome(200, null, "application/x-protobuf", protobufResponse(7, "too old")), {
  kind: "partial",
  value: { rejectedRecords: 7, message: "too old" },
});
assert.deepEqual(otlpOutcome(200, null, "application/x-protobuf", protobufResponse(300, "")), {
  kind: "partial",
  value: { rejectedRecords: 300, message: undefined },
});

// A malformed 200 body means the batch was taken.
assert.deepEqual(otlpOutcome(200, null, "application/x-protobuf", new Uint8Array([0x0a, 0x7f])), {
  kind: "ok",
});
assert.deepEqual(otlpOutcome(200, null, "application/json", new TextEncoder().encode("{")), {
  kind: "ok",
});
assert.equal(parsePartialSuccess("application/x-protobuf", new Uint8Array([0xff])), null);

// Retryable statuses honour Retry-After.
for (const status of [408, 429, 502, 503, 504]) {
  const outcome = otlpOutcome(status, "2", null, empty);
  assert.equal(outcome.kind, "retry");
  assert.equal(outcome.value.retryAfterMs, 2000);
  assert.equal(outcome.value.message, `HTTP ${status}`);
}
assert.deepEqual(otlpOutcome(503, null, null, empty), {
  kind: "retry",
  value: { retryAfterMs: undefined, message: "HTTP 503" },
});

// Everything else fails for good, with the receiver's message.
assert.deepEqual(
  otlpOutcome(400, null, "application/json", json({ code: 3, message: "bad payload" })),
  {
    kind: "failed",
    value: "HTTP 400: bad payload",
  },
);
assert.deepEqual(otlpOutcome(401, null, "text/plain", new TextEncoder().encode("no key\n")), {
  kind: "failed",
  value: "HTTP 401: no key",
});
const status = new Uint8Array([0x08, 0x10, 0x12, 0x04, ...new TextEncoder().encode("nope")]);
assert.deepEqual(otlpOutcome(403, null, "application/x-protobuf", status), {
  kind: "failed",
  value: "HTTP 403: nope",
});
assert.deepEqual(otlpOutcome(500, null, "application/octet-stream", new Uint8Array([1, 2])), {
  kind: "failed",
  value: "HTTP 500",
});

// Messages are cut to the ABI limit on a character boundary.
const long = otlpOutcome(400, null, "text/plain", new TextEncoder().encode("é".repeat(2000)));
assert.ok(new TextEncoder().encode(long.value).length <= MAX_OBSERVABILITY_MESSAGE_BYTES);
assert.ok(!long.value.includes("�"));

// Retry-After forms.
const now = Date.parse("2026-12-08T00:00:00Z");
assert.equal(parseRetryAfter(null, now), undefined);
assert.equal(parseRetryAfter("", now), undefined);
assert.equal(parseRetryAfter("soon", now), undefined);
assert.equal(parseRetryAfter("0", now), 0);
assert.equal(parseRetryAfter("Tue, 08 Dec 2026 00:00:30 GMT", now), 30000);
assert.equal(parseRetryAfter("Mon, 07 Dec 2026 00:00:00 GMT", now), 0);
assert.equal(parseRetryAfter("99999", now), MAX_OBSERVABILITY_RETRY_AFTER_MS);
assert.equal(parseRetryAfter("9".repeat(400), now), MAX_OBSERVABILITY_RETRY_AFTER_MS);

// The fetch wrapper reads headers and body.
assert.deepEqual(
  await outcomeFromOtlpResponse(
    new Response(null, { status: 429, headers: { "retry-after": "5" } }),
  ),
  { kind: "retry", value: { retryAfterMs: 5000, message: "HTTP 429" } },
);
assert.deepEqual(outcomeFromNetworkError(new TypeError("fetch failed")), {
  kind: "retry",
  value: { message: "network: fetch failed" },
});

// gzip round-trips.
const payload = new TextEncoder().encode("resourceLogs".repeat(100));
assert.deepEqual(new Uint8Array(gunzipSync(await gzip(payload))), payload);

// Random bytes never throw.
for (let i = 0; i < 2000; i++) {
  const bytes = new Uint8Array(Math.floor(Math.random() * 64));
  for (let j = 0; j < bytes.length; j++) bytes[j] = Math.floor(Math.random() * 256);
  for (const type of ["application/x-protobuf", "application/json", "text/plain"]) {
    const ok = otlpOutcome(200, null, type, bytes);
    assert.ok(ok.kind === "ok" || ok.kind === "partial");
    assert.equal(otlpOutcome(400, null, type, bytes).kind, "failed");
  }
}

console.log("otlp helpers ok");
