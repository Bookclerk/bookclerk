// Import parameters: seed corpus replay and seeded mutation fuzzing.
//
// The Workflow's payload names the dumps the import fetches, so
// parseImportParams is an untrusted-input boundary (fuzzing ADR decision
// 6). Accepted parameters are checked against independent properties of
// each URL (HTTPS, an allowed host, no port, query, user or `latest`, and
// different dumps, and all five of them for an import of changes), and any
// payload whose fields match a strict pattern of plainly valid values must
// be accepted.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { parseImportParams } from "./ol-import.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  ":",
  "{",
  "}",
  "?",
  "#",
  "@",
  ":8443",
  "latest",
  "http:",
  "example.com",
  '"authorsUrl"',
  '"worksUrl"',
  '"changes"',
  '"since"',
  "2026-12-01",
  "2026-02-30",
  "LATEST",
  "%2F",
  "\\",
  " ",
];

/** A plainly valid dump URL. */
const PLAIN_URL =
  /^https:\/\/(?:openlibrary\.org|archive\.org|[a-z0-9-]+\.us\.archive\.org)(?:\/[a-z0-9._-]+)+$/;

/**
 * Checks one URL the parser accepted against the rules, read through the
 * WHATWG URL parser as a fetch would read it.
 *
 * @param url - The accepted URL.
 * @param label - Name for failure messages.
 */
function checkUrl(url: string, label: string): void {
  const u = new URL(url);
  assert.equal(u.protocol, "https:", `${label}: https`);
  assert.ok(
    ["openlibrary.org", "archive.org"].includes(u.hostname) ||
      (u.hostname.endsWith(".us.archive.org") &&
        /^[a-z0-9-]+$/.test(u.hostname.slice(0, -".us.archive.org".length))),
    `${label}: host ${u.hostname}`,
  );
  assert.equal(u.port, "", `${label}: port`);
  assert.equal(u.search, "", `${label}: query`);
  assert.equal(u.username, "", `${label}: user`);
  assert.ok(!/latest/i.test(u.pathname), `${label}: dated dump`);
}

/**
 * Checks one payload.
 *
 * @param text - The payload as JSON text.
 * @param label - Name for failure messages.
 */
function check(text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  const parsed = parseImportParams(value);
  const o = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  const plain =
    o["changes"] === undefined &&
    o["deletesUrl"] === undefined &&
    o["redirectsUrl"] === undefined &&
    typeof o["generation"] === "string" &&
    /^[a-z0-9-]{1,40}$/.test(o["generation"]) &&
    typeof o["url"] === "string" &&
    PLAIN_URL.test(o["url"]) &&
    !/latest/.test(o["url"]) &&
    (o["authorsUrl"] === undefined ||
      (typeof o["authorsUrl"] === "string" &&
        PLAIN_URL.test(o["authorsUrl"]) &&
        !/latest/.test(o["authorsUrl"]) &&
        o["authorsUrl"] !== o["url"])) &&
    (o["worksUrl"] === undefined ||
      (typeof o["worksUrl"] === "string" &&
        PLAIN_URL.test(o["worksUrl"]) &&
        !/latest/.test(o["worksUrl"]) &&
        o["worksUrl"] !== o["url"] &&
        o["worksUrl"] !== o["authorsUrl"]));
  if (parsed === undefined) {
    assert.ok(!plain, `${label}: plainly valid payload refused`);
    return;
  }
  assert.match(parsed.generation, /^[a-z0-9-]{1,40}$/, `${label}: generation`);
  checkUrl(parsed.url, `${label} url`);
  if (parsed.authorsUrl !== undefined) {
    checkUrl(parsed.authorsUrl, `${label} authorsUrl`);
    assert.notEqual(parsed.authorsUrl, parsed.url, `${label}: two dumps`);
  }
  if (parsed.worksUrl !== undefined) {
    checkUrl(parsed.worksUrl, `${label} worksUrl`);
    assert.ok(
      parsed.worksUrl !== parsed.url && parsed.worksUrl !== parsed.authorsUrl,
      `${label}: three dumps`,
    );
  }
  assert.equal(parsed.deletesUrl !== undefined, parsed.changes !== undefined, `${label}: deletes`);
  assert.equal(
    parsed.redirectsUrl !== undefined,
    parsed.changes !== undefined,
    `${label}: redirects`,
  );
  if (parsed.changes === undefined) return;
  const { base, since } = parsed.changes;
  assert.match(base, /^[a-z0-9-]{1,40}$/, `${label}: base`);
  assert.notEqual(base, parsed.generation, `${label}: base is another generation`);
  assert.equal(new Date(since).toISOString().slice(0, 10), since, `${label}: a real day`);
  assert.ok(since <= base.slice(3, 13), `${label}: from the base's day or before`);
  const { url, authorsUrl, worksUrl, deletesUrl, redirectsUrl } = parsed;
  const urls = [url, authorsUrl, worksUrl, deletesUrl, redirectsUrl].map((u) => u ?? "");
  for (const u of urls) checkUrl(u, `${label} changes`);
  assert.equal(new Set(urls).size, 5, `${label}: five dumps`);
}

describe("parseImportParams fuzz", () => {
  it("replays the seed corpus", () => {
    for (const [name, text] of seeds("import_params")) {
      assert.ok(parseImportParams(JSON.parse(text)), `${name} is accepted`);
      check(text, name);
    }
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("import_params");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      check(mutate(rand, text, FRAGMENTS), `${name} seed ${s}`);
    }
  });
});
