/** Unit tests for the run that contributes what was heard in books. */

import assert from "node:assert/strict";
import { test } from "node:test";

import { createTestKv, type TestKv } from "@bookclerk/plugin-sdk/testkit";

import {
  contributeHeard,
  heardOf,
  quantized,
  type HeardResult,
  type StoredVector,
} from "../src/heard.ts";
import { INTAKE_PATHS, IntakeFailure, MAX_HEARD } from "../src/intake.ts";
import { MAX_SKIPS, SETTLED_SECONDS, SKIPPED_SECONDS, WALK_MS } from "../src/walk.ts";
import { KEY, sha256, standin, type Standin } from "./support/intake.ts";
import { DIMS, floats, recording } from "./support/recording.ts";

/**
 * Runs once over a library that lists MAX_HEARD recordings a page.
 *
 * @param service - The catalog.
 * @param notes - The plugin's notes.
 * @param stored - The recordings.
 * @param stopped - Whether the host asked the run to stop.
 * @returns What the run did.
 */
function run(
  service: Standin,
  notes: TestKv,
  stored: readonly StoredVector[],
  stopped: () => boolean = () => false,
): Promise<HeardResult> {
  return contributeHeard({
    intake: service.intake,
    key: KEY,
    vectors: {
      list: async ({ cursor }) => {
        const at = Number(cursor ?? 0);
        const next = at + MAX_HEARD;
        return {
          vectors: stored.slice(at, next),
          ...(next < stored.length ? { cursor: String(next) } : {}),
        };
      },
    },
    notes,
    now: service.now,
    sleep: service.sleep,
    stopped,
  });
}

test("a recording is sent as its fingerprints and one byte a number", () => {
  const vector = floats([0.5, -0.5, 0.25, 0, -0.001]);
  assert.deepEqual([...(quantized(vector) ?? [])], [127, 129, 64, 0, 0]);
  const heard = heardOf(recording(1, { vector }));
  assert.deepEqual(heard, {
    files: [sha256("1/0", "base64url"), sha256("1/1", "base64url")],
    model: "bookclerk-a8m-1",
    format: 1,
    sampled: true,
    covered_ms: 1_920_000,
    vector: Buffer.from([127, 129, 64, 0, 0]).toString("base64"),
  });
  // Quantizing keeps where it points.
  const values = Array.from({ length: DIMS }, (_, i) => Math.sin(i * i));
  const bytes = Int8Array.from(quantized(floats(values)) ?? []);
  const dot = values.reduce((sum, value, i) => sum + value * (bytes[i] ?? 0), 0);
  assert.ok(dot / Math.hypot(...values) / Math.hypot(...bytes) > 0.9999);
});

test("an upload, another plugin's model and a vector that points nowhere stay home", () => {
  const { store: _, ...upload } = recording(1);
  assert.equal(heardOf(upload), undefined);
  assert.equal(heardOf(recording(1, { model: "@other/bookclerk-a8m-1" })), undefined);
  assert.equal(heardOf(recording(1, { files: [] })), undefined);
  assert.equal(heardOf(recording(1, { files: Array(2001).fill("00".repeat(32)) })), undefined);
  for (const values of [[], [0, 0], [1, NaN], [1, Infinity]])
    assert.equal(heardOf(recording(1, { vector: floats(values) })), undefined, String(values));
});

test("a first run registers and sends every vector once, and the next only what changed", async () => {
  const service = await standin();
  const notes = createTestKv({ now: service.now });
  const stored = Array.from({ length: MAX_HEARD + 1 }, (_, n) => recording(n));
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: MAX_HEARD + 1 });
  assert.deepEqual(
    service.taken.map(({ path, vectors }) => [path, vectors?.length ?? 0]),
    [
      [INTAKE_PATHS.keys, 0],
      [INTAKE_PATHS.heard, MAX_HEARD],
      [INTAKE_PATHS.heard, 1],
    ],
  );
  assert.deepEqual(await run(service, notes, stored), { end: "resting", sent: 0 });
  // The rest of a book was listened to.
  service.pass(WALK_MS);
  stored[3] = recording(3, { sampled: false, coveredMs: 36_000_000 });
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: 1 });
  assert.equal(service.taken.at(-1)?.vectors?.[0]?.sampled, false);
  service.pass(SETTLED_SECONDS * 1000);
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: MAX_HEARD + 1 });
});

test("two vectors of one recording are each sent once, not in turn every day", async () => {
  const service = await standin();
  const notes = createTestKv({ now: service.now });
  // One made by an older build of the model, and one of the same files under
  // another edition, on another page.
  const other = floats(Array.from({ length: DIMS }, (_, i) => Math.cos(i)));
  const stored = [
    recording(1),
    recording(1, { revision: "r2", vector: other }),
    ...Array.from({ length: MAX_HEARD }, (_, n) => recording(n + 2)),
    recording(1, { editionId: "twin", sampled: false }),
  ];
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: stored.length });
  for (const _ of [1, 2]) {
    service.pass(WALK_MS);
    assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: 0 });
  }
});

test("one there is no room for is sent again in a week, the rest in ninety days", async () => {
  let answers: string[] | undefined = ["later", "known", "refused"];
  const service = await standin(() => (answers ? Response.json({ answers }) : undefined));
  service.keys.add(KEY);
  const notes = createTestKv({ now: service.now });
  const stored = [recording(1), recording(2), recording(3)];
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: 3 });
  answers = undefined;
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: 0 });
  service.pass(SKIPPED_SECONDS * 1000);
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: 1 });
  assert.deepEqual(service.taken[0]?.vectors, [heardOf(recording(1))]);
});

test("a vector the catalog does not understand holds no other back", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const notes = createTestKv({ now: service.now });
  const stored = Array.from({ length: 9 }, (_, n) => recording(n));
  const { intake } = service;
  const hear = intake.hear.bind(intake);
  const odd = heardOf(recording(4))?.vector;
  intake.hear = (vectors) =>
    vectors.some(({ vector }) => vector === odd)
      ? Promise.reject(new IntakeFailure("rejected", "odd vector"))
      : hear(vectors);
  assert.deepEqual(await run(service, notes, stored), { end: "walked", sent: 8, skipped: 1 });
  intake.hear = () => Promise.reject(new IntakeFailure("rejected", "another language"));
  stored.push(...Array.from({ length: MAX_SKIPS + 2 }, (_, n) => recording(20 + n)));
  service.pass(WALK_MS);
  assert.deepEqual(await run(service, notes, stored), {
    end: "rejected",
    sent: 0,
    skipped: MAX_SKIPS,
  });
});

test("a run ends at the host's word and when the catalog is closed", async () => {
  const service = await standin();
  service.keys.add(KEY);
  const notes = createTestKv({ now: service.now });
  const stored = Array.from({ length: MAX_HEARD + 1 }, (_, n) => recording(n));
  assert.deepEqual(await run(service, notes, stored, () => service.taken.length > 0), {
    end: "paused",
    sent: MAX_HEARD,
  });
  const closed = await standin(() => new Response("", { status: 503 }));
  assert.deepEqual(await run(closed, createTestKv({ now: closed.now }), stored), {
    end: "closed",
    sent: 0,
  });
});
