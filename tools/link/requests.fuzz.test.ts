// Relay inputs: seed corpus replay and seeded mutation fuzzing.
//
// A library's registration and pickup request and Hardcover's callback query
// are untrusted input (fuzzing ADR decision 6). Each parser must
// accept exactly what an independent oracle accepts, written here without
// the parser's helpers: string splitting and character tests instead of
// URLSearchParams and the shared regular expressions.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  HARDCOVER_SCOPES,
  MAX_CALLBACK_QUERY,
  MAX_CODE,
  MAX_PICKUP_REQUEST,
  MAX_REGISTRATION,
  parseCallback,
  parsePickupAuthorization,
  parsePickupRequest,
  parseRegistration,
} from "./requests.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** Base64url alphabet. */
const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/**
 * Whether text is canonical unpadded base64url of `bytes` bytes, checked
 * by counting bits rather than by decoding.
 *
 * @param text - Candidate.
 * @param bytes - Length.
 * @returns True when canonical.
 */
function base64Of(text: string, bytes: number): boolean {
  const chars = Math.ceil((bytes * 8) / 6);
  if (text.length !== chars) return false;
  for (const ch of text) if (!B64.includes(ch)) return false;
  const spare = chars * 6 - bytes * 8;
  const last = B64.indexOf(text.charAt(chars - 1));
  return (last & ((1 << spare) - 1)) === 0;
}

/**
 * The registration an independent check accepts.
 *
 * @param body - Candidate body.
 * @returns The expected scopes, or undefined when refused.
 */
function registrationOracle(body: string): string[] | undefined {
  if (body.length > MAX_REGISTRATION) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const v = value as Record<string, unknown>;
  const keys = Object.keys(v);
  const want = new Set(["provider", "challenge", "scopes", "pickupKey"]);
  if (keys.length !== 4 || keys.some((k) => !want.has(k))) return undefined;
  if (v["provider"] !== "hardcover") return undefined;
  if (typeof v["challenge"] !== "string" || !base64Of(v["challenge"], 32)) return undefined;
  const scopes = v["scopes"];
  if (!Array.isArray(scopes) || scopes.length < 1) return undefined;
  if (new Set(scopes).size !== scopes.length) return undefined;
  if (!scopes.every((s) => typeof s === "string" && HARDCOVER_SCOPES.includes(s))) return undefined;
  const key = v["pickupKey"];
  // A raw uncompressed point starts with byte 0x04: "B" then a character
  // whose two high bits are 0 ("A" to "P").
  if (
    typeof key !== "string" ||
    !(base64Of(key, 97) && key[0] === "B" && "ABCDEFGHIJKLMNOP".includes(key[1] ?? ""))
  )
    return undefined;
  return scopes as string[];
}

/**
 * The pickup request an independent check accepts: one string under
 * `code`, eight capital letters, none of them a vowel or `Y`.
 *
 * @param body - Candidate body.
 * @returns The code, or undefined when refused.
 */
function pickupOracle(body: string): string | undefined {
  if (body.length > MAX_PICKUP_REQUEST) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const entries = Object.entries(value);
  const [key, code] = entries[0] ?? [];
  if (entries.length !== 1 || key !== "code" || typeof code !== "string") return undefined;
  return /^(?![^]*[AEIOUY])[A-Z]{8}$/.test(code) ? code : undefined;
}

/**
 * Percent-decodes one form-encoded component as the URL Standard does:
 * `+` is a space, valid `%HH` is a byte, anything else is its UTF-8, and
 * the bytes are read as UTF-8 with replacement.
 *
 * @param text - Component.
 * @returns Decoded text.
 */
function formDecode(text: string): string {
  const bytes: number[] = [];
  const utf8 = new TextEncoder();
  for (let i = 0; i < text.length;) {
    const ch = text.charAt(i);
    if (ch === "+") {
      bytes.push(32);
      i++;
    } else if (ch === "%" && /^[0-9A-Fa-f]{2}$/.test(text.slice(i + 1, i + 3))) {
      bytes.push(Number.parseInt(text.slice(i + 1, i + 3), 16));
      i += 3;
    } else {
      const cp = text.codePointAt(i) ?? 0;
      const s = String.fromCodePoint(cp);
      bytes.push(...utf8.encode(s));
      i += s.length;
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

/**
 * The callback an independent check accepts.
 *
 * @param search - Query string.
 * @returns The fields expected, or undefined when refused.
 */
function callbackOracle(search: string): Record<string, string> | undefined {
  if (search.length > MAX_CALLBACK_QUERY) return undefined;
  const body = search.startsWith("?") ? search.slice(1) : search;
  const fields: Record<string, string> = {};
  const names: string[] = [];
  for (const pair of body.split("&")) {
    if (pair === "") continue;
    const at = pair.indexOf("=");
    const name = formDecode(at < 0 ? pair : pair.slice(0, at));
    const value = formDecode(at < 0 ? "" : pair.slice(at + 1));
    if (names.includes(name)) return undefined;
    names.push(name);
    fields[name] = value;
  }
  const state = fields["state"];
  if (state === undefined || !base64Of(state, 16)) return undefined;
  const ok = (s: string | undefined): boolean =>
    s !== undefined &&
    s.length >= 1 &&
    s.length <= MAX_CODE &&
    [...s].every((c) => c >= " " && c <= "~");
  if ("error" in fields) {
    const allowed = ["error", "error_description", "error_uri", "iss", "state"];
    if (names.some((n) => !allowed.includes(n)) || !ok(fields["error"])) return undefined;
    return { kind: "error", error: fields["error"] ?? "", state };
  }
  if (names.length !== 3 || !ok(fields["code"]) || !ok(fields["iss"])) return undefined;
  return { kind: "code", code: fields["code"] ?? "", state, iss: fields["iss"] ?? "" };
}

/** Fragments the mutator splices into JSON bodies. */
const JSON_FRAGMENTS = [
  '"',
  ",",
  "{",
  "}",
  "[",
  "]",
  ":",
  "null",
  "code",
  "BCDFGHJK",
  "openid",
  '"read:me"',
  "\\u0000",
  "A",
];

/** Fragments the mutator splices into query strings. */
const QUERY_FRAGMENTS = [
  "&",
  "=",
  "+",
  "%",
  "%41",
  "%zz",
  "state",
  "code",
  "iss",
  "error",
  "?",
  "%C3%A9",
  "A",
  "é",
];

describe("relay input fuzz", () => {
  it("replays the seed corpora", () => {
    for (const [name, text] of seeds("registration")) {
      assert.ok(parseRegistration(text).ok, name);
      assert.ok(registrationOracle(text) !== undefined, `${name} oracle`);
    }
    for (const [name, text] of seeds("pickup")) {
      assert.ok(parsePickupRequest(text).ok, name);
      assert.ok(pickupOracle(text) !== undefined, `${name} oracle`);
    }
    for (const [name, text] of seeds("callback")) {
      assert.ok(parseCallback(text).ok, name);
      assert.ok(callbackOracle(text) !== undefined, `${name} oracle`);
    }
  });

  it("agrees with the registration oracle under mutation", () => {
    const corpus = seeds("registration");
    for (let s = 1; s <= 6000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const body = mutate(rand, text, JSON_FRAGMENTS);
      const parsed = parseRegistration(body);
      const expected = registrationOracle(body);
      assert.equal(parsed.ok, expected !== undefined, `${name} seed ${s}: ${body}`);
      if (parsed.ok && expected !== undefined) {
        assert.deepEqual(parsed.value.scopes, expected, `${name} seed ${s}: scopes`);
        assert.equal(parsed.value.pickupKey.length, 97, `${name} seed ${s}: key`);
      }
    }
  });

  it("agrees with the pickup oracle under mutation", () => {
    const corpus = seeds("pickup");
    for (let s = 1; s <= 8000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const body = mutate(rand, text, JSON_FRAGMENTS);
      const parsed = parsePickupRequest(body);
      const expected = pickupOracle(body);
      assert.equal(parsed.ok ? parsed.value : undefined, expected, `${name} seed ${s}: ${body}`);
    }
  });

  it("agrees with the callback oracle under mutation", () => {
    const corpus = seeds("callback");
    for (let s = 1; s <= 8000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const query = mutate(rand, text, QUERY_FRAGMENTS);
      const parsed = parseCallback(query);
      const expected = callbackOracle(query);
      assert.equal(parsed.ok, expected !== undefined, `${name} seed ${s}: ${query}`);
      if (parsed.ok && expected !== undefined)
        assert.deepEqual({ ...parsed.value }, expected, `${name} seed ${s}: fields`);
    }
  });

  it("gives a reason for each refusal", () => {
    assert.deepEqual(parseRegistration("x".repeat(MAX_REGISTRATION + 1)), {
      ok: false,
      reason: "too_long",
    });
    assert.deepEqual(parseRegistration("{"), { ok: false, reason: "json" });
    assert.deepEqual(parseRegistration("[]"), { ok: false, reason: "shape" });
    assert.deepEqual(parseRegistration('{"mode":"x"}'), { ok: false, reason: "shape" });
    assert.deepEqual(parsePickupRequest(" ".repeat(MAX_PICKUP_REQUEST + 1)), {
      ok: false,
      reason: "too_long",
    });
    assert.deepEqual(parsePickupRequest("{"), { ok: false, reason: "json" });
    assert.deepEqual(parsePickupRequest('{"code":"BCDFGHJK","x":1}'), {
      ok: false,
      reason: "shape",
    });
    assert.deepEqual(parsePickupRequest('{"code":"bcdf-ghjk"}'), { ok: false, reason: "code" });
    assert.deepEqual(parseCallback("?" + "a".repeat(MAX_CALLBACK_QUERY)), {
      ok: false,
      reason: "too_long",
    });
    assert.deepEqual(parseCallback("code=a"), { ok: false, reason: "state" });
    assert.equal(parsePickupAuthorization(null), undefined);
    assert.equal(parsePickupAuthorization("Basic abc"), undefined);
    assert.equal(parsePickupAuthorization("Bearer short"), undefined);
    const secret = "A".repeat(42) + "E";
    assert.equal(parsePickupAuthorization(`Bearer ${secret}`), secret);
  });
});
