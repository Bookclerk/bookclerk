import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const T = await import(join(root, "../dist/tail.js"));
const { MAX_OBSERVABILITY_BATCH_BYTES } = await import(join(root, "../dist/abi.js"));

const fixture = JSON.parse(
  readFileSync(
    join(root, "../../../crates/bookclerk-plugin-abi/fixtures/observability/tail-items.json"),
    "utf8",
  ),
);
const bytes = (value) => new TextEncoder().encode(JSON.stringify(value));

// The shared cases: every SDK reads the same bodies alike.
for (const c of fixture.valid) {
  assert.deepEqual(T.parseTailItems(bytes(c.body)), c.items, c.name);
}
for (const c of fixture.invalid) {
  assert.throws(() => T.parseTailItems(bytes(c.body)), /^Error: tail: /, c.name);
}

// Bodies that are not JSON, or larger than a batch, are refused.
assert.throws(() => T.parseTailItems(new TextEncoder().encode("[")), /not JSON/);
assert.throws(
  () => T.parseTailItems(new Uint8Array(MAX_OBSERVABILITY_BATCH_BYTES + 1)),
  /larger than a batch/,
);
assert.equal(T.TAIL_HOST_SCRIPT_NAME, "bookclerkd");
console.log("tail: ok");
