// Transcripts: seed corpus replay and seeded mutation fuzzing of the reader
// of files whose address and type a podcast's feed names.
//
// Anyone can write a feed and the file behind its address (fuzzing ADR
// decision 6). The oracle writes known speech in each format by itself and
// must get exactly that speech back.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";
import {
  chooseTranscript,
  heardVector,
  MAX_START_MS,
  passagesOf,
  readTranscript,
  transcriptPassages,
} from "./transcript.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  "-->",
  "00:00:01.000 --> 00:00:02.000",
  "\n\n",
  "\r",
  "1\n",
  "WEBVTT",
  "NOTE\n",
  "<",
  ">",
  "<v Ann>",
  "</p>",
  "<body>",
  "&amp;",
  "&#0;",
  "{",
  '{"segments":[',
  '"body":null',
  "]}",
  "\ud83d",
  "\u0000",
  "Ã©",
  "[12:34]",
];

/** Words the speech is made of, enough of them common. */
const WORDS =
  "the of and to a in is that it you we they bridge stone river letter mason winter was for on".split(
    " ",
  );

/**
 * A word of its own for a number.
 *
 * @param n - The number.
 * @returns Four letters.
 */
function name(n: number): string {
  return [n, n >> 4, n >> 8, n >> 12].map((v) => "bcdfghklmnprstvz"[v & 15]).join("");
}

/** Encodes text. */
const ENCODER = new TextEncoder();

/**
 * Reads a file as English.
 *
 * @param text - The file.
 * @returns What is said in it.
 */
function read(text: string): string | undefined {
  return readTranscript(ENCODER.encode(text), "text/plain", "en");
}

/**
 * What must hold for any file.
 *
 * @param text - The file.
 */
function check(text: string): void {
  const said = read(text);
  const timed = transcriptPassages(ENCODER.encode(text), "text/plain", "en");
  assert.equal(timed === undefined, said === undefined);
  if (said === undefined) return;
  assert.ok(said.length >= 400 && said.length <= 500_000);
  assert.doesNotMatch(said, /[\p{Cc}\p{Cs}]|\s\s|^\s|\s$/u);
  const passages = passagesOf(said);
  assert.deepEqual(
    timed?.map(({ text }) => text),
    passages,
  );
  let before = 0;
  for (const { startMs } of timed ?? []) {
    if (startMs === undefined) continue;
    assert.ok(Number.isInteger(startMs) && startMs >= before && startMs <= MAX_START_MS);
    before = startMs;
  }
  let at = 0;
  for (const passage of passages) {
    assert.ok(passage.length <= 1000);
    // Each comes from the text, after the one before.
    const found = said.indexOf(passage, at);
    assert.ok(found >= at, passage);
    at = found + passage.length;
  }
  // And none of it is left out.
  assert.equal(passages.join("").replaceAll(" ", ""), said.replaceAll(" ", ""));
}

/** Writes lines of speech in one format. */
type Format = (lines: readonly string[]) => string;

/**
 * A caption's time.
 *
 * @param i - The caption's number.
 * @param mark - What stands before the milliseconds.
 * @returns `HH:MM:SS.mmm`.
 */
function time(i: number, mark: string): string {
  const two = (n: number): string => String(n).padStart(2, "0");
  return `${two(Math.floor(i / 1200))}:${two(Math.floor(i / 20) % 60)}:${two((i * 3) % 60)}${mark}000`;
}

/** The formats, each written apart from the reader. */
const FORMATS: Readonly<Record<string, Format>> = {
  vtt: (lines) =>
    `WEBVTT\n\n${lines.map((line, i) => `${time(i, ".")} --> ${time(i + 1, ".")}\n<c>${line}</c>\n`).join("\n")}`,
  srt: (lines) =>
    lines
      .map((line, i) => `${i + 1}\r\n${time(i, ",")} --> ${time(i + 1, ",")}\r\n${line}\r\n`)
      .join("\r\n"),
  json: (lines) => JSON.stringify({ segments: lines.map((body) => ({ body })) }),
  html: (lines) => lines.map((line) => `<cite>Ann</cite><time>1:02</time><p>${line}</p>`).join(""),
  plain: (lines) => lines.map((line, i) => `(${time(i, ".")}) ${line}`).join("\n"),
};

describe("transcripts", () => {
  it("read the same speech from every format of the corpus", () => {
    const texts = ["captions.vtt", "captions.srt", "rolling.srt", "segments.json", "speakers.html"]
      .concat("plain.txt", "whole.html", "captions.html", "decimals.srt")
      .map((file) => read(seed("transcript", file)));
    assert.ok(texts[0]?.startsWith("Welcome back to the show, and thank you"));
    assert.ok(texts[0]?.endsWith("after the break."));
    assert.deepEqual(new Set(texts), new Set([texts[0]]));
    assert.equal(read(seed("transcript", "page.html")), undefined);
    assert.equal(read(seed("transcript", "short.vtt")), undefined);
    for (const [, text] of seeds("transcript")) check(text);
  });

  it("give back exactly what was written in them", () => {
    const rand = rng(7);
    for (let n = 0; n < 150; n++) {
      const lines = Array.from({ length: 30 + Math.floor(rand() * 60) }, (_, i) =>
        [`${choose(rand, WORDS)}${"x".repeat(1 + (i % 7))}`]
          .concat(Array.from({ length: 5 + Math.floor(rand() * 9) }, () => choose(rand, WORDS)))
          .join(" "),
      );
      const speech = lines.join(" ");
      for (const [kind, format] of Object.entries(FORMATS)) {
        const file = format(lines);
        assert.equal(read(file), speech, kind);
        let start = 0;
        const timed = transcriptPassages(ENCODER.encode(file), null, "en");
        for (const passage of timed ?? []) {
          const offset = speech.indexOf(passage.text, start);
          const line = lines.findIndex((_, i) => lines.slice(0, i + 1).join(" ").length > offset);
          assert.equal(
            passage.startMs,
            kind === "vtt" || kind === "srt" ? line * 3000 : undefined,
            kind,
          );
          start = offset + passage.text.length;
        }
      }
    }
  });

  it("takes actual cue starts only, with no offset for absent, damaged or backward clocks", () => {
    const body = read(seed("transcript", "plain.txt")) as string;
    const parts = (file: string) => transcriptPassages(ENCODER.encode(file), null, "en");
    for (const [cue, expected] of [
      ["01:02.350 --> 01:08.000 align:start", 62350],
      ["01:02:03,456 --> 01:02:09,999", 3723456],
      ["00:99:03,456 --> 00:99:05,123", undefined],
      ["00:00:03,456 --> 00:00:01,123", undefined],
      ["55:00:00.123 --> 55:00:09.123", undefined],
    ] as const) {
      const parsed = parts(`${cue}\n${body}\n`);
      assert.ok(parsed?.length);
      assert.equal(parsed[0]?.startMs, expected);
    }
    const json = (starts: readonly unknown[]) =>
      parts(JSON.stringify({ segments: starts.map((startTime) => ({ body, startTime })) }));
    assert.equal(json([19.125])?.[0]?.startMs, 19125);
    for (const starts of [[false], ["5"], [-1], [1e20], [15, 5]]) {
      const parsed = json(starts);
      assert.ok(parsed?.length);
      assert.ok(parsed.every(({ startMs }) => startMs === undefined));
    }
  });

  it("hold their limits whatever the file holds", () => {
    const rand = rng(11);
    const all = seeds("transcript").map(([, text]) => text);
    for (let n = 0; n < 4000; n++) check(mutate(rand, choose(rand, all), FRAGMENTS));
  });
});

describe("a transcript that is none", () => {
  const speech = read(seed("transcript", "plain.txt")) as string;

  it("is refused for its bytes", () => {
    const style = "<body><style>p { color: red }</style>";
    for (const start of [style, "%PDF-1.7 ", "PK\u0003\u0004 "])
      assert.equal(read(start + speech), undefined);
    assert.equal(read("\u0001".repeat(20) + speech), undefined);
  });

  it("is refused for what it holds", () => {
    const mangled = speech.replaceAll("a", "Ã©");
    const data = Array.from({ length: 200 }, (_, i) => `${i * 7919};`).join(" ");
    const gibberish = Array.from({ length: 200 }, (_, i) => `${name(i)} ${name(i * 7)}`).join(" ");
    const loop = "and this is what we like to do ".repeat(40);
    for (const text of [mangled, data, gibberish, loop]) assert.equal(read(text), undefined);
    // Those words are of no listed language, which only says something of a show in one.
    assert.notEqual(readTranscript(ENCODER.encode(gibberish), null, "fi"), undefined);
  });

  it("is decoded as UTF-8 when it is, and else as the server says", () => {
    const french = "Le café était fermé, et nous sommes allés à la gare. ".concat(
      ...Array.from({ length: 30 }, (_, i) => `Voilà ${name(i)} et le café de ${name(i * 7)}. `),
    );
    const latin = Uint8Array.from(french, (c) => c.charCodeAt(0));
    const utf16 = new Uint8Array(
      new Uint16Array(["\ufeff", ...french].map((c) => c.charCodeAt(0))).buffer,
    );
    const wanted = french.trim();
    for (const [bytes, type] of [
      [ENCODER.encode(french), "text/plain; charset=iso-8859-1"],
      [latin, "text/plain; charset=iso-8859-1"],
      [latin, "text/plain; charset=none-such"],
      [latin, null],
      [utf16, null],
    ] as const)
      assert.equal(readTranscript(bytes, type, "fr"), wanted, String(type));
  });
});

describe("what is used of a transcript", () => {
  it("is the show's language first, then the simplest format", () => {
    const [vtt, html, pdf] = ["text/vtt", "text/html", "application/pdf"].map((type) => ({
      page: `https://example.com/${type}`,
      type,
    }));
    assert.ok(vtt && html && pdf);
    const spanish = { ...vtt, language: "es-MX" };
    assert.equal(chooseTranscript([pdf, html, vtt], "en"), vtt);
    assert.equal(chooseTranscript([spanish, html], "en"), html);
    assert.equal(chooseTranscript([html, spanish], "es"), spanish);
    assert.equal(chooseTranscript([spanish], "en"), spanish);
    assert.equal(chooseTranscript([pdf], "en"), undefined);
  });

  it("is all of it, cut between words", () => {
    const text = Array.from({ length: 20_000 }, (_, i) => `w${i}`).join(" ");
    const passages = passagesOf(text);
    assert.equal(passages.join(" "), text);
    assert.ok(passages.slice(0, -1).every(({ length }) => length > 700 && length <= 1000));
    // Text without spaces is cut between characters.
    const smiles = passagesOf("a" + "😀".repeat(1500));
    assert.ok(smiles.every((passage) => !/\p{Cs}/u.test(passage)));
    assert.equal(smiles.join(""), "a" + "😀".repeat(1500));
  });

  it("is half of the vector, unless it is foreign to the show and the episode", () => {
    const [own, other] = [Int8Array.of(100, 0), Int8Array.of(0, 50)];
    const english = "this is what we have to say about the city and the river";
    assert.deepEqual(heardVector(own, [other, other], english, "en"), [0.5, 0.5]);
    assert.equal(heardVector(own, [other], english, "ar"), undefined);
    assert.notEqual(heardVector(own, [own], english, "ar"), undefined);
    assert.notEqual(heardVector(own, [other], english, undefined), undefined);
  });
});
