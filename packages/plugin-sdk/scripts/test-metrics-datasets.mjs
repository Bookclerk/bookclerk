import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "../dist");

const { metricsDatasetBinding, metricsWriteBodies, wireDataPoint, METRICS_WRITE_CHUNK_BYTES } =
  await import(join(dist, "metrics-datasets.js"));
const { MAX_DATA_POINTS_PER_INVOCATION } = await import(join(dist, "abi.js"));

/**
 * Asserts `fn` throws a `PluginError` carrying `code`.
 *
 * @param {() => unknown} fn - The call.
 * @param {string} code - Expected wire code.
 */
function throwsWith(fn, code) {
  assert.throws(fn, (err) => err.code === code);
}

// Strings, null and bytes take their wire forms.
{
  const wire = wireDataPoint({
    blobs: ["libro", null, new Uint8Array([0xab, 0xcd]).buffer],
    doubles: [1.5, 2],
    indexes: ["acct"],
  });
  assert.deepEqual(wire, {
    blobs: ["libro", null, { b64: "q80=" }],
    doubles: [1.5, 2],
    indexes: ["acct"],
  });
  assert.deepEqual(wireDataPoint(undefined), { blobs: [], doubles: [], indexes: [] });
}

// Every per-point limit throws `invalid_params`.
{
  throwsWith(() => wireDataPoint({ blobs: Array(21).fill("x") }), "invalid_params");
  throwsWith(() => wireDataPoint({ doubles: Array(21).fill(1) }), "invalid_params");
  throwsWith(() => wireDataPoint({ indexes: ["a", "b"] }), "invalid_params");
  throwsWith(() => wireDataPoint({ doubles: [Number.NaN] }), "invalid_params");
  throwsWith(() => wireDataPoint({ doubles: ["1"] }), "invalid_params");
  throwsWith(() => wireDataPoint({ blobs: ["x".repeat(16 * 1024 + 1)] }), "invalid_params");
  throwsWith(() => wireDataPoint({ indexes: ["x".repeat(97)] }), "invalid_params");
  throwsWith(() => wireDataPoint({ blobs: [42] }), "invalid_params");
}

// Large writes split into bodies of about a mebibyte.
{
  const point = wireDataPoint({ blobs: ["x".repeat(16 * 1024 - 1)] });
  const bodies = metricsWriteBodies(Array(200).fill(point));
  assert.ok(bodies.length > 1);
  let total = 0;
  for (const body of bodies) {
    assert.ok(body.length <= METRICS_WRITE_CHUNK_BYTES + 32 * 1024);
    total += JSON.parse(body).points.length;
  }
  assert.equal(total, 200);
  assert.deepEqual(metricsWriteBodies([]), []);
}

// Writes buffer, send once the task yields, share one per-invocation budget
// and keep the invocation alive.
{
  const sent = [];
  const waited = [];
  const budget = { written: 0 };
  const send = async (points) => {
    sent.push(points);
  };
  const first = metricsDatasetBinding(send, budget, (p) => waited.push(p));
  const second = metricsDatasetBinding(send, budget, (p) => waited.push(p));
  first.writeDataPoint({ doubles: [1] });
  first.writeDataPoint({ doubles: [2] });
  assert.equal(sent.length, 0);
  await Promise.all(waited);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].length, 2);
  for (let i = 2; i < MAX_DATA_POINTS_PER_INVOCATION; i += 1) second.writeDataPoint({});
  throwsWith(() => first.writeDataPoint({}), "limit_exceeded");
  await Promise.all(waited);
  assert.equal(sent.flat().length, MAX_DATA_POINTS_PER_INVOCATION);
}

// A failed send never fails the handler.
{
  const waited = [];
  const binding = metricsDatasetBinding(
    async () => {
      throw new Error("down");
    },
    { written: 0 },
    (p) => waited.push(p),
  );
  const warn = console.warn;
  console.warn = () => {};
  binding.writeDataPoint({ doubles: [1] });
  await Promise.all(waited);
  console.warn = warn;
}

console.log("metrics datasets ok");
