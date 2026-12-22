/**
 * Fuzzing for the reader of GraphicAudio's audio file headers, as the
 * fuzzing ADR asks of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `graphicaudio_mp3`: the input is the bytes one ranged read of a
 * media file returned, given to both readers. The length decides whether a
 * listening position crosses between the store and the library, so each is
 * checked against an independent oracle that reads the bytes as a string
 * of bits:
 *
 * - neither reader throws, and reading twice gives the same result;
 * - a tag's size is its four seven-bit groups plus its header and footer,
 *   0 without a tag, and refused when a group's top bit is set or the
 *   header is cut off;
 * - a length reads exactly when the bytes are a layer III frame whose info
 *   header counts at least one frame, and is that count in milliseconds.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import { FRAME_HEAD_BYTES, id3TagBytes, mp3DurationMs } from "../src/mp3.ts";

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0x3a03);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 20_000);

/** The seed corpus. */
const CORPUS = new URL("../fuzz/graphicaudio_mp3/", import.meta.url);

/**
 * One seed's bytes.
 *
 * @param name - The seed.
 * @returns Its bytes.
 */
function seed(name: string): Uint8Array {
  return new Uint8Array(readFileSync(new URL(name, CORPUS)));
}

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param start - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(start: number): () => number {
  let state = start >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * The oracle's tag size, read from the header's bits.
 *
 * @param bytes - The input.
 * @returns The size, 0 without a tag, or `undefined` when malformed.
 */
function oracleTag(bytes: Uint8Array): number | undefined {
  if (Buffer.from(bytes.subarray(0, 3)).toString("latin1") !== "ID3") return 0;
  if (bytes.length < 10) return undefined;
  const groups = [...bytes.subarray(6, 10)].map((b) => b.toString(2).padStart(8, "0"));
  if (groups.some((g) => g.startsWith("1"))) return undefined;
  const footer = (bytes[5] as number).toString(2).padStart(8, "0")[3] === "1";
  return 10 + Number.parseInt(groups.map((g) => g.slice(1)).join(""), 2) + (footer ? 10 : 0);
}

/** Sample rate by version bits and rate bits; a missing pair is reserved. */
const RATES: Record<string, number> = {
  "11 00": 44100,
  "11 01": 48000,
  "11 10": 32000,
  "10 00": 22050,
  "10 01": 24000,
  "10 10": 16000,
  "00 00": 11025,
  "00 01": 12000,
  "00 10": 8000,
};

/**
 * The oracle's length, from the frame header written out as 32 bits.
 *
 * @param bytes - The input.
 * @returns The length in milliseconds, or `undefined`.
 */
function oracleDuration(bytes: Uint8Array): number | undefined {
  const hex = Buffer.from(bytes).toString("hex");
  if (bytes.length < 4) return undefined;
  const bits = BigInt(`0x${hex.slice(0, 8)}`)
    .toString(2)
    .padStart(32, "0");
  const version = bits.slice(11, 13);
  const rate = RATES[`${version} ${bits.slice(20, 22)}`];
  if (bits.slice(0, 11) !== "1".repeat(11) || bits.slice(13, 15) !== "01") return undefined;
  if (rate === undefined) return undefined;
  const mono = bits.slice(24, 26) === "11";
  const side = version === "11" ? (mono ? 17 : 32) : mono ? 9 : 17;
  // Name, flags with the frame count's bit set, then the count.
  const header = /^(?:58696e67|496e666f)[0-9a-f]{7}[13579bdf]([0-9a-f]{8})/.exec(
    hex.slice(8 + side * 2),
  );
  if (header === null) return undefined;
  const samples = Number.parseInt(header[1] as string, 16) * (version === "11" ? 1152 : 576);
  return samples === 0 ? undefined : Math.round((samples * 1000) / rate);
}

/**
 * Checks every invariant on one input.
 *
 * @param bytes - The input.
 */
function check(bytes: Uint8Array): void {
  // At an offset in a larger buffer, as a cut of a stream is.
  const held = new Uint8Array(bytes.length + 7);
  held.set(bytes, 7);
  const input = held.subarray(7);
  const tag = id3TagBytes(input);
  assert.equal(tag, oracleTag(bytes), "tag size");
  assert.equal(id3TagBytes(input), tag, "tag not deterministic");
  const duration = mp3DurationMs(input);
  assert.equal(duration, oracleDuration(bytes), "duration");
  assert.equal(mp3DurationMs(input), duration, "duration not deterministic");
}

/** Byte values that matter to either format. */
const BYTES = [0, 1, 0x10, 0x49, 0x58, 0x7f, 0x80, 0xc4, 0xe3, 0xf3, 0xfb, 0xff];

/**
 * One mutation of a seed: a byte changed, cut short or lengthened.
 *
 * @param bytes - The seed.
 * @param random - The PRNG.
 * @returns The mutated input.
 */
function mutate(bytes: Uint8Array, random: () => number): Uint8Array {
  const below = (n: number): number => Math.floor(random() * n);
  const roll = random();
  if (roll < 0.1) return bytes.slice(0, below(bytes.length + 1));
  const out = new Uint8Array(bytes.length + (roll < 0.15 ? below(8) : 0));
  out.set(bytes);
  if (out.length === 0) return out;
  // The first bytes decide most.
  const at = random() < 0.5 ? below(Math.min(out.length, 10)) : below(out.length);
  out[at] = random() < 0.5 ? (BYTES[below(BYTES.length)] as number) : below(256);
  return out;
}

test("graphicaudio_mp3 seeds and their mutations hold the oracle", () => {
  const corpus = readdirSync(CORPUS)
    .sort()
    .map((name): [string, Uint8Array] => [name, seed(name)]);
  assert.ok(corpus.length >= 15, "the seed corpus is present");
  for (const [name, bytes] of corpus) {
    try {
      check(bytes);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, bytes] = corpus[Math.floor(random() * corpus.length)] as [string, Uint8Array];
    let input = mutate(bytes, random);
    if (random() < 0.3) input = mutate(input, random);
    try {
      check(input);
    } catch (err) {
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${Buffer.from(input).toString("hex")}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named graphicaudio_mp3 seeds keep their meaning", () => {
  // Shapes and counts of the public samples: 4,582 frames at 44.1 kHz and
  // 3,325 at 32 kHz are the same recording.
  assert.equal(mp3DurationMs(seed("frame_info_256k_stereo")), 119_693);
  assert.equal(mp3DurationMs(seed("frame_info_96k_32khz")), 119_700);
  assert.equal(mp3DurationMs(seed("frame_xing_mono")), 119_693);
  assert.equal(mp3DurationMs(seed("frame_mpeg2_stereo")), 119_693);
  for (const name of ["frame_no_count", "frame_zero_count", "frame_no_info_header", "mp4_ftyp"]) {
    assert.equal(mp3DurationMs(seed(name)), undefined, name);
  }
  // What one read asks for is enough.
  assert.equal(mp3DurationMs(seed("frame_info_256k_stereo").slice(0, FRAME_HEAD_BYTES)), 119_693);
  assert.equal(id3TagBytes(seed("tag_sample_330566")), 330_566);
  assert.equal(id3TagBytes(seed("tag_footer")), 277);
  assert.equal(id3TagBytes(seed("tag_bad_size")), undefined);
});
