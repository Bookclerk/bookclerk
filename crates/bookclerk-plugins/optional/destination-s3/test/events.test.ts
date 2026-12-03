/**
 * The edges of the notification readers the fuzz targets reach only by
 * chance: EventBridge detail types the feed ignores or does not know, keys
 * that can't be storage keys, and messages over their limits.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  EventParseError,
  MAX_EVENT_KEY_BYTES,
  MAX_EVENT_MESSAGE_BYTES,
  MAX_EVENT_RECORDS,
  MAX_RECEIVE_REPLY_BYTES,
  ReceiveReplyError,
  parseReceiveReply,
  parseS3Event,
} from "../src/s3-events.ts";

/** The destination every message here is read for. */
const SCOPE = { bucket: "books", prefix: "" };

/** JSON text as message bytes. */
function bytes(value: unknown): Uint8Array {
  return new TextEncoder().encode(JSON.stringify(value));
}

/** An EventBridge event for `key` in the destination's bucket. */
function bridge(detailType: string, key: string): Uint8Array {
  return bytes({
    "detail-type": detailType,
    source: "aws.s3",
    time: "2026-11-30T08:00:00Z",
    detail: { bucket: { name: "books" }, object: { key, size: 1, etag: "e" } },
  });
}

/** An S3 notification with `count` records for `key`. */
function records(key: string, count = 1): Uint8Array {
  const record = {
    eventName: "ObjectCreated:Put",
    eventTime: "2026-11-30T08:00:00Z",
    s3: { bucket: { name: "books" }, object: { key, size: 1, eTag: "e" } },
  };
  return bytes({ Records: Array.from({ length: count }, () => record) });
}

/** Asserts `run` throws an `EventParseError` of `kind`. */
function refuses(run: () => unknown, kind: string): void {
  assert.throws(run, (err: unknown) => err instanceof EventParseError && err.kind === kind);
}

test("EventBridge tag, ACL, class and restore events change nothing", () => {
  for (const type of [
    "Object Tags Added",
    "Object Tags Deleted",
    "Object ACL Updated",
    "Object Storage Class Changed",
    "Object Access Tier Changed",
    "Object Restore Initiated",
    "Object Restore Expired",
  ]) {
    assert.deepEqual(parseS3Event(bridge(type, "a.m4b"), SCOPE), [], type);
  }
});

test("an EventBridge type the feed does not know marks the key changed", () => {
  const [event] = parseS3Event(bridge("Object Restore Completed", "a.m4b"), SCOPE);
  assert.equal(event?.change.kind, "changed");
});

test("an EventBridge key with NUL or over the limit is refused", () => {
  refuses(() => parseS3Event(bridge("Object Created", "a\0b"), SCOPE), "bad_key");
  refuses(
    () => parseS3Event(bridge("Object Created", "k".repeat(MAX_EVENT_KEY_BYTES + 1)), SCOPE),
    "bad_key",
  );
});

test("a list in place of a nested object is refused", () => {
  // A deserializer that maps struct fields in order would read
  // `["library/a", 3]` as `{key, size}`; the format allows only objects.
  const record = (s3: unknown) => bytes({ Records: [{ eventName: "ObjectCreated:Put", s3 }] });
  refuses(() => parseS3Event(record(["books", { key: "a", size: 1 }]), SCOPE), "malformed");
  refuses(
    () => parseS3Event(record({ bucket: ["books"], object: { key: "a" } }), SCOPE),
    "malformed",
  );
  refuses(
    () => parseS3Event(record({ bucket: { name: "books" }, object: ["a", 1] }), SCOPE),
    "malformed",
  );
  const event = (detail: unknown) =>
    bytes({ "detail-type": "Object Created", source: "aws.s3", detail });
  refuses(() => parseS3Event(event([{ name: "books" }, { key: "a" }]), SCOPE), "malformed");
  refuses(
    () => parseS3Event(event({ bucket: { name: "books" }, object: ["a", 1] }), SCOPE),
    "malformed",
  );
});

test("a record key that is not UTF-8 is refused", () => {
  refuses(() => parseS3Event(records("bad%FFkey"), SCOPE), "bad_key");
});

test("a message past the record or size limit is refused", () => {
  refuses(() => parseS3Event(records("a.m4b", MAX_EVENT_RECORDS + 1), SCOPE), "too_many_records");
  refuses(() => parseS3Event(new Uint8Array(MAX_EVENT_MESSAGE_BYTES + 1), SCOPE), "too_large");
});

test("a receive reply over its limit is refused before it is read", () => {
  assert.throws(
    () => parseReceiveReply(new Uint8Array(MAX_RECEIVE_REPLY_BYTES + 1)),
    (err: unknown) => err instanceof ReceiveReplyError && err.kind === "too_large",
  );
});
