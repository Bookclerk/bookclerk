// Relay inputs: seed corpus replay and seeded mutation fuzzing.
//
// A library's registration, the return URL in it, and Hardcover's callback
// query are untrusted input (fuzzing ADR decision 6). Each parser must
// accept exactly what an independent oracle accepts, written here without
// the parser's helpers: string splitting and character tests instead of
// URLSearchParams and the shared regular expressions.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  HARDCOVER_SCOPES,
  MAX_CALLBACK_QUERY,
  MAX_CODE,
  MAX_REGISTRATION,
  MAX_RETURN_URL,
  parseCallback,
  parsePickupAuthorization,
  parseRegistration,
  parseReturnUrl,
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

/** Hosts plain http may name, by an independent spelling of the rule. */
function privateHostOracle(host: string): boolean {
  if (host === "localhost") return true;
  for (const suffix of ["local", "internal", "lan", "home.arpa", "localhost"])
    if (host.endsWith("." + suffix)) return true;
  if (host.startsWith("[")) {
    const v6 = host.slice(1, -1);
    if (v6 === "::1") return true;
    const first = v6.split(":")[0] ?? "";
    if (first.length === 4 || first.length === 3) {
      const value = Number.parseInt(first.padStart(4, "0"), 16);
      if (first.length === 4 && (value & 0xfe00) === 0xfc00) return true;
      if (first.length === 4 && (value & 0xffc0) === 0xfe80) return true;
    }
    return false;
  }
  const parts = host.split(".");
  if (parts.length === 4 && parts.every((p) => /^\d{1,3}$/.test(p))) {
    const [a, b] = parts.map(Number) as [number, number];
    return (
      a === 127 ||
      a === 10 ||
      (a === 172 && b >= 16 && b < 32) ||
      (a === 192 && b === 168) ||
      (a === 169 && b === 254) ||
      (a === 100 && b >= 64 && b < 128)
    );
  }
  return false;
}

/** Characters allowed in a path segment of a return URL. */
const SEGMENT = /^[A-Za-z0-9._~-]*$/;

/**
 * Whether a path is the sign-in route: optional non-empty prefix segments,
 * then `api/portal/sign-in/<32 lowercase hex>`, then optional segments; no
 * `.` or `..` segment anywhere (a canonical URL has none).
 *
 * @param path - Pathname.
 * @returns True when it is.
 */
function pathOracle(path: string): boolean {
  if (!path.startsWith("/")) return false;
  const segments = path.slice(1).split("/");
  if (segments.some((s) => !SEGMENT.test(s) || s === "." || s === "..")) return false;
  for (let i = 0; i + 3 < segments.length; i++) {
    if (
      segments[i] === "api" &&
      segments[i + 1] === "portal" &&
      segments[i + 2] === "sign-in" &&
      /^[0-9a-f]{32}$/.test(segments[i + 3] ?? "") &&
      segments.slice(0, i).every((s) => s !== "")
    )
      return true;
  }
  return false;
}

/**
 * Whether a host is in the canonical form the URL parser prints, for the
 * host shapes the oracle understands (anything else is refused, and the
 * check below asserts the parser refuses it too, or prints it differently).
 *
 * @param host - Host without port.
 * @returns True when canonical and understood.
 */
function canonicalHost(host: string): boolean {
  if (host.startsWith("["))
    return (
      host === "[::1]" ||
      /^\[f[c-e][0-9a-f]{2}(:[0-9a-f]{1,4}){1,7}\]$/.test(host) ||
      /^\[f[c-e][0-9a-f]{2}::([0-9a-f]{1,4}(:[0-9a-f]{1,4}){0,5})?\]$/.test(host)
    );
  const labels = host.split(".");
  if (labels.some((l) => !/^[a-z0-9-]+$/.test(l))) return false;
  const last = labels.at(-1) ?? "";
  if (/^[0-9]+$/.test(last) || /^0x[0-9a-f]*$/.test(last)) {
    return (
      labels.length === 4 &&
      labels.every((l) => /^(0|[1-9][0-9]{0,2})$/.test(l) && Number(l) <= 255)
    );
  }
  return !labels.some((l) => l.startsWith("xn--"));
}

/**
 * The return URL an independent check accepts.
 *
 * @param text - Candidate.
 * @returns True when acceptable.
 */
function returnUrlOracle(text: string): boolean {
  if (text.length > MAX_RETURN_URL) return false;
  const match = /^(https?):\/\/([^/?#@]*)(\/[^?#]*)$/.exec(text);
  if (match === null) return false;
  const [, scheme, authority, path] = match as unknown as [string, string, string, string];
  const portAt = authority.startsWith("[")
    ? authority.indexOf("]") + 1
    : authority.lastIndexOf(":");
  const host =
    portAt > 0 && authority.charAt(portAt) === ":" ? authority.slice(0, portAt) : authority;
  const hasPort = host !== authority;
  const port = hasPort ? authority.slice(host.length + 1) : "";
  if (host === "" || !canonicalHost(host)) return false;
  if (hasPort) {
    if (!/^[1-9][0-9]{0,4}$/.test(port) || Number(port) > 65535) return false;
    if ((scheme === "https" && port === "443") || (scheme === "http" && port === "80"))
      return false;
  }
  if (scheme === "http" && !privateHostOracle(host)) return false;
  return pathOracle(path);
}

/**
 * The registration an independent check accepts.
 *
 * @param body - Candidate body.
 * @returns The expected scopes and mode kind, or undefined when refused.
 */
function registrationOracle(body: string): { scopes: string[]; kind: string } | undefined {
  if (body.length > MAX_REGISTRATION) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
  const v = value as Record<string, unknown>;
  const extra = v["mode"] === "redirect" ? "returnUrl" : v["mode"] === "pickup" ? "pickupKey" : "";
  if (extra === "") return undefined;
  const keys = Object.keys(v);
  const want = new Set(["provider", "challenge", "scopes", "mode", extra]);
  if (keys.length !== 5 || keys.some((k) => !want.has(k))) return undefined;
  if (v["provider"] !== "hardcover") return undefined;
  if (typeof v["challenge"] !== "string" || !base64Of(v["challenge"], 32)) return undefined;
  const scopes = v["scopes"];
  if (!Array.isArray(scopes) || scopes.length < 1) return undefined;
  if (new Set(scopes).size !== scopes.length) return undefined;
  if (!scopes.every((s) => typeof s === "string" && HARDCOVER_SCOPES.includes(s))) return undefined;
  const detail = v[extra];
  if (typeof detail !== "string") return undefined;
  if (extra === "returnUrl" && !returnUrlOracle(detail)) return undefined;
  // A raw uncompressed point starts with byte 0x04: "B" then a character
  // whose two high bits are 0 ("A" to "P").
  if (
    extra === "pickupKey" &&
    !(base64Of(detail, 97) && detail[0] === "B" && "ABCDEFGHIJKLMNOP".includes(detail[1] ?? ""))
  )
    return undefined;
  return { scopes: scopes as string[], kind: v["mode"] as string };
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
  "pickup",
  "redirect",
  "openid",
  '"read:me"',
  "\\u0000",
  "A",
];

/** Fragments the mutator splices into URLs. */
const URL_FRAGMENTS = [
  "/",
  ".",
  "..",
  ":",
  "@",
  "?",
  "#",
  "%2e",
  "[",
  "]",
  "::1",
  "443",
  "80",
  "http",
  "s",
  "A",
  "0",
  "xn--",
  "api",
  "sign-in",
  "%",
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
    for (const [name, text] of seeds("return_url")) {
      assert.ok(parseReturnUrl(text).ok, name);
      assert.ok(returnUrlOracle(text), `${name} oracle`);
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
        assert.deepEqual(parsed.value.scopes, expected.scopes, `${name} seed ${s}: scopes`);
        assert.equal(parsed.value.mode.kind, expected.kind, `${name} seed ${s}: mode`);
      }
    }
  });

  it("agrees with the return URL oracle under mutation", () => {
    const corpus = seeds("return_url");
    for (let s = 1; s <= 8000; s++) {
      const rand = rng(s);
      const [name, text] = choose(rand, corpus);
      const url = mutate(rand, text, URL_FRAGMENTS);
      const parsed = parseReturnUrl(url);
      const expected = returnUrlOracle(url);
      // The oracle knows fewer host spellings than the URL Standard; where it
      // refuses a URL the parser accepts, the URL must at least be one the
      // parser printed itself and whose host the oracle cannot judge.
      if (parsed.ok && !expected) {
        assert.equal(parsed.value.href, url, `${name} seed ${s}: canonical`);
        assert.ok(
          !canonicalHost(new URL(url).hostname),
          `${name} seed ${s}: oracle refused ${url}`,
        );
        continue;
      }
      assert.equal(parsed.ok, expected, `${name} seed ${s}: ${url}`);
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
    assert.deepEqual(parseRegistration('{"mode":"x"}'), { ok: false, reason: "mode" });
    assert.deepEqual(parseReturnUrl("x".repeat(MAX_RETURN_URL + 1)), {
      ok: false,
      reason: "too_long",
    });
    assert.deepEqual(parseReturnUrl("not a url"), { ok: false, reason: "url" });
    assert.deepEqual(parseReturnUrl("HTTPS://a.example/"), { ok: false, reason: "not_canonical" });
    assert.deepEqual(
      parseReturnUrl("http://example.org/api/portal/sign-in/0123456789abcdef0123456789abcdef"),
      {
        ok: false,
        reason: "scheme",
      },
    );
    assert.deepEqual(parseReturnUrl("https://example.org/elsewhere"), {
      ok: false,
      reason: "path",
    });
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
