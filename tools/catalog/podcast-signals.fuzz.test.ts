// Announcements of changed feeds and requests for changed shows: seed
// corpus replay and seeded mutation fuzzing.
//
// Anyone can write a podping, and both sources answer over the network, so
// their replies are untrusted input (fuzzing ADR decision 6). The parsers
// must find exactly what independent readers find.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseChangedRequest } from "./feed-parts.ts";
import {
  CHANGES_ORIGIN,
  parseChangeHead,
  parseHead,
  parsePodpings,
  parseSignals,
} from "./podcast-signals.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  '\\"',
  ",",
  "[",
  "]",
  "{",
  "}",
  "null",
  "0",
  "-1",
  "1.5",
  "1e400",
  '"items": [',
  ', "items": [',
  '"feeds": {}',
  '"since": 0',
  "podping",
  "pp_podcast_live",
  "custom_json_operation",
  "https://feeds.example.com/x",
  "ftp://feeds.example.com/x",
  "https://evil.example/1",
  "__proto__",
];

/** A JSON value whose fields can be asked for without checks. */
type Loose = { readonly [key: string]: Loose } | undefined | null;

/**
 * Reads JSON without throwing.
 *
 * @param text - The text.
 * @returns The value, or undefined.
 */
function json(text: string): Loose {
  try {
    return JSON.parse(text) as Loose;
  } catch {
    return undefined;
  }
}

/**
 * A value's items.
 *
 * @param value - The value.
 * @returns Its items when it is a list, else none.
 */
function items(value: Loose): Loose[] {
  return Array.isArray(value) ? (value as Loose[]) : [];
}

/**
 * The feeds announced in a reply, found by walking every operation.
 *
 * @param text - The reply.
 * @returns The addresses' spellings, sorted, or undefined for no list of blocks.
 */
function announced(text: string): string[] | undefined {
  const blocks = json(text)?.["result"]?.["blocks"];
  if (!Array.isArray(blocks)) return undefined;
  const found = new Set<string>();
  const operations = items(blocks as unknown as Loose)
    .flatMap((b) => items(b?.["transactions"]))
    .flatMap((t) => items(t?.["operations"]));
  for (const operation of operations) {
    if ((operation?.["type"] as unknown) !== "custom_json_operation") continue;
    const id = operation?.["value"]?.["id"] as unknown;
    const body = operation?.["value"]?.["json"] as unknown;
    if (typeof id !== "string" || typeof body !== "string") continue;
    if (id !== "podping" && !/^pp_podcast_[a-z_]{1,32}$/.test(id)) continue;
    const notice = json(body);
    for (const address of [
      ...items(notice?.["iris"]),
      ...items(notice?.["urls"]),
      notice?.["url"],
    ]) {
      if (typeof address !== "string" || (address as string).length > 2048) continue;
      let url: URL;
      try {
        url = new URL(address);
      } catch {
        continue;
      }
      if (url.protocol !== "http:" && url.protocol !== "https:") continue;
      url.hash = "";
      url.username = "";
      url.password = "";
      const rest = url.href.slice(url.protocol.length + 2);
      const at = rest.indexOf("?");
      const [path, query] = at < 0 ? [rest, ""] : [rest.slice(0, at), rest.slice(at)];
      let end = path.length;
      while (path[end - 1] === "/") end--;
      found.add(path.slice(0, end) + (query === "?" ? "" : query));
    }
  }
  return [...found].sort();
}

/**
 * Checks the parsers on one text.
 *
 * @param text - The text.
 * @param label - Name for failures.
 */
function check(text: string, label: string): void {
  const feeds = parsePodpings(text);
  assert.deepEqual(feeds === undefined ? undefined : [...feeds].sort(), announced(text), label);

  const head = json(text)?.["result"]?.["head_block_number"] as unknown;
  const isHead = typeof head === "number" && Number.isSafeInteger(head) && head > 0;
  assert.equal(parseHead(text), isHead ? head : undefined, label);

  const file = parseChangeHead(text);
  if (file !== undefined && file !== "malformed") {
    assert.ok(file.since > 0, label);
    assert.ok(
      file.feeds.every((n) => Number.isSafeInteger(n) && n > 0),
      label,
    );
    if (file.previous !== undefined)
      assert.equal(new URL(file.previous).origin, CHANGES_ORIGIN, `${label}: stays on the site`);
    // A whole file with no key twice says the same as its head.
    const whole = json(text);
    const once = (key: string): boolean => text.split(`"${key}"`).length === 2;
    if (
      whole?.["data"]?.["items"] !== undefined &&
      ["since", "data", "feeds", "items"].every(once)
    ) {
      assert.equal(file.since, whole["since"] as unknown, label);
      const ids = items(whole["data"]["feeds"]).map((feed) => feed?.["feedId"] as unknown);
      const counts = ids.filter(
        (id) => typeof id === "number" && Number.isSafeInteger(id) && id > 0,
      );
      assert.deepEqual(file.feeds, [...new Set(counts)], label);
    }
  }

  const kept = parseSignals(text);
  if (kept !== undefined) assert.deepEqual(parseSignals(JSON.stringify(kept)), kept, label);

  const after = json(text) as unknown;
  const wanted = parseChangedRequest(text);
  if (wanted !== undefined) assert.deepEqual(after, { after: wanted }, label);
}

describe("announcements fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("podcast_signals")) check(text, name);
    assert.deepEqual(
      [...(parsePodpings(seed("podcast_signals", "blocks.json")) ?? [])],
      ["feeds.example.com/one.xml", "feeds.example.com/two", "feeds.example.com/three?id=3"],
    );
    const changes = seed("podcast_signals", "changes.json");
    const read = {
      since: 1_798_513_541,
      previous: "https://tracking.podcastindex.org/1798513361",
      feeds: [5_315_425, 5_615_744],
    };
    // Every start of the file says nothing yet or all of it.
    const answers = new Set<string>();
    for (let end = 0; end <= changes.length; end++) {
      const head = parseChangeHead(changes.slice(0, end));
      if (head !== undefined) answers.add(JSON.stringify(head));
    }
    assert.deepEqual([...answers], [JSON.stringify(read)]);
    assert.equal(parseSignals(seed("podcast_signals", "kept.json"))?.block, 112_936_664);
  });

  it("follows only numbered change files of the site itself", () => {
    const previous = (link: string): unknown => {
      const text = `{"since":5,"previousTrackingUrl":${JSON.stringify(link)},"data":{"feeds":[],"items":[]}}`;
      const head = parseChangeHead(text);
      assert.ok(head !== undefined && head !== "malformed", link);
      return head.previous;
    };
    assert.equal(previous(`${CHANGES_ORIGIN}/1798549200`), `${CHANGES_ORIGIN}/1798549200`);
    for (const wrong of [
      `${CHANGES_ORIGIN}.example/1`,
      `${CHANGES_ORIGIN}@example.org/1`,
      `${CHANGES_ORIGIN}/current`,
      `${CHANGES_ORIGIN}/`,
      `${CHANGES_ORIGIN.replace("tracking", "tracklng")}/1`,
    ])
      assert.equal(previous(wrong), undefined, wrong);
  });

  it("survives seeded mutations", () => {
    const corpus = [...seeds("podcast_signals"), ["request", '{"after": 499587}'] as const];
    for (let s = 1; s <= 6000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });

  it("answers only the request it documents", () => {
    assert.equal(parseChangedRequest('{"after": 499587}'), 499_587);
    assert.equal(parseChangedRequest(' { "after":0 } '), 0);
    for (const wrong of ["", "{}", '{"after":-1}', '{"after":01}', '{"after":1,"b":2}', "[1]"])
      assert.equal(parseChangedRequest(wrong), undefined, wrong);
  });
});
