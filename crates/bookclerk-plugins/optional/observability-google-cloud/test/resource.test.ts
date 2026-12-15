/** Adding resource attributes to a host-encoded export request. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { ProtobufError, withResourceAttributes } from "@bookclerk/cloud-telemetry/resource";
import { attribute, decode, encode, resourceAttributes } from "./proto.ts";

/** A `ResourceLogs`-shaped entry: a resource and one opaque scope entry. */
function entry(attributes: [string, string][]): Uint8Array {
  return encode([
    [1, encode(attributes.map(([k, v]) => [1, attribute(k, v)]))],
    [2, encode([[3, "scope payload"]])],
  ]);
}

test("missing attributes are added to every resource and the rest is kept", () => {
  const body = encode([
    [1, entry([["service.name", "bookclerkd"]])],
    [
      1,
      entry([
        ["service.name", "bookclerkd"],
        ["gcp.project_id", "own-project"],
      ]),
    ],
  ]);
  const out = withResourceAttributes(body, [
    ["gcp.project_id", "my-project"],
    ["cloud.region", "global"],
  ]);
  assert.deepEqual(resourceAttributes(out), [
    [
      ["service.name", "bookclerkd"],
      ["gcp.project_id", "my-project"],
      ["cloud.region", "global"],
    ],
    [
      ["service.name", "bookclerkd"],
      ["gcp.project_id", "own-project"],
      ["cloud.region", "global"],
    ],
  ]);
  // The scope entries are untouched.
  for (const [, resourceEntry] of decode(out)) {
    const scopes = decode(resourceEntry).filter(([n]) => n === 2);
    assert.equal(scopes.length, 1);
    assert.deepEqual(decode(scopes[0]![1]), [[3, new TextEncoder().encode("scope payload")]]);
  }
});

test("an entry without a resource gets one", () => {
  const body = encode([[1, encode([[2, "scope"]])]]);
  assert.deepEqual(resourceAttributes(withResourceAttributes(body, [["a", "b"]])), [[["a", "b"]]]);
});

test("nothing to add returns the body itself", () => {
  const body = encode([[1, entry([["a", "b"]])]]);
  assert.equal(withResourceAttributes(body, [["a", "c"]]), body);
  const empty = new Uint8Array();
  assert.equal(withResourceAttributes(empty, [["a", "b"]]), empty);
});

test("other fields and wire types pass through", () => {
  // Field 2 (varint), field 3 (fixed64), field 4 (fixed32) at the top.
  const other = new Uint8Array([0x10, 0x96, 0x01, 0x19, 1, 2, 3, 4, 5, 6, 7, 8, 0x25, 1, 2, 3, 4]);
  const body = new Uint8Array([...other, ...encode([[1, entry([])]])]);
  const out = withResourceAttributes(body, [["k", "v"]]);
  assert.deepEqual(out.subarray(0, other.length), other);
  assert.deepEqual(resourceAttributes(out), [[["k", "v"]]]);
});

test("long values get multi-byte lengths", () => {
  const value = "x".repeat(300);
  const out = withResourceAttributes(encode([[1, entry([])]]), [["k", value]]);
  assert.deepEqual(resourceAttributes(out), [[["k", value]]]);
});

test("a body that does not parse is refused", () => {
  for (const bad of [
    new Uint8Array([0x0a, 0x05, 1]), // runs off the end
    new Uint8Array([0x0b]), // wire type 3
    new Uint8Array([0x00]), // field 0
    new Uint8Array([0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]), // too long
    new Uint8Array([0x08, 0x80]), // truncated varint
    new Uint8Array(Array(11).fill(0x80)), // varint past ten bytes
  ]) {
    assert.throws(() => withResourceAttributes(bad, [["k", "v"]]), ProtobufError, String(bad));
  }
  // A resource whose attributes do not parse.
  assert.throws(
    () =>
      withResourceAttributes(encode([[1, encode([[1, new Uint8Array([0x0a, 9])]])]]), [["k", "v"]]),
    ProtobufError,
  );
});
