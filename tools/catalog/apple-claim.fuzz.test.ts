// Apple Podcasts numbers: seed corpus replay and seeded mutation fuzzing.
//
// Anyone with a registered key can post the body, and the numbers reach the
// weekly import as a text (fuzzing ADR decision 6). parseAppleRequest must
// accept exactly the shows an independent reading finds, each in its place,
// and parseAppleNumbers exactly the texts whose lines it takes apart.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  MAX_APPLE,
  MAX_APPLE_BODY,
  MAX_APPLE_SHOWS,
  parseAppleNumbers,
  parseAppleRequest,
} from "./apple-claim.ts";
import { MAX_ADDRESS } from "./podcast-export.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{}",
  "null",
  "-",
  ".5",
  "999999999999",
  '"apple":1,',
  '"title":"x",',
  "https://",
  "/private/",
  "?key=1",
  "@",
  ":8080",
  "//",
  "é",
  " ",
  "\n",
];

/**
 * Reads one show apart from the code under test.
 *
 * @param value - The entry.
 * @returns `<number> <feed>`, or null when it must be refused.
 */
function reading(value: unknown): string | null {
  const text = JSON.stringify(Object.keys(Object(value)).sort());
  if (Array.isArray(value) || text !== '["apple","feed"]') return null;
  const { apple, feed } = value as Record<string, unknown>;
  if (typeof apple !== "number" || !/^[1-9]\d{0,11}$/.test(String(apple))) return null;
  if (typeof feed !== "string" || feed.length > MAX_ADDRESS || !URL.canParse(feed.trim()))
    return null;
  const url = new URL(feed.trim());
  if (!["http:", "https:"].includes(url.protocol) || url.href.length > MAX_ADDRESS) return null;
  if (url.href.slice(url.protocol.length + 2).split("/")[0] !== url.host) return null;
  const parts = url.pathname.split("/").map((part) => part.toLowerCase());
  if (parts.includes("private")) return null;
  const secret = ["key", "token", "auth", "secret", "password", "passwd", "pass", "pwd"];
  for (const [name] of url.searchParams) {
    const letters = [...name.toLowerCase()].filter((c) => c >= "a" && c <= "z").join("");
    if ([...secret, "sig", "signature"].some((word) => letters.endsWith(word))) return null;
  }
  const members = ["memberful.com", "memberfulcontent.com", "supercast.com", "supportingcast.fm"];
  if ([...members, "glow.fm"].some((host) => `.${url.hostname}`.endsWith(`.${host}`))) return null;
  while (parts.length > 1 && parts.at(-1) === "") parts.pop();
  const path = url.pathname.slice(0, parts.join("/").length);
  return `${apple} ${url.host}${path}${url.search}`;
}

/**
 * Checks a body against the independent reading.
 *
 * @param body - The body.
 * @param label - Name for failures.
 */
function check(body: string, label: string): void {
  const parsed = parseAppleRequest(body);
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    // Left undefined, which no body reads as.
  }
  const { v, shows, ...rest } = Object(value) as Record<string, unknown>;
  const fine =
    v === 1 &&
    Object.keys(rest).length === 0 &&
    Array.isArray(shows) &&
    shows.length > 0 &&
    shows.length <= MAX_APPLE_SHOWS;
  assert.equal(parsed.ok, fine, label);
  if (!parsed.ok) return;
  assert.deepEqual(
    parsed.claims.map((claim) => (claim === undefined ? null : `${claim.apple} ${claim.feed}`)),
    (shows as unknown[]).map(reading),
    label,
  );
  // What is accepted survives the text the import reads.
  const lines = parsed.claims.flatMap((c) => (c === undefined ? [] : [`${c.apple} ${c.feed}\n`]));
  const numbers = parseAppleNumbers(lines.join(""));
  assert.ok(numbers !== undefined, label);
  for (const claim of parsed.claims)
    if (claim !== undefined) assert.ok((numbers.get(claim.feed) ?? Infinity) <= claim.apple, label);
}

/**
 * Checks the import's text line by line.
 *
 * @param text - The text.
 * @param label - Name for failures.
 */
function checkNumbers(text: string, label: string): void {
  const lines = text.split("\n");
  const pairs = lines.slice(0, -1).map((line) => {
    const space = line.indexOf(" ");
    const [digits, feed] = [line.slice(0, Math.max(space, 0)), line.slice(space + 1)];
    const apple = Number(digits);
    const plain = [...feed].every((c) => c > " " && c < "\u007f");
    const fine = String(apple) === digits && Number.isInteger(apple) && apple > 0;
    return fine && apple <= MAX_APPLE && plain && feed !== "" && feed.length <= MAX_ADDRESS
      ? { apple, feed }
      : undefined;
  });
  const found = parseAppleNumbers(text);
  const good = lines.at(-1) === "" && !pairs.includes(undefined);
  assert.equal(found !== undefined, good, label);
  for (const [feed, apple] of found ?? []) {
    const own = pairs.flatMap((pair) => (pair?.feed === feed ? [pair.apple] : []));
    assert.equal(apple, Math.min(...own), label);
  }
}

describe("Apple number claims", () => {
  it("takes the good shows of its seeds and refuses the others in place", () => {
    const two = parseAppleRequest(seed("apple_request", "two.json"));
    assert.deepEqual(two, {
      ok: true,
      claims: [
        { apple: 1200361736, feed: "feeds.example.com/daily" },
        { apple: 7, feed: "feeds.example.com/b.xml?id=7" },
      ],
    });
    const mixed = parseAppleRequest(seed("apple_request", "mixed.json"));
    assert.ok(mixed.ok);
    assert.deepEqual(
      mixed.claims.map((claim) => claim?.apple),
      [undefined, undefined, undefined, undefined, undefined, undefined, 6, undefined],
    );
  });

  it("says why a body is refused", () => {
    const reason = (body: string): string => {
      const parsed = parseAppleRequest(body);
      return parsed.ok ? "ok" : parsed.reason;
    };
    const one = { apple: 1, feed: "https://a.example/" };
    assert.equal(reason(" ".repeat(MAX_APPLE_BODY + 1)), "too_long");
    assert.equal(reason("{"), "json");
    assert.equal(reason('{"v":1}'), "shape");
    assert.equal(reason('{"v":2,"shows":[]}'), "version");
    assert.equal(reason('{"v":1,"shows":[]}'), "count");
    const many = (n: number): string => JSON.stringify({ v: 1, shows: Array(n).fill(one) });
    assert.equal(reason(many(MAX_APPLE_SHOWS)), "ok");
    assert.equal(reason(many(MAX_APPLE_SHOWS + 1)), "count");
  });

  it("reads mutated bodies and texts as an independent reading does", () => {
    const targets = [
      ["apple_request", check],
      ["apple_numbers", checkNumbers],
    ] as const;
    for (const [target, run] of targets) {
      const corpus = seeds(target);
      for (const [name, text] of corpus) run(text, name);
      for (let s = 1; s <= 20_000; s++) {
        const rand = rng(s);
        const [name, text] = choose(rand, corpus);
        const mutated = mutate(rand, text, FRAGMENTS);
        run(mutated, `${name} seed ${s}: ${JSON.stringify(mutated.slice(0, 300))}`);
      }
    }
  });
});
