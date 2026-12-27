/**
 * Fuzzing for the cover URL policy and header values, as the fuzzing ADR asks of boundaries
 * outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6).
 *
 * `checkUrl` decides which URLs the fetcher requests: the host's URLs and
 * every redirect `Location` an upstream server sends. Each seed in
 * `fuzz/url/` and `fuzz/location/` is replayed, then seeded text mutations
 * are checked against an independent oracle written from the policy and the
 * WHATWG URL rules rather than from the fetcher's code. `FUZZ_SEED` and
 * `FUZZ_ITERATIONS` pick another run; a failure prints the seed, iteration
 * and input that reproduce it.
 *
 * Header values cross the same boundary: the host's validators go out as
 * request headers, and an upstream server's caching headers come back in
 * the answer. `fuzz/header/` seeds both directions, checked against an
 * oracle written from the ABI's limit and RFC 9110's field-value grammar.
 *
 * What a request fetches (`media`, the ABI's `RemoteMedia`) and the
 * `Content-Type` an upstream server answers with decide whether a body is
 * kept. `fuzz/content-type/` seeds the answer's type, checked for both
 * kinds against an oracle written from the documented lists of accepted
 * types and RFC 9110's media-type syntax; mutated `media` values must be
 * refused unless they name a kind.
 *
 * A `206` answer's `Content-Range` decides whether its body is the range the
 * host asked for. `fuzz/content-range/` seeds it, checked against an oracle
 * written from RFC 9110's `bytes` range grammar with exact integers.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import {
  DownloadFailure,
  MAX_HEADER_BYTES,
  MAX_REDIRECTS,
  checkParams,
  checkUrl,
  completeLength,
  fetchOne,
  headerValueOk,
  maybeAudio,
  maybeImage,
  passHeaders,
  type DownloadSink,
  type Fetch,
} from "../src/fetcher.ts";
import { VERSION } from "../src/version.ts";

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0xc0de);

/** Mutated inputs checked per corpus. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 3000);

/** Longest URL the policy accepts, in UTF-16 code units. */
const MAX_URL = 4096;

/**
 * Reads one corpus directory.
 *
 * @param name - Directory under `fuzz/`.
 * @returns Each seed's text, by file name order.
 */
function corpus(name: string): string[] {
  const dir = new URL(`../fuzz/${name}/`, import.meta.url);
  return readdirSync(dir)
    .filter((file) => file.endsWith(".txt"))
    .sort()
    .map((file) => readFileSync(new URL(file, dir), "utf8"));
}

/** Seeds for URLs the host asks for. */
const URLS = corpus("url");

/** Seeds for redirect `Location` values, relative or absolute. */
const LOCATIONS = corpus("location");

/** Seeds for header values: validators and caching headers, good and bad. */
const HEADERS = corpus("header");

/** Seeds for an answer's `Content-Type`: audio, images, CDN aliases and error pages. */
const CONTENT_TYPES = corpus("content-type");

/** Seeds for a `206` answer's `Content-Range`. */
const CONTENT_RANGES = corpus("content-range");

/** Fragments a mutation splices in: URL syntax, address forms and odd text. */
const FRAGMENTS: readonly string[] = [
  ":",
  "/",
  "//",
  "@",
  ":443",
  ":8443",
  ":0",
  "[",
  "]",
  "[::1]",
  ".",
  "..",
  "%",
  "%2e",
  "%00",
  "#",
  "?",
  "\\",
  " ",
  "\t",
  "\n",
  "\u007f",
  "http",
  "https",
  "HTTPS://",
  "user:pw@",
  "127.0.0.1",
  "0x7f",
  "2130706433",
  "10",
  "a",
  "example",
  "xn--",
  "ü",
  "📚",
  "\uD800",
  "x".repeat(MAX_URL),
];

/**
 * Seeds a small deterministic PRNG (mulberry32).
 *
 * @param seed - Seed value.
 * @returns A function returning floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * Picks one element.
 *
 * @param list - Non-empty list.
 * @param rand - The PRNG.
 * @returns A random element.
 */
function pick<T>(list: readonly T[], rand: () => number): T {
  return list[Math.floor(rand() * list.length)] as T;
}

/**
 * Applies one to three random splices or deletions.
 *
 * @param input - Seed text.
 * @param rand - The PRNG.
 * @returns The mutated text.
 */
function mutate(input: string, rand: () => number): string {
  let out = input;
  for (let n = 1 + Math.floor(rand() * 3); n > 0; n--) {
    const at = Math.floor(rand() * (out.length + 1));
    out =
      rand() < 0.6
        ? out.slice(0, at) + pick(FRAGMENTS, rand) + out.slice(at)
        : out.slice(0, at) + out.slice(at + 1 + Math.floor(rand() * 6));
  }
  return out;
}

/**
 * Whether a WHATWG-parsed hostname is an address rather than a name.
 *
 * The URL standard parses a host as IPv4 exactly when its last label (after
 * one trailing dot) is a decimal or `0x` hex number, and as IPv6 when it is
 * bracketed; the parser then serializes either as an address.
 *
 * @param hostname - `URL.hostname`.
 * @returns Whether it names an address.
 */
function isAddress(hostname: string): boolean {
  if (hostname.startsWith("[")) return true;
  const labels = hostname.split(".");
  if (labels.length > 1 && labels[labels.length - 1] === "") labels.pop();
  const last = labels[labels.length - 1] ?? "";
  return /^(?:[0-9]+|0x[0-9a-f]*)$/i.test(last);
}

/**
 * The oracle: what `checkUrl` must answer for `input`.
 *
 * @param input - A URL as text.
 * @returns The canonical URL when the policy allows it, else `undefined`.
 */
function oracle(input: string): string | undefined {
  if (input.length > MAX_URL) return undefined;
  for (const ch of input) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x20 || code === 0x7f) return undefined;
  }
  let url: URL;
  try {
    url = new URL(input);
  } catch {
    return undefined;
  }
  if (url.protocol !== "https:") return undefined;
  if (url.port !== "" || url.username !== "" || url.password !== "") return undefined;
  // A real hostname: labels separated by single dots, at most one trailing.
  if (!/^(?:[^.]+\.)*[^.]+\.?$/.test(url.hostname) || isAddress(url.hostname)) return undefined;
  return url.href;
}

/**
 * Checks `checkUrl` against the oracle and its own invariants for one input.
 *
 * @param input - A URL as text.
 * @param where - How to reproduce it, for the failure message.
 */
function checkOne(input: string, where: string): void {
  const got = checkUrl(input);
  const want = oracle(input);
  assert.equal(got, want, `${where}: ${JSON.stringify(input)}`);
  if (got === undefined) return;
  const url = new URL(got);
  assert.equal(url.href, got, `${where}: not canonical`);
  assert.equal(checkUrl(got), got, `${where}: not idempotent`);
  assert.equal(url.protocol, "https:", where);
  assert.ok(!isAddress(url.hostname), `${where}: address ${url.hostname}`);
}

test("checkUrl replays its corpora against the oracle", () => {
  for (const [i, url] of URLS.entries()) checkOne(url, `url seed ${i}`);
  const base = "https://a.example/dir/start";
  for (const [i, location] of LOCATIONS.entries()) {
    let resolved: string | undefined;
    try {
      resolved = new URL(location, base).href;
    } catch {
      resolved = undefined;
    }
    if (resolved !== undefined) checkOne(resolved, `location seed ${i}`);
  }
});

test("checkUrl agrees with the oracle on mutated URLs", () => {
  const rand = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    checkOne(mutate(pick(URLS, rand), rand), `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/** A sink that drains and keeps every body. */
function sink(): { sink: DownloadSink; keys: string[] } {
  const keys: string[] = [];
  return {
    keys,
    sink: {
      async put(key, body) {
        await new Response(body).arrayBuffer();
        keys.push(key);
        return { key };
      },
    },
  };
}

test("fetchOne requests only policy URLs across mutated redirect chains", async () => {
  const rand = prng(SEED ^ 0x9e3779b9);
  const rounds = Math.max(1, Math.floor(ITERATIONS / 10));
  for (let i = 0; i < rounds; i++) {
    const where = `FUZZ_SEED=${SEED} round ${i}`;
    const hops = Math.floor(rand() * (MAX_REDIRECTS + 3));
    const locations = Array.from({ length: hops }, () =>
      rand() < 0.5 ? pick(LOCATIONS, rand) : mutate(pick(LOCATIONS, rand), rand),
    );
    const requested: string[] = [];
    const fetch: Fetch = (url, init) => {
      requested.push(url);
      assert.equal(init.redirect, "manual", where);
      const location = locations[requested.length - 1];
      if (location !== undefined) {
        return Promise.resolve(
          new Response(null, {
            status: pick([301, 302, 303, 307, 308], rand),
            headers: { location },
          }),
        );
      }
      return Promise.resolve(
        new Response(new Uint8Array([1]), { headers: { "content-type": "image/png" } }),
      );
    };
    const { sink: into, keys } = sink();
    const answer = await fetchOne(
      { fetch, version: VERSION },
      "https://a.example/start",
      0,
      8,
      into,
    );
    assert.ok(requested.length <= MAX_REDIRECTS + 1, `${where}: ${requested.length} requests`);
    for (const url of requested) {
      assert.equal(oracle(url), url, `${where}: requested ${JSON.stringify(url)}`);
    }
    // Every hop the fetcher followed was a policy URL, resolved against the
    // URL that redirected to it.
    for (let hop = 1; hop < requested.length; hop++) {
      const resolved = new URL(locations[hop - 1] as string, requested[hop - 1]).href;
      assert.equal(requested[hop], resolved, `${where}: hop ${hop}`);
    }
    assert.equal(answer.stored, keys.length === 1, where);
    if (answer.stored) assert.ok(requested.length === hops + 1, where);
  }
});

/** Fragments a header mutation splices in: separators, controls and non-ASCII. */
const HEADER_FRAGMENTS: readonly string[] = [
  '"',
  "W/",
  ",",
  " ",
  "\t",
  "\r",
  "\n",
  "\r\n",
  "\u0000",
  "\u007f",
  "\u0080",
  "é",
  "📚",
  "=",
  ";",
  "max-age=0",
  "x".repeat(MAX_HEADER_BYTES),
];

/**
 * The header oracle: whether a value may cross the RPC, written from the
 * ABI's `maxDownloadHeaderBytes` and the visible-ASCII subset of RFC 9110's
 * `field-value` (`VCHAR`, space and tab).
 *
 * @param value - The candidate value.
 * @returns Whether it is allowed.
 */
function headerOracle(value: string): boolean {
  if (new TextEncoder().encode(value).length > MAX_HEADER_BYTES) return false;
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    if (!(code === 0x09 || (code >= 0x20 && code <= 0x7e))) return false;
  }
  return true;
}

/**
 * Applies one to three random splices or deletions to a header value.
 *
 * @param input - Seed text.
 * @param rand - The PRNG.
 * @returns The mutated text.
 */
function mutateHeader(input: string, rand: () => number): string {
  let out = input;
  for (let n = 1 + Math.floor(rand() * 3); n > 0; n--) {
    const at = Math.floor(rand() * (out.length + 1));
    out =
      rand() < 0.6
        ? out.slice(0, at) + pick(HEADER_FRAGMENTS, rand) + out.slice(at)
        : out.slice(0, at) + out.slice(at + 1 + Math.floor(rand() * 6));
  }
  return out;
}

/**
 * Checks both directions for one header value: a condition the host sends
 * is accepted exactly when the oracle allows it, and a response header is
 * passed on exactly when the oracle allows the value `Headers` holds.
 *
 * @param value - The header value.
 * @param where - How to reproduce it, for the failure message.
 */
function checkHeader(value: string, where: string): void {
  const label = `${where}: ${JSON.stringify(value.slice(0, 80))} (${value.length})`;
  assert.equal(headerValueOk(value), headerOracle(value), label);
  const params = {
    urls: ["https://a.example/x"],
    maxBytes: 1,
    conditions: [{ ifNoneMatch: value }],
  };
  if (value === "" || headerOracle(value)) {
    const got = checkParams(params).conditions[0]?.ifNoneMatch;
    assert.equal(got, value === "" ? undefined : value, label);
  } else {
    assert.throws(() => checkParams(params), DownloadFailure, label);
  }
  let headers: Headers;
  try {
    headers = new Headers({ etag: value, age: value });
  } catch {
    return; // `fetch` can never hand the fetcher such a header.
  }
  const held = headers.get("etag") ?? "";
  const image = { url: "u", stored: true, notModified: false };
  passHeaders(headers, image);
  const kept = held !== "" && headerOracle(held);
  assert.deepEqual(
    image,
    kept
      ? { url: "u", stored: true, notModified: false, etag: held, age: held }
      : {
          url: "u",
          stored: true,
          notModified: false,
        },
    label,
  );
}

test("header values replay their corpus against the oracle", () => {
  for (const [i, value] of HEADERS.entries()) checkHeader(value, `header seed ${i}`);
});

test("header values agree with the oracle when mutated", () => {
  const rand = prng(SEED ^ 0x5bd1e995);
  for (let i = 0; i < ITERATIONS; i++) {
    checkHeader(mutateHeader(pick(HEADERS, rand), rand), `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});

/** Fragments a `Content-Type` mutation splices in. */
const TYPE_FRAGMENTS: readonly string[] = [
  "audio/",
  "image/",
  "video/mp4",
  "application/ogg",
  "octet-stream",
  "text/html",
  "/",
  ";",
  ",",
  " ",
  "\t",
  "\u00a0",
  "=",
  '"',
  "+",
  "X",
  "é",
];

/**
 * The type oracle: whether a body answered with `contentType` is kept for
 * `media`. Written from the fetcher's documented lists: no type, or an
 * empty one, is kept (the host checks the bytes either way); otherwise the
 * media type (RFC 9110: the text before the first `;`, optional whitespace
 * being spaces and tabs, compared without ASCII case) must be an `image/`
 * type for an image, an `audio/` type, `video/mp4` or `application/ogg`
 * for audio, or `application/octet-stream` / `binary/octet-stream` for
 * either.
 *
 * @param contentType - The header as `Headers` holds it, or `null`.
 * @param media - What was asked for.
 * @returns Whether the body is kept.
 */
function typeOracle(contentType: string | null, media: "image" | "audio"): boolean {
  if (contentType === null) return true;
  const semi = contentType.indexOf(";");
  let type = semi === -1 ? contentType : contentType.slice(0, semi);
  while (type.startsWith(" ") || type.startsWith("\t")) type = type.slice(1);
  while (type.endsWith(" ") || type.endsWith("\t")) type = type.slice(0, -1);
  type = type.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
  if (type === "" || type === "application/octet-stream" || type === "binary/octet-stream") {
    return true;
  }
  if (media === "image") return type.slice(0, 6) === "image/";
  return type.slice(0, 6) === "audio/" || type === "video/mp4" || type === "application/ogg";
}

/**
 * Applies one to three random splices or deletions to a type.
 *
 * @param input - Seed text.
 * @param rand - The PRNG.
 * @returns The mutated text.
 */
function mutateType(input: string, rand: () => number): string {
  let out = input;
  for (let n = 1 + Math.floor(rand() * 3); n > 0; n--) {
    const at = Math.floor(rand() * (out.length + 1));
    out =
      rand() < 0.6
        ? out.slice(0, at) + pick(TYPE_FRAGMENTS, rand) + out.slice(at)
        : out.slice(0, at) + out.slice(at + 1 + Math.floor(rand() * 6));
  }
  return out;
}

/**
 * Checks one answer type for both kinds: the predicates, and `fetchOne`
 * keeping the body exactly when the oracle allows it.
 *
 * @param value - The `Content-Type` as sent.
 * @param where - How to reproduce it, for the failure message.
 */
async function checkType(value: string, where: string): Promise<void> {
  let headers: Headers;
  try {
    headers = new Headers({ "content-type": value });
  } catch {
    return; // `fetch` can never hand the fetcher such a header.
  }
  const held = headers.get("content-type");
  const label = `${where}: ${JSON.stringify(held)}`;
  assert.equal(maybeImage(held), typeOracle(held, "image"), `${label} image`);
  assert.equal(maybeAudio(held), typeOracle(held, "audio"), `${label} audio`);
  for (const media of ["image", "audio"] as const) {
    let accept: string | undefined;
    const fetch: Fetch = (_url, init) => {
      accept = new Headers(init.headers).get("accept") ?? undefined;
      return Promise.resolve(new Response(new Uint8Array([1, 2]), { headers }));
    };
    const { sink: into, keys } = sink();
    const answer = await fetchOne(
      { fetch, version: VERSION },
      "https://a.example/sample",
      0,
      8,
      into,
      {},
      media,
    );
    assert.equal(accept, media === "audio" ? "audio/*" : "image/*", `${label} ${media}`);
    assert.equal(answer.stored, typeOracle(held, media), `${label} ${media}`);
    assert.equal(keys.length, answer.stored ? 1 : 0, `${label} ${media}`);
  }
}

test("answer types replay their corpus against the oracle", async () => {
  for (const [i, value] of CONTENT_TYPES.entries()) await checkType(value, `type seed ${i}`);
});

test("answer types agree with the oracle when mutated", async () => {
  const rand = prng(SEED ^ 0x27d4eb2f);
  const rounds = Math.max(1, Math.floor(ITERATIONS / 3));
  for (let i = 0; i < rounds; i++) {
    await checkType(
      mutateType(pick(CONTENT_TYPES, rand), rand),
      `FUZZ_SEED=${SEED} iteration ${i}`,
    );
  }
});

test("media accepts only the kinds the ABI names", () => {
  const rand = prng(SEED ^ 0x165667b1);
  const seeds: readonly unknown[] = ["image", "audio", undefined, "", "Audio", 1, null, {}];
  for (let i = 0; i < ITERATIONS; i++) {
    const seed = pick(seeds, rand);
    const media = typeof seed === "string" && rand() < 0.7 ? mutateType(seed, rand) : seed;
    const where = `FUZZ_SEED=${SEED} iteration ${i}: ${JSON.stringify(media)}`;
    const params = { urls: ["https://a.example/x"], maxBytes: 1, media };
    // An absent `media` (undefined or null) is an image, as before it existed.
    if (media === undefined || media === null || media === "image" || media === "audio") {
      assert.equal(checkParams(params).media, media ?? "image", where);
    } else {
      assert.throws(() => checkParams(params), DownloadFailure, where);
    }
  }
});

/** The range the `Content-Range` checks ask for: bytes 2 to 5. */
const RANGE = { start: 2, length: 4 };

/** Fragments a `Content-Range` mutation splices in. */
const RANGE_FRAGMENTS: readonly string[] = [
  "bytes",
  " ",
  "\t",
  "\u00a0",
  "-",
  "/",
  "*",
  "=",
  ",",
  "+",
  "0",
  "2",
  "5",
  "6",
  "1e3",
  "0x2",
  "9007199254740993",
];

/** Decimal digits, for {@link rangeOracle}. */
const DIGITS = "0123456789";

/**
 * The range oracle: the complete length a `Content-Range` states for
 * {@link RANGE}. Written from RFC 9110's `range-resp`: the unit `bytes`
 * without ASCII case, one space, `first "-" last "/" complete`, each only
 * digits, read as exact integers. The fetcher takes at most 15 digits, which
 * a number holds exactly.
 *
 * @param value - The header as `Headers` holds it, or `null`.
 * @returns The complete length, or `undefined` when the answer is not
 *   exactly the range asked for.
 */
function rangeOracle(value: string | null): number | undefined {
  if (value === null || value.slice(0, 6).toLowerCase() !== "bytes ") return undefined;
  const [span, complete, ...more] = value.slice(6).split("/");
  const [first, last, ...extra] = (span ?? "").split("-");
  if (more.length > 0 || extra.length > 0) return undefined;
  const numbers: bigint[] = [];
  for (const text of [first, last, complete]) {
    if (text === undefined || text === "" || text.length > 15) return undefined;
    if ([...text].some((ch) => !DIGITS.includes(ch))) return undefined;
    numbers.push(BigInt(text));
  }
  const [from, to, size] = numbers as [bigint, bigint, bigint];
  return from === 2n && to === 5n && size > to ? Number(size) : undefined;
}

/**
 * Checks one `Content-Range`: what `completeLength` reads, and `fetchOne`
 * keeping a `206` body exactly when the oracle allows it, and never a `200`.
 *
 * @param value - The `Content-Range` as sent.
 * @param where - How to reproduce it, for the failure message.
 */
async function checkContentRange(value: string, where: string): Promise<void> {
  let headers: Headers;
  try {
    headers = new Headers({ "content-range": value, "content-type": "audio/mp4" });
  } catch {
    return; // `fetch` can never hand the fetcher such a header.
  }
  const held = headers.get("content-range");
  const label = `${where}: ${JSON.stringify(held)}`;
  const want = rangeOracle(held);
  assert.equal(completeLength(headers, RANGE), want, label);
  for (const status of [206, 200]) {
    let asked: string | null = null;
    const fetch: Fetch = (_url, init) => {
      asked = new Headers(init.headers).get("range");
      return Promise.resolve(new Response(new Uint8Array([1, 2, 3, 4]), { status, headers }));
    };
    const { sink: into, keys } = sink();
    const answer = await fetchOne(
      { fetch, version: VERSION },
      "https://a.example/sample",
      0,
      4,
      into,
      {},
      "audio",
      RANGE,
    );
    const kept = status === 206 ? want : undefined;
    assert.equal(asked, "bytes=2-5", label);
    assert.equal(answer.stored, kept !== undefined, `${label} ${status}`);
    assert.equal(answer.completeLength, kept, `${label} ${status}`);
    assert.equal(keys.length, answer.stored ? 1 : 0, `${label} ${status}`);
  }
}

test("content ranges replay their corpus against the oracle", async () => {
  for (const [i, value] of CONTENT_RANGES.entries()) {
    await checkContentRange(value, `range seed ${i}`);
  }
});

test("content ranges agree with the oracle when mutated", async () => {
  const rand = prng(SEED ^ 0x3c6ef372);
  const rounds = Math.max(1, Math.floor(ITERATIONS / 3));
  for (let i = 0; i < rounds; i++) {
    let value = pick(CONTENT_RANGES, rand);
    for (let n = 1 + Math.floor(rand() * 3); n > 0; n--) {
      const at = Math.floor(rand() * (value.length + 1));
      value =
        rand() < 0.6
          ? value.slice(0, at) + pick(RANGE_FRAGMENTS, rand) + value.slice(at)
          : value.slice(0, at) + value.slice(at + 1 + Math.floor(rand() * 3));
    }
    await checkContentRange(value, `FUZZ_SEED=${SEED} iteration ${i}`);
  }
});
