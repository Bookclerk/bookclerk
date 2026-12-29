import { describe, expect, it } from "vitest";
import { MAX_CUES, cueAt, parseVtt } from "./captions";

describe("parseVtt", () => {
  it("reads the cues the daemon writes", () => {
    const text =
      "WEBVTT\n\n00:00:10.000 --> 00:00:18.000\nIt was a truth\nuniversally known\n\n" +
      "01:02:03.004 --> 01:02:05.000\nTom &amp; Jerry &lt;3\n";
    expect(parseVtt(text)).toEqual([
      { startMs: 10_000, endMs: 18_000, lines: ["It was a truth", "universally known"] },
      { startMs: 3_723_004, endMs: 3_725_000, lines: ["Tom & Jerry <3"] },
    ]);
  });

  it("reads short timestamps, identifiers, settings, markup and other line ends", () => {
    const text =
      "WEBVTT - a title\r\n\r\nNOTE written by hand\r\n\r\nSTYLE\r\n::cue { color: red }\r\n\r\n" +
      "second\r\n00:05.500 --> 00:07.000 align:start\r\n<v Ann>Hello&nbsp;<i>there</i></v>\r\n\r" +
      "\r00:01.000 --> 00:02.000\r&lrm;First&rlm; &copy;";
    expect(parseVtt(text)).toEqual([
      { startMs: 1000, endMs: 2000, lines: ["First &copy;"] },
      { startMs: 5500, endMs: 7000, lines: ["Hello there"] },
    ]);
  });

  it("passes over what is not a cue with words", () => {
    const blocks = [
      "WEBVTT",
      "00:00:02.000 --> 00:00:01.000\nends before it starts",
      "00:00:03.000 --> 00:00:03.000\nno time at all",
      "00:00:04.000 --> 00:00:05.000\n<b></b>",
      "00:00:04.000 --> 00:00:05.000\n<i never closed",
      "00:00:04.000 --> 00:00:05.000",
      "0:4.0 --> 0:5.0\nnot a timestamp",
      "a\nb\n00:00:06.000 --> 00:00:07.000\ntiming too far down",
      "said --> nothing\nnot a timing",
    ];
    expect(parseVtt(blocks.join("\n\n"))).toEqual([]);
    expect(parseVtt("")).toEqual([]);
    expect(parseVtt('{"error":"no_captions"}')).toEqual([]);
  });

  it("shows what markup leaves as text", () => {
    const text =
      "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\n<<b>script>1 &lt; 2</<b>script> a > b <c";
    expect(parseVtt(text)[0].lines).toEqual(["script>1 < 2script> a > b"]);
  });

  it("stops at the most cues a file gives", () => {
    const cue = "00:00:01.000 --> 00:00:02.000\nagain\n\n";
    expect(parseVtt(`WEBVTT\n\n${cue.repeat(MAX_CUES + 5)}`)).toHaveLength(MAX_CUES);
  });
});

describe("cueAt", () => {
  const cues = parseVtt(
    "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\none\n\n00:00:02.000 --> 00:00:03.000\ntwo\n\n" +
      "00:00:05.000 --> 00:00:06.000\nthree\n",
  );

  it("finds the cue showing at a moment", () => {
    expect(cueAt(cues, 1000)?.lines).toEqual(["one"]);
    expect(cueAt(cues, 1999)?.lines).toEqual(["one"]);
    expect(cueAt(cues, 2000)?.lines).toEqual(["two"]);
    expect(cueAt(cues, 5500)?.lines).toEqual(["three"]);
  });

  it("finds none before, between and after the cues", () => {
    expect(cueAt(cues, 0)).toBeNull();
    expect(cueAt(cues, 3000)).toBeNull();
    expect(cueAt(cues, 4999)).toBeNull();
    expect(cueAt(cues, 6000)).toBeNull();
    expect(cueAt([], 10)).toBeNull();
  });
});
