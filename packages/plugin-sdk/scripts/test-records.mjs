import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const R = await import(join(root, "../dist/records.js"));
const { MAX_OBSERVABILITY_BATCH_BYTES } = await import(join(root, "../dist/abi.js"));

const fixture = JSON.parse(
  readFileSync(
    join(root, "../../../crates/bookclerk-plugin-abi/fixtures/observability/records-formats.json"),
    "utf8",
  ),
);
const bytes = (value) => new TextEncoder().encode(JSON.stringify(value));

// The shared cases: every SDK formats the same documents alike.
for (const c of fixture.cases) {
  const doc = R.parseRecords(bytes(c.document));
  assert.deepEqual(R.lokiPush(doc, c.options.loki), c.expected.loki, c.name);
  assert.deepEqual(R.hecEvents(doc, c.options.hec), c.expected.hec, c.name);
  assert.deepEqual(
    doc.records.map((r) => R.syslogLine(r, doc.resource, c.options.syslog)),
    c.expected.syslog,
    c.name,
  );
  assert.deepEqual(
    doc.records.map((r) => R.gelfMessage(r, doc.resource, c.options.gelf)),
    c.expected.gelf,
    c.name,
  );
}

// A body that is not a records document is refused.
const record = fixture.cases[0].document.records[0];
for (const bad of [
  new TextEncoder().encode("not json"),
  bytes([]),
  bytes({ resource: [], records: [] }),
  bytes({ resource: {}, records: {} }),
  bytes({ resource: {}, records: [{ ...record, timeUnixNano: 5 }] }),
  bytes({ resource: {}, records: [{ ...record, timeUnixNano: "-1" }] }),
  bytes({ resource: {}, records: [{ ...record, timeUnixNano: "18446744073709551616" }] }),
  bytes({ resource: {}, records: [{ ...record, severityNumber: 1.5 }] }),
  bytes({ resource: {}, records: [{ ...record, attributes: [] }] }),
  bytes({ resource: {}, records: [{ ...record, traceId: 1 }] }),
  bytes({ resource: {}, records: [{ ...record, scope: null }] }),
  new Uint8Array(MAX_OBSERVABILITY_BATCH_BYTES + 1),
]) {
  assert.throws(() => R.parseRecords(bad), /records:/);
}
const { body: _body, ...bodiless } = record;
assert.throws(() => R.parseRecords(bytes({ resource: {}, records: [bodiless] })), /body/);

// Framing counts bytes, not characters.
assert.deepEqual(
  new TextDecoder().decode(R.syslogFrame("é ok")),
  "5 é ok",
);
assert.equal(R.hecBody([{ a: 1 }, { b: 2 }]), '{"a":1}\n{"b":2}');

// Out-of-range options are refused.
const doc = R.parseRecords(bytes(fixture.cases[0].document));
assert.throws(() => R.syslogLine(doc.records[0], {}, { facility: 24 }), RangeError);
assert.throws(() => R.syslogLine(doc.records[0], {}, { maxBytes: 100 }), RangeError);

// Structured data that cannot fit is left out; the message never passes the limit.
const wide = {
  ...record,
  attributes: Object.fromEntries(
    Array.from({ length: 40 }, (_, n) => [`k${n}`, "v".repeat(20)]),
  ),
};
const line = R.syslogLine(wide, {}, { maxBytes: 480 });
assert.match(line, /^<\d+>1 \S+ - - - - - /);
assert.ok(new TextEncoder().encode(line).length <= 480);

// Severity mapping and names.
assert.deepEqual(
  [0, 1, 5, 9, 13, 17, 21, 24].map(R.syslogSeverity),
  [6, 7, 7, 6, 4, 3, 2, 2],
);
assert.equal(R.lokiLabelName("9.x-y"), "_9_x_y");
assert.equal(R.lokiLabelName(""), "_");
assert.equal(R.gelfFieldName("id"), "_id_");
assert.equal(R.syslogSdName(""), "_");
assert.equal(R.syslogTimestamp(0n), "1970-01-01T00:00:00.000000Z");

console.log("records ok");
