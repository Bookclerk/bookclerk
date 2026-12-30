// The podcast manifest and the state it names: seed corpus replay and
// seeded mutation fuzzing.
//
// Both are written by a job outside the Worker and read back from the
// bucket, so both are untrusted metadata (fuzzing ADR decision 6). The
// parsers must accept exactly the documents independent validators accept,
// and what they accept must write back to the same.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  parsePodcastManifest,
  parseState,
  podcastManifestBytes,
  stateText,
} from "./podcast-files.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments spliced into manifests. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  "0",
  "-1",
  "1.5",
  "null",
  "../",
  "podcasts/",
  "r-0a1-",
  "i-0b-",
  "f-05-",
  "f-3f-aaaaaaaaaaaaaaaa.txt",
  ".parquet",
  '"size": 0',
  '"first": "~"',
  '"version": 2',
  "x".repeat(65),
];

/** Fragments spliced into states. */
const STATE_FRAGMENTS = ["\n", " ", "0", "1", "9", "a", "-1", "7 aaaaaaaaaaaaaaaa\n", "\r\n"];

/**
 * Whether a text is only lowercase hex digits, and how many.
 *
 * @param text - The text.
 * @param length - Digits wanted.
 * @returns True when it is.
 */
function isHex(text: string | undefined, length: number): boolean {
  if (text?.length !== length) return false;
  return [...text].every((c) => "0123456789abcdef".includes(c));
}

/**
 * The set an object key belongs to, read by its parts.
 *
 * @param path - The key.
 * @returns The set's letter and the shard, `state`, or undefined for a key
 *   the podcasts never have.
 */
function kindOf(path: unknown): { part: string; shard: string } | undefined {
  if (typeof path !== "string" || !path.startsWith("podcasts/")) return undefined;
  const name = path.slice("podcasts/".length);
  const dot = name.indexOf(".");
  const parts = name.slice(0, dot).split("-");
  const [part = "", ...rest] = parts;
  const shard = rest.length === 2 ? (rest[0] ?? "") : "";
  if (dot < 0 || !isHex(rest.at(-1), 16)) return undefined;
  const digits = { r: 3, i: 2, f: 2, n: 0, s: 0, state: 0 }[part];
  if (digits === undefined || rest.length !== (digits === 0 ? 1 : 2)) return undefined;
  if (digits > 0 && !isHex(shard, digits)) return undefined;
  if (name.slice(dot) !== (["state", "f"].includes(part) ? ".txt" : ".parquet")) return undefined;
  return { part, shard };
}

/**
 * Whether a list is one of a set's files.
 *
 * @param list - The list.
 * @param part - The set's letter.
 * @returns True when it is.
 */
function filesOf(list: unknown, part: string): boolean {
  if (!Array.isArray(list)) return false;
  let before: { shard: string; first: string } | undefined;
  for (const item of list as unknown[]) {
    if (typeof item !== "object" || item === null) return false;
    const { path, first, size } = item as Record<string, unknown>;
    const kind = kindOf(path);
    if (kind?.part !== part || typeof first !== "string") return false;
    if (typeof size !== "number" || !Number.isSafeInteger(size) || size < 1) return false;
    if (part === "r" && !(isHex(first, 32) && first.slice(0, 3) === kind.shard)) return false;
    if (part === "i" && first !== kind.shard) return false;
    if (before !== undefined) {
      const order =
        kind.shard === ""
          ? Buffer.compare(Buffer.from(before.first), Buffer.from(first)) <= 0
          : before.shard < kind.shard;
      if (!order) return false;
    }
    if (first.length > 4096) return false;
    before = { shard: kind.shard, first };
  }
  return true;
}

/**
 * The independent check of a manifest.
 *
 * @param value - The parsed JSON.
 * @returns True when it is a podcast manifest.
 */
function valid(value: unknown): boolean {
  if (Object.prototype.toString.call(value) !== "[object Object]") return false;
  const o = value as Record<string, unknown>;
  const whole = (v: unknown): boolean =>
    typeof v === "number" && v >= 0 && v % 1 === 0 && v <= Number.MAX_SAFE_INTEGER;
  if (o["version"] !== 1 || !whole(o["shows"])) return false;
  const day = o["export"];
  if (typeof day !== "string" || day.replace(/[0-9]/g, "d") !== "dddd-dd-dd") return false;
  if (kindOf(o["state"])?.part !== "state") return false;
  const sets = ["records", "index", "names", "sounds"].map((name) => o[name]);
  if (!sets.every((list, i) => filesOf(list, "rins".charAt(i)))) return false;
  const feeds = o["feeds"];
  if (!Array.isArray(feeds) || feeds.length !== 64) return false;
  const inOrder = (path: unknown, i: number): boolean => {
    const kind = kindOf(path);
    return kind?.part === "f" && parseInt(kind.shard, 16) === i;
  };
  if (!(feeds as unknown[]).every(inOrder)) return false;
  const live = new Set([
    o["state"],
    ...(feeds as unknown[]),
    ...sets.flatMap((l) => (l as { path: string }[]).map((f) => f.path)),
  ]);
  const retired = o["retired"];
  if (!Array.isArray(retired)) return false;
  return (retired as unknown[]).every((item) => {
    if (typeof item !== "object" || item === null) return false;
    const { path, at } = item as Record<string, unknown>;
    return kindOf(path) !== undefined && whole(at) && !live.has(path);
  });
}

/**
 * Checks one manifest against the oracle.
 *
 * @param text - The document.
 * @param label - Name for failures.
 */
function checkManifest(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  const parsed = parsePodcastManifest(value);
  assert.equal(parsed !== undefined, valid(value), label);
  if (parsed === undefined) return;
  const again = JSON.parse(new TextDecoder().decode(podcastManifestBytes(parsed))) as unknown;
  assert.deepEqual(parsePodcastManifest(again), parsed, `${label}: written back`);
}

/**
 * Checks one state file: what is accepted writes back to the same text, and
 * what is refused is wrong in a line or in the order of lines.
 *
 * @param text - The file.
 * @param label - Name for failures.
 */
function checkState(text: string, label: string): void {
  const lines = text.split("\n");
  const rest = lines.pop();
  const digits = (word: string | undefined, most: number): boolean =>
    word !== undefined &&
    word.length <= most &&
    word !== "" &&
    !word.startsWith("0") &&
    [...word].every((c) => c >= "0" && c <= "9");
  let last = 0;
  const good =
    rest === "" &&
    lines.every((line) => {
      const words = line.split(" ");
      if (words.length < 2 || words.length > 3) return false;
      if (!digits(words[0], 15) || !isHex(words[1], 16)) return false;
      if (words.length === 3 && !digits(words[2], 7)) return false;
      const rises = Number(words[0]) > last;
      last = Number(words[0]);
      return rises;
    });
  const parsed = parseState(text);
  assert.equal(parsed !== undefined, good, label);
  if (parsed !== undefined) assert.equal(stateText(parsed), text, label);
}

describe("podcast manifest fuzz", () => {
  it("replays the seed corpora", () => {
    const manifests = seeds("podcast_manifest");
    for (const [name, text] of manifests) checkManifest(text, name);
    assert.deepEqual(
      manifests
        .filter(([, text]) => parsePodcastManifest(JSON.parse(text)) !== undefined)
        .map(([name]) => name),
      ["empty.json", "full.json"],
    );
    for (const [name, text] of seeds("podcast_state")) checkState(text, name);
    assert.equal(parseState("")?.size, 0);
  });

  it("survives seeded mutations", () => {
    const manifests = seeds("podcast_manifest");
    const states = seeds("podcast_state");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, manifests);
      checkManifest(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
      const [of, state] = choose(rand, states);
      checkState(mutate(rand, state, STATE_FRAGMENTS), `${of} seed ${s}`);
    }
  });
});
