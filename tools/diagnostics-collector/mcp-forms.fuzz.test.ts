// The MCP consent and Connected agents forms (fuzzing ADR decision 6): seed
// corpus replay and seeded mutation of the consent (`corpus/consent_form/`)
// and revoke (`corpus/revoke_form/`) bodies against an oracle that splits and
// decodes the body by hand, and of client redirect URIs
// (`corpus/redirect_uri/`) against the shape a CSP `form-action` source must
// keep.
//
// - parseConsentForm decides whether a member approves an agent, and whether
//   it gets sealed report access.
// - parseRevokeForm decides which approval a member revokes.
// - formActionSources puts client-chosen text into a response header.

import assert from "node:assert/strict";
import { describe, it } from "vitest";
import {
  MAX_FORM_CHARS,
  formActionSources,
  parseConsentForm,
  parseRevokeForm,
} from "./mcp-oauth.ts";
import { choose, mutate, rng, seed, seeds } from "./test-support/fuzz.ts";

const FORM = "application/x-www-form-urlencoded";

/**
 * Decodes one form component by hand: `+` is a space, `%XX` with two hex
 * digits is a byte, anything else stays, and the bytes are read as UTF-8
 * with replacement characters.
 *
 * @param text - Raw component.
 * @returns The decoded text.
 */
function decodeComponent(text: string): string {
  const raw = new TextEncoder().encode(text.replace(/\+/g, " "));
  const out: number[] = [];
  const hex = (b: number | undefined): number => {
    if (b === undefined) return -1;
    const c = String.fromCharCode(b);
    return /^[0-9A-Fa-f]$/.test(c) ? parseInt(c, 16) : -1;
  };
  for (let i = 0; i < raw.length; i++) {
    const b = raw[i] ?? 0;
    const hi = hex(raw[i + 1]);
    const lo = hex(raw[i + 2]);
    if (b === 37 && hi >= 0 && lo >= 0) {
      out.push(hi * 16 + lo);
      i += 2;
    } else {
      out.push(b);
    }
  }
  return new TextDecoder().decode(new Uint8Array(out));
}

/**
 * Splits a form body by hand into `[name, value]` pairs, in order.
 *
 * @param body - Form body.
 * @returns The pairs.
 */
function pairs(body: string): [string, string][] {
  return body
    .split("&")
    .filter((p) => p !== "")
    .map((p): [string, string] => {
      const eq = p.indexOf("=");
      return eq < 0
        ? [decodeComponent(p), ""]
        : [decodeComponent(p.slice(0, eq)), decodeComponent(p.slice(eq + 1))];
    });
}

/**
 * Oracle: the fields of a form that names only allowed keys, each once.
 *
 * @param body - Form body.
 * @param keys - Allowed keys.
 * @returns Field values, or null.
 */
function fields(body: string, keys: string[]): Record<string, string> | null {
  if (body.length > MAX_FORM_CHARS) return null;
  const out: Record<string, string> = {};
  for (const [k, v] of pairs(body)) {
    if (!keys.includes(k) || Object.hasOwn(out, k)) return null;
    out[k] = v;
  }
  return out;
}

/** Whether every character is base64url. */
const B64URL = (t: string, n: number): boolean =>
  t.length === n && [...t].every((c) => /[A-Za-z0-9_-]/.test(c));

/**
 * Checks parseConsentForm against the oracle.
 *
 * @param body - Body.
 * @param label - Input name for failure messages.
 */
function checkConsent(body: string, label: string): void {
  const got = parseConsentForm(FORM, body);
  const f = fields(body, ["handle", "decision", "sealed"]);
  let want = null;
  if (
    f &&
    B64URL(f.handle ?? "", 43) &&
    (f.decision === "approve" || f.decision === "deny") &&
    (f.sealed === undefined || f.sealed === "on")
  ) {
    want = { handle: f.handle, approve: f.decision === "approve", sealed: f.sealed === "on" };
  }
  assert.deepEqual(got, want, label);
  // Any other content type is refused outright.
  assert.equal(parseConsentForm("text/plain", body), null, label);
  assert.equal(parseConsentForm(null, body), null, label);
}

/**
 * Checks parseRevokeForm against the oracle.
 *
 * @param body - Body.
 * @param label - Input name for failure messages.
 */
function checkRevoke(body: string, label: string): void {
  const got = parseRevokeForm(FORM, body);
  const f = fields(body, ["approval"]);
  const want = f && /^[0-9a-f]{32}$/.test(f.approval ?? "") ? f.approval : null;
  assert.equal(got, want, label);
  assert.equal(parseRevokeForm("multipart/form-data", body), null, label);
}

/**
 * Checks that formActionSources yields only CSP-safe sources.
 *
 * @param uri - Client redirect URI.
 * @param label - Input name for failure messages.
 */
function checkSources(uri: string, label: string): void {
  const got = formActionSources(uri);
  const [self, extra, ...rest] = got.split(" ");
  assert.equal(self, "'self'", label);
  assert.equal(rest.length, 0, label);
  if (extra === undefined) return;
  // A scheme source, or a scheme-host-port origin with no path, quote,
  // semicolon, comma or space that could start another directive.
  assert.ok(
    /^https?:\/\/[A-Za-z0-9.:[\]-]+$/.test(extra) || /^[a-z][a-z0-9+.-]{0,31}:$/.test(extra),
    label,
  );
  if (extra.includes("//")) assert.equal(new URL(uri).origin, extra, label);
  else {
    assert.equal(new URL(uri).protocol, extra, label);
    assert.ok(!["javascript:", "data:", "vbscript:", "blob:", "file:"].includes(extra), label);
  }
}

const FRAGMENTS = [
  "&",
  "=",
  "+",
  "%",
  "%2",
  "%3D",
  "%26",
  "%zz",
  "%E2%80%8B",
  "handle=",
  "decision=",
  "sealed=",
  "grant=",
  "approval=",
  "0123456789abcdef",
  "ABCDEF",
  "scope=",
  "approve",
  "deny",
  "on",
  "AbCdEfGh",
  "_-",
  ":",
  "/",
  "//",
  "?",
  "#",
  "@",
  "[",
  "]",
  "'",
  ";",
  ",",
  " ",
  "\u0000",
  "é",
  "https:",
  "http:",
  "localhost",
];

/**
 * Replays one corpus and mutates it.
 *
 * @param target - Corpus directory.
 * @param oracle - The check.
 * @param seedNumber - PRNG seed.
 */
function fuzz(target: string, oracle: (b: string, l: string) => void, seedNumber: number): void {
  const all = seeds(target);
  for (const [name, raw] of all) oracle(raw, name);
  oracle("x".repeat(MAX_FORM_CHARS + 1), "oversized");
  const rand = rng(seedNumber);
  const inputs = all.map(([, raw]) => raw);
  for (let n = 0; n < 5000; n++) {
    const input = mutate(rand, choose(rand, inputs), FRAGMENTS);
    oracle(input, `iteration ${n}: ${JSON.stringify(input).slice(0, 300)}`);
  }
}

describe("consent form", () => {
  it("reads the seeds as documented", () => {
    assert.deepEqual(
      parseConsentForm(`${FORM}; charset=UTF-8`, seed("consent_form", "approve_sealed.txt")),
      {
        handle: "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_abcde",
        approve: true,
        sealed: true,
      },
    );
    assert.equal(
      parseConsentForm(FORM, seed("consent_form", "deny_reordered.txt"))?.approve,
      false,
    );
    for (const off of [
      "repeated_decision.txt",
      "extra_scope.txt",
      "sealed_not_on.txt",
      "short_handle.txt",
      "bad_decision.txt",
      "empty.txt",
    ]) {
      assert.equal(parseConsentForm(FORM, seed("consent_form", off)), null, off);
    }
  });

  it("holds the oracle under seeded mutation", () => fuzz("consent_form", checkConsent, 20261207));
});

describe("revoke form", () => {
  it("reads the seeds as documented", () => {
    assert.equal(
      parseRevokeForm(FORM, seed("revoke_form", "approval.txt")),
      "0123456789abcdef0123456789abcdef",
    );
    for (const off of [
      "repeated.txt",
      "encoded_slash.txt",
      "long.txt",
      "extra_key.txt",
      "upper_hex.txt",
      "old_field.txt",
    ]) {
      assert.equal(parseRevokeForm(FORM, seed("revoke_form", off)), null, off);
    }
  });

  it("holds the oracle under seeded mutation", () => fuzz("revoke_form", checkRevoke, 20261208));
});

describe("consent page form-action sources", () => {
  it("reads the seeds as documented", () => {
    assert.equal(
      formActionSources(seed("redirect_uri", "loopback.txt")),
      "'self' http://127.0.0.1:33418",
    );
    assert.equal(formActionSources(seed("redirect_uri", "ipv6.txt")), "'self' http://[::1]:8080");
    assert.equal(formActionSources(seed("redirect_uri", "custom_scheme.txt")), "'self' vscode:");
    assert.equal(formActionSources(seed("redirect_uri", "garbage.txt")), "'self'");
    assert.equal(formActionSources(seed("redirect_uri", "javascript.txt")), "'self'");
  });

  it("keeps every source CSP-safe under seeded mutation", () =>
    fuzz("redirect_uri", checkSources, 20261209));
});
