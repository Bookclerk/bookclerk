// Wikidata import job statuses: seed corpus replay and seeded mutation
// fuzzing.
//
// The job runs over untrusted dump bytes in its Container, so the Worker
// object treats each /status reply as untrusted (fuzzing ADR decision 6).
// parseJobStatus must accept exactly the replies an independent check
// accepts and return the same state, generation and error.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";
import { parseJobStatus } from "./wikidata-job-protocol.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  "[",
  "]",
  ":",
  "null",
  "1",
  '"idle"',
  '"done"',
  '"running"',
  '"failed"',
  '"error"',
  '"generation"',
  "A",
  "_",
  "x".repeat(41),
  "y".repeat(2100),
];

/**
 * The independent check.
 *
 * @param value - Parsed JSON.
 * @returns The status the parser must give, or undefined.
 */
function oracle(value: unknown): unknown {
  if (Object.prototype.toString.call(value) !== "[object Object]") return undefined;
  const v = value as Record<string, unknown>;
  if (v["state"] === "idle") return { state: "idle" };
  const g = v["generation"];
  if (typeof g !== "string" || g.length < 1 || g.length > 40) return undefined;
  for (const c of g) if (!"abcdefghijklmnopqrstuvwxyz0123456789-".includes(c)) return undefined;
  if (v["state"] === "running" || v["state"] === "done")
    return { state: v["state"], generation: g };
  if (v["state"] === "failed" && typeof v["error"] === "string")
    return { state: "failed", generation: g, error: v["error"].substring(0, 2000) };
  return undefined;
}

/**
 * Checks one reply.
 *
 * @param text - The reply body.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  assert.deepEqual(parseJobStatus(value), oracle(value), label);
}

describe("parseJobStatus fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("wikidata_job_status")) {
      assert.ok(parseJobStatus(JSON.parse(text)) !== undefined, `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("wikidata_job_status");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
