import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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

// --- Shared vectors: the `otlp_response` fuzz corpus ---------------------
// `fixtures/otlp-response-vectors.json` holds every seed of the Rust fuzz
// target with the Rust SDK's outcome (`otlp_response_vectors_are_current`
// in bookclerk-plugin-sdk writes it). This reader gives the same outcome.
const vectors = JSON.parse(readFileSync(join(root, "fixtures/otlp-response-vectors.json"), "utf8"));
assert.ok(vectors.length >= 30, "otlp-response-vectors.json is incomplete");
const fromHex = (hex) => new Uint8Array(hex.match(/../g)?.map((b) => parseInt(b, 16)) ?? []);
// Drops the keys an outcome leaves undefined, as the Rust JSON omits them.
const plain = (outcome) => JSON.parse(JSON.stringify(outcome));
for (const v of vectors) {
  const got = otlpOutcome(v.status, v.retryAfter, v.contentType, fromHex(v.bodyHex), v.nowMs);
  assert.deepEqual(plain(got), v.outcome, v.seed);
}

// The fuzzer runs against the Rust reader; this sweep derives mutants of
// every seed with a seeded generator (a flipped byte, a truncation, an
// inserted byte, a duplicated slice) and holds the outcome's bounds.
const RETRYABLE = new Set([408, 429, 502, 503, 504]);
const encoder = new TextEncoder();
/**
 * A small seeded generator (mulberry32), so every run sees the same mutants.
 *
 * @param {number} seed - The seed.
 * @returns {() => number} Numbers in [0, 1).
 */
function generator(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
/**
 * One mutant of a body.
 *
 * @param {Uint8Array} body - The seed's body.
 * @param {() => number} rand - The generator.
 * @returns {Uint8Array} The mutant.
 */
function mutate(body, rand) {
  const bytes = [...body];
  const at = Math.floor(rand() * (bytes.length + 1));
  switch (Math.floor(rand() * 4)) {
    case 0:
      if (bytes.length > 0) bytes[at % bytes.length] ^= 1 << Math.floor(rand() * 8);
      break;
    case 1:
      bytes.length = at;
      break;
    case 2:
      bytes.splice(at, 0, Math.floor(rand() * 256));
      break;
    default:
      bytes.splice(at, 0, ...bytes.slice(at, at + 1 + Math.floor(rand() * 8)));
  }
  return new Uint8Array(bytes);
}
const rand = generator(0x07e1);
let mutants = 0;
const partials = { count: 0 };
for (const v of vectors) {
  for (let i = 0; i < 32; i++) {
    const body = mutate(fromHex(v.bodyHex), rand);
    const got = otlpOutcome(v.status, v.retryAfter, v.contentType, body, v.nowMs);
    mutants += 1;
    const ok2xx = v.status >= 200 && v.status < 300;
    const message = got.kind === "failed" ? got.value : got.value?.message;
    if (message !== undefined) {
      assert.ok(encoder.encode(message).length <= MAX_OBSERVABILITY_MESSAGE_BYTES, v.seed);
    }
    if (got.kind === "ok") assert.ok(ok2xx, v.seed);
    else if (got.kind === "partial") {
      partials.count += 1;
      assert.ok(ok2xx, v.seed);
      assert.ok(Number.isSafeInteger(got.value.rejectedRecords) && got.value.rejectedRecords > 0);
    } else if (got.kind === "retry") {
      assert.ok(RETRYABLE.has(v.status), v.seed);
      assert.ok(message.startsWith(`HTTP ${v.status}`));
      const ms = got.value.retryAfterMs;
      assert.ok(ms === undefined || (ms >= 0 && ms <= MAX_OBSERVABILITY_RETRY_AFTER_MS));
    } else {
      assert.equal(got.kind, "failed", v.seed);
      assert.ok(!ok2xx && !RETRYABLE.has(v.status), v.seed);
      assert.ok(message.startsWith(`HTTP ${v.status}`));
    }
  }
}
assert.ok(mutants >= 32 * 30);
assert.ok(partials.count > 0, "some mutants still read as partial (the sweep is not all noise)");

console.log("otlp helpers ok");
