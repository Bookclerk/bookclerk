// Content vectors: seed corpus replay and seeded mutation fuzzing.
//
// The body is untrusted input (fuzzing ADR decision 6): what two of them
// agree on is published to every library. Every vector parseContentRequest
// accepts must pass an independent reading of the format's limits and hold
// the numbers the body wrote; one that fails is refused by itself, in its
// place; a body built only from plainly valid values is accepted whole.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  CONTENT_SPACES,
  copyKey,
  fileKey,
  likeness,
  MAX_CONTENT_BODY,
  MAX_CONTENT_VECTORS,
  MAX_COVERED_MS,
  parseContentRequest,
  spaceName,
  type ContentVector,
} from "./content-vector.ts";
import { MAX_PARTS } from "./fingerprint-offer.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "0",
  "-",
  "=",
  "A",
  "_",
  "null",
  "true",
  "1.5",
  '"sampled": true,',
  '"covered_ms": 0,',
  '"format": 1,',
  '"model": "toString",',
  '"text": "x",',
  `"${"A".repeat(43)}",`,
];

/** One entry as a body writes it. */
interface Written {
  /** The files' digests. */
  readonly files: string[];
  /** The model's id. */
  readonly model: string;
  /** The text format. */
  readonly format: number;
  /** Whether it is of samples. */
  readonly sampled: boolean;
  /** Milliseconds listened to. */
  readonly covered_ms: number;
  /** The vector, base64. */
  readonly vector: string;
}

/**
 * Checks an accepted vector against the entry it came from, without the
 * parser's help.
 *
 * @param of - The vector.
 * @param raw - The entry.
 * @param label - Name for failure messages.
 */
function checkVector(of: ContentVector, raw: Written, label: string): void {
  assert.deepEqual(
    Object.keys(raw).sort(),
    ["covered_ms", "files", "format", "model", "sampled", "vector"],
    label,
  );
  assert.ok(of.files.length >= 1 && of.files.length <= MAX_PARTS, `${label}: files`);
  assert.deepEqual(of.files, raw.files, `${label}: files in order`);
  for (const digest of of.files)
    assert.equal(Buffer.from(digest, "base64url").toString("base64url"), digest, label);
  assert.ok(
    of.files.every((digest) => Buffer.from(digest, "base64url").length === 32),
    `${label}: SHA-256`,
  );
  const space = CONTENT_SPACES.find((s) => spaceName(s) === of.space);
  assert.ok(space !== undefined, `${label}: a space the catalog takes`);
  assert.deepEqual([space.model, space.format], [raw.model, raw.format], label);
  const bytes = Buffer.from(raw.vector, "base64");
  assert.equal(bytes.toString("base64"), raw.vector, `${label}: one spelling`);
  assert.equal(bytes.length, space.dims, `${label}: dimensions`);
  assert.deepEqual(
    [...of.vector],
    [...bytes].map((b) => (b > 127 ? b - 256 : b)),
    `${label}: numbers`,
  );
  assert.ok(Math.min(...of.vector) >= -127, `${label}: symmetric`);
  assert.ok(Math.abs(likeness(of.vector, of.vector) - 1) < 1e-9, `${label}: points somewhere`);
  assert.equal(of.sampled, raw.sampled, label);
  assert.equal(of.coveredMs, raw.covered_ms, label);
  assert.ok(Number.isInteger(of.coveredMs) && of.coveredMs >= 1 && of.coveredMs <= MAX_COVERED_MS);
}

/**
 * Parses a body and checks whatever it accepts.
 *
 * @param body - The body.
 * @param label - Name for failure messages.
 * @returns How many of its vectors were accepted; 0 for a refused body.
 */
function check(body: string, label: string): number {
  const parsed = parseContentRequest(body);
  if (!parsed.ok) return 0;
  assert.ok(body.length <= MAX_CONTENT_BODY, `${label}: within the cap`);
  const listed = (JSON.parse(body) as { vectors: Written[] }).vectors;
  assert.equal(parsed.vectors.length, listed.length, `${label}: one entry per vector`);
  assert.ok(listed.length >= 1 && listed.length <= MAX_CONTENT_VECTORS, `${label}: count`);
  let accepted = 0;
  parsed.vectors.forEach((of, i) => {
    const raw = listed[i];
    if ("fault" in of || raw === undefined) return;
    accepted++;
    checkVector(of, raw, `${label} vector ${i}`);
  });
  return accepted;
}

describe("content vector fuzz", () => {
  it("replays the seed corpus", () => {
    const accepted = seeds("content_vector")
      .filter(([name, text]) => check(text, name) > 0)
      .map(([name]) => name);
    assert.deepEqual(accepted, ["mixed.json", "one_file.json", "sampled_parts.json"]);
    // A bad vector costs only itself.
    const mixed = parseContentRequest(seed("content_vector", "mixed.json"));
    assert.ok(mixed.ok);
    assert.deepEqual(
      mixed.vectors.map((of) => ("fault" in of ? of.fault : "ok")),
      ["ok", "space", "ok", "files", "vector"],
    );
  });

  it("names why a body is refused", () => {
    // The body's own reason, or else its first vector's.
    const reason = (body: string): string => {
      const parsed = parseContentRequest(body);
      if (!parsed.ok) return parsed.reason;
      const first = parsed.vectors[0];
      return first !== undefined && "fault" in first ? first.fault : "ok";
    };
    const named = (name: string): string => reason(seed("content_vector", name));
    const good = (JSON.parse(seed("content_vector", "one_file.json")) as { vectors: Written[] })
      .vectors[0];
    const change = (fields: Record<string, unknown>): string =>
      reason(JSON.stringify({ v: 1, vectors: [{ ...good, ...fields }] }));
    assert.equal(reason(" ".repeat(MAX_CONTENT_BODY + 1)), "too_long");
    assert.equal(reason("{"), "json");
    assert.equal(reason("[]"), "shape");
    assert.equal(reason('{"v":1,"vectors":{}}'), "shape");
    assert.equal(reason('{"v":1,"vectors":[null]}'), "shape");
    assert.equal(named("newer_version.json"), "version");
    assert.equal(named("no_vectors.json"), "count");
    const many = Array.from({ length: MAX_CONTENT_VECTORS + 1 }, () => good);
    assert.equal(reason(JSON.stringify({ v: 1, vectors: many })), "count");
    assert.equal(reason(JSON.stringify({ v: 1, vectors: many.slice(1) })), "ok");
    assert.equal(named("with_text.json"), "shape");
    assert.equal(named("other_format.json"), "space");
    assert.equal(named("zero_vector.json"), "vector");
    assert.equal(named("lowest_byte.json"), "vector");
    assert.equal(change({ sampled: 1 }), "shape");
    const digest = good?.files[0] ?? "";
    assert.equal(change({ files: [] }), "files");
    assert.equal(change({ files: digest }), "files");
    assert.equal(change({ files: [digest, 7] }), "files");
    assert.equal(change({ files: new Array<string>(MAX_PARTS).fill(digest) }), "ok");
    assert.equal(change({ files: new Array<string>(MAX_PARTS + 1).fill(digest) }), "files");
    for (const covered_ms of [0, -1, 1.5, "9", MAX_COVERED_MS + 1])
      assert.equal(change({ covered_ms }), "covered", String(covered_ms));
    const vector = good?.vector ?? "";
    for (const bad of [7, "", `${vector}AAAA`, vector.replace(/^./, "-"), `${vector.slice(1)}=`])
      assert.equal(change({ vector: bad }), "vector");
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("content_vector");
    let accepted = 0;
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      if (check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`) > 0) accepted++;
    }
    assert.ok(accepted > 0 && accepted < 2500, `${accepted} accepted`);
  });

  it("accepts bodies built from valid values", () => {
    for (let s = 1; s <= 200; s++) {
      const rand = rng(s);
      const bytes = (n: number, low: number, span: number): Buffer =>
        Buffer.from(Array.from({ length: n }, () => (low + Math.floor(rand() * span)) & 0xff));
      const vectors = Array.from(
        { length: 1 + Math.floor(rand() * MAX_CONTENT_VECTORS) },
        (): Written => {
          const { model, format, dims } = choose(rand, CONTENT_SPACES);
          return {
            files: Array.from({ length: 1 + Math.floor(rand() * 20) }, () =>
              bytes(32, 0, 256).toString("base64url"),
            ),
            model,
            format,
            sampled: rand() < 0.5,
            covered_ms: 1 + Math.floor(rand() * MAX_COVERED_MS),
            vector: bytes(dims, -127, 255).toString("base64"),
          };
        },
      );
      const body = JSON.stringify({ v: 1, vectors });
      assert.equal(check(body, `seed ${s}`), vectors.length, `seed ${s}`);
    }
  });

  it("names a copy by its files in order, and a file by half its digest", async () => {
    const [a, b] = ["a", "b"].map((c) => Buffer.alloc(32, c).toString("base64url")) as [
      string,
      string,
    ];
    assert.match(await copyKey([a, b]), /^[0-9a-f]{32}$/);
    assert.equal(await copyKey([a, b]), await copyKey([a, b]));
    assert.notEqual(await copyKey([a, b]), await copyKey([b, a]));
    assert.notEqual(await copyKey([a]), await copyKey([a, a]));
    assert.equal(fileKey(a), "61".repeat(16));
  });
});
