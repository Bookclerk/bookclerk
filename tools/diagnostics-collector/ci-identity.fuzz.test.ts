// Seeded fuzz tests for the GitHub Actions identity token boundary
// (ci-identity.ts), replaying corpus/ci_token, corpus/ci_jwks and
// corpus/ci_claims and mutating them:
//
// - parseJwt splits the bearer token any caller of /ci/sealed sends.
// - parseJwks reads GitHub's key set; its keys decide which signatures pass.
// - ciIdentity checks a verified token's claims; its result decides which
//   workflow a sealed report is filed under and whether it is accepted.
//
// Each is checked against an oracle that restates its rules with other
// means (Node's base64url decoder, string splitting instead of the
// implementation's regular expressions).

import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { describe, it } from "vitest";
import {
  ACTIONS_ISSUER,
  CLOCK_SKEW_SECONDS,
  MAX_JWKS_CHARS,
  MAX_TOKEN_CHARS,
  ciIdentity,
  parseJwks,
  parseJwt,
  type CiIdentity,
} from "./ci-identity.ts";
import type { JsonObject } from "./json.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** The audience the claims seeds were made for. */
const AUDIENCE = "https://diagnostics.example.test";

/** The repository the claims seeds were made for. */
const REPOSITORY = "Bookclerk/bookclerk";

/**
 * Whether a value is a plain JSON object.
 *
 * @param v - Any value.
 * @returns True for a non-null, non-array object.
 */
function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * Oracle base64url decoder: the alphabet without padding, a length that is
 * not 1 more than a multiple of 4, decoded by Node.
 *
 * @param text - Any value.
 * @returns The bytes, or null.
 */
function b64url(text: unknown): Buffer | null {
  if (typeof text !== "string" || text === "") return null;
  for (const ch of text) if (!/[A-Za-z0-9_-]/.test(ch)) return null;
  if (text.length % 4 === 1) return null;
  return Buffer.from(text, "base64url");
}

/**
 * Oracle JSON object segment.
 *
 * @param text - Segment.
 * @returns The object, or null.
 */
function objectSegment(text: string): Record<string, unknown> | null {
  const bytes = b64url(text);
  if (bytes === null) return null;
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(bytes));
  } catch {
    return null;
  }
  return isObj(value) ? value : null;
}

/**
 * Whether a key ID is acceptable: 1 to 128 of letters, digits, `.`, `_`, `-`.
 *
 * @param kid - Any value.
 * @returns True when acceptable.
 */
function kidOk(kid: unknown): kid is string {
  if (typeof kid !== "string" || kid.length < 1 || kid.length > 128) return false;
  return [...kid].every((ch) => "._-".includes(ch) || /^[A-Za-z0-9]$/.test(ch));
}

/**
 * Oracle for parseJwt.
 *
 * @param token - Input.
 * @param label - Failure label.
 */
function checkJwt(token: string, label: string): void {
  const got = parseJwt(token);
  let want: { kid: string; signingInput: string; sigLen: number } | null = null;
  const parts = token.split(".");
  if (token.length <= MAX_TOKEN_CHARS && parts.length === 3) {
    const [h = "", p = "", s = ""] = parts;
    const header = objectSegment(h);
    const claims = objectSegment(p);
    const sig = b64url(s);
    if (
      header !== null &&
      header.alg === "RS256" &&
      !Object.hasOwn(header, "crit") &&
      (header.typ === undefined || header.typ === "JWT") &&
      kidOk(header.kid) &&
      claims !== null &&
      sig !== null &&
      (sig.length === 256 || sig.length === 512)
    )
      want = { kid: header.kid, signingInput: `${h}.${p}`, sigLen: sig.length };
  }
  if (want === null) {
    assert.equal(got, null, label);
    return;
  }
  assert.ok(got, label);
  assert.equal(got.kid, want.kid, label);
  assert.equal(got.signingInput, want.signingInput, label);
  assert.equal(got.signature.length, want.sigLen, label);
  assert.deepEqual(Buffer.from(got.signature), Buffer.from(parts[2] ?? "", "base64url"), label);
}

/**
 * Oracle for parseJwks.
 *
 * @param text - Input.
 * @param label - Failure label.
 */
function checkJwks(text: string, label: string): void {
  const got = parseJwks(text);
  let doc: unknown = undefined;
  if (text.length <= MAX_JWKS_CHARS) {
    try {
      doc = JSON.parse(text);
    } catch {
      doc = undefined;
    }
  }
  if (!isObj(doc) || !Array.isArray(doc.keys)) {
    assert.equal(got, null, label);
    return;
  }
  const seen = new Map<string, number>();
  const kept = new Map<string, { n: string; e: string }>();
  for (const k of doc.keys) {
    if (!isObj(k) || k.kty !== "RSA" || !kidOk(k.kid)) continue;
    if (k.use !== undefined && k.use !== "sig") continue;
    if (k.alg !== undefined && k.alg !== "RS256") continue;
    const n = b64url(k.n);
    const e = b64url(k.e);
    if (n === null || e === null) continue;
    if (n.length < 256 || n.length > 512 || n[0] === 0) continue;
    if (e.length < 1 || e.length > 4 || e[0] === 0) continue;
    seen.set(k.kid, (seen.get(k.kid) ?? 0) + 1);
    kept.set(k.kid, { n: String(k.n), e: String(k.e) });
  }
  assert.ok(got, label);
  const want = [...kept].filter(([kid]) => seen.get(kid) === 1);
  assert.deepEqual([...got.keys()].sort(), want.map(([kid]) => kid).sort(), label);
  for (const [kid, { n, e }] of want) {
    assert.deepEqual(got.get(kid), { kty: "RSA", n, e, alg: "RS256", ext: true }, label);
  }
}

/**
 * Whether a value is a whole number JavaScript represents exactly.
 *
 * @param v - Any value.
 * @returns True for a safe integer.
 */
function whole(v: unknown): v is number {
  return typeof v === "number" && Number.isSafeInteger(v);
}

/**
 * Oracle reading of a positive decimal claim: 1 to 16 digits, no leading 0.
 *
 * @param v - Any value.
 * @returns The number, or null.
 */
function decimal(v: unknown): number | null {
  if (typeof v !== "string" || v.length < 1 || v.length > 16 || v[0] === "0") return null;
  if (![...v].every((ch) => ch >= "0" && ch <= "9")) return null;
  const n = Number(v);
  return Number.isSafeInteger(n) ? n : null;
}

/**
 * Whether a name is 1 to `max` of letters, digits and the given punctuation.
 *
 * @param s - Name.
 * @param max - Longest allowed.
 * @param punct - Punctuation allowed.
 * @returns True when it fits.
 */
function nameOk(s: string, max: number, punct: string): boolean {
  return (
    s.length >= 1 &&
    s.length <= max &&
    [...s].every((ch) => punct.includes(ch) || /^[A-Za-z0-9]$/.test(ch))
  );
}

/**
 * Oracle for ciIdentity's rules, in the same order of checks.
 *
 * @param claims - Claims.
 * @param now - Unix ms.
 * @returns The identity or the reason.
 */
function expectedIdentity(claims: Record<string, unknown>, now: number): CiIdentity | string {
  const nowS = Math.floor(now / 1000);
  if (claims.iss !== ACTIONS_ISSUER) return "issuer";
  if (claims.aud !== AUDIENCE) return "audience";
  if (!whole(claims.exp) || claims.exp <= nowS) return "expired";
  if (!whole(claims.iat) || claims.iat > nowS + CLOCK_SKEW_SECONDS) return "issued";
  if (claims.nbf !== undefined && (!whole(claims.nbf) || claims.nbf > nowS + CLOCK_SKEW_SECONDS))
    return "not yet valid";
  const repo = claims.repository;
  if (typeof repo !== "string" || repo.toLowerCase() !== REPOSITORY.toLowerCase())
    return "repository";
  const jwr = claims.workflow_ref;
  if (typeof jwr !== "string") return "workflow";
  const at = jwr.split("@");
  if (at.length !== 2) return "workflow";
  const [path = "", ref = ""] = at;
  const segs = path.split("/");
  if (segs.length !== 5) return "workflow";
  const [owner = "", name = "", dotGithub, workflows, file = ""] = segs;
  if (dotGithub !== ".github" || workflows !== "workflows") return "workflow";
  if (!nameOk(owner, 100, "_.-") || !nameOk(name, 100, "_.-")) return "workflow";
  const ext = file.endsWith(".yaml") ? ".yaml" : file.endsWith(".yml") ? ".yml" : null;
  if (ext === null || !nameOk(file.slice(0, -ext.length), 100, "_.-")) return "workflow";
  if (!ref.startsWith("refs/heads/") || !nameOk(ref.slice("refs/heads/".length), 200, "._/-"))
    return "workflow";
  if (`${owner}/${name}`.toLowerCase() !== repo.toLowerCase() || ref.includes(".."))
    return "workflow";
  if (claims.job_workflow_ref !== undefined && claims.job_workflow_ref !== jwr) return "workflow";
  if (claims.ref !== ref) return "ref";
  const sha = claims.sha;
  if (
    typeof sha !== "string" ||
    sha.length !== 40 ||
    ![...sha].every((c) => "0123456789abcdef".includes(c))
  )
    return "sha";
  const runId = decimal(claims.run_id);
  const runAttempt = decimal(claims.run_attempt);
  if (runId === null || runAttempt === null) return "run";
  return { repository: repo, workflow: `.github/workflows/${file}`, ref, sha, runId, runAttempt };
}

/**
 * Checks ciIdentity against the oracle.
 *
 * @param claims - Claims.
 * @param now - Unix ms.
 * @param label - Failure label.
 */
function checkClaims(claims: Record<string, unknown>, now: number, label: string): void {
  assert.deepEqual(
    ciIdentity(claims as JsonObject, { audience: AUDIENCE, repository: REPOSITORY, now }),
    expectedIdentity(claims, now),
    label,
  );
}

const TOKEN_FRAGMENTS = [".", "-", "_", "=", "+", "/", "A", "AAAA", "eyJ", "e30", "W10", " ", "é"];

const JWKS_FRAGMENTS = [
  '"kty":',
  '"RSA"',
  '"EC"',
  '"kid":',
  '"a"',
  '"use":',
  '"sig"',
  '"enc"',
  '"alg":',
  '"RS256"',
  '"n":',
  '"e":',
  '"AQAB"',
  '"AAEAAQ"',
  "null",
  "{}",
  "[]",
  ",",
  ":",
  '"',
  "{",
  "}",
  "-",
  "_",
];

const CLAIM_FRAGMENTS = [
  '"refs/heads/main"',
  '"refs/heads/a/../b"',
  '"refs/pull/1/merge"',
  "@",
  "/",
  "..",
  ".yml",
  ".yaml",
  ".github/workflows/",
  "Bookclerk",
  "BOOKCLERK",
  "evil",
  '"1"',
  '"01"',
  '"0"',
  "1796306400",
  "1796306700",
  "1e400",
  "-1",
  "1.5",
  "null",
  "[]",
  "{}",
  ",",
  ":",
  '"',
  "é",
  " ",
];

describe("parseJwt", () => {
  it("replays the seed corpus", () => {
    const all = seeds("ci_token");
    for (const [name, raw] of all) checkJwt(raw, name);
    assert.ok(parseJwt(all.find(([n]) => n === "valid_2048.txt")?.[1]));
    assert.equal(parseJwt(all.find(([n]) => n === "alg_none.txt")?.[1]), null);
    assert.equal(parseJwt(42), null);
    assert.equal(parseJwt("a".repeat(MAX_TOKEN_CHARS + 1)), null);
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("ci_token").map(([, raw]) => raw);
    const rand = rng(20261203);
    for (let n = 0; n < 3000; n++) {
      const base = choose(rand, all);
      let token: string;
      if (rand() < 0.5) {
        token = mutate(rand, base, TOKEN_FRAGMENTS);
      } else {
        // Mutate the decoded header or payload, then encode it again, so
        // the edits reach the JSON rules rather than only the base64url ones.
        const parts = base.split(".");
        const i = rand() < 0.5 ? 0 : 1;
        const text = Buffer.from(parts[i] ?? "", "base64url").toString("utf8");
        parts[i] = Buffer.from(
          mutate(
            rand,
            text,
            CLAIM_FRAGMENTS.concat(['"alg"', '"RS256"', '"kid"', '"crit"', '"typ"', '"JWT"']),
          ),
        ).toString("base64url");
        token = parts.join(".");
      }
      checkJwt(token, `iteration ${n}: ${token.slice(0, 200)}`);
    }
  });
});

describe("parseJwks", () => {
  it("replays the seed corpus", () => {
    const all = seeds("ci_jwks");
    for (const [name, raw] of all) checkJwks(raw, name);
    const github = parseJwks(all.find(([n]) => n === "github.json")?.[1]);
    assert.equal(github?.size, 2);
    assert.deepEqual(
      [...(parseJwks(all.find(([n]) => n === "duplicate_kid.json")?.[1])?.keys() ?? [])],
      ["b"],
    );
    assert.equal(parseJwks(null), null);
    assert.equal(parseJwks(" ".repeat(MAX_JWKS_CHARS + 1)), null);
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("ci_jwks").map(([, raw]) => raw);
    const rand = rng(20261204);
    for (let n = 0; n < 3000; n++) {
      const text = mutate(rand, choose(rand, all), JWKS_FRAGMENTS);
      checkJwks(text, `iteration ${n}: ${text.slice(0, 200)}`);
    }
  });
});

/** One claims seed. */
type ClaimsSeed = { claims: Record<string, unknown>; now: number };

describe("ciIdentity", () => {
  it("replays the seed corpus", () => {
    const all = seeds("ci_claims").map(
      ([name, raw]) => [name, JSON.parse(raw) as ClaimsSeed] as const,
    );
    for (const [name, s] of all) checkClaims(s.claims, s.now, name);
    const reasons = Object.fromEntries(
      all.map(([name, s]) => {
        const got = ciIdentity(s.claims as JsonObject, {
          audience: AUDIENCE,
          repository: REPOSITORY,
          now: s.now,
        });
        return [name, typeof got === "string" ? got : "ok"];
      }),
    );
    assert.equal(reasons["valid_main.json"], "ok");
    assert.equal(reasons["valid_branch.json"], "ok");
    assert.equal(reasons["case_repo.json"], "ok");
    assert.equal(reasons["fork.json"], "workflow");
    assert.equal(reasons["pull_ref.json"], "workflow");
    assert.equal(reasons["tag_ref.json"], "workflow");
    assert.equal(reasons["dotdot.json"], "workflow");
    assert.equal(reasons["reusable_elsewhere.json"], "workflow");
    assert.equal(reasons["ref_mismatch.json"], "ref");
    assert.equal(reasons["expired.json"], "expired");
    assert.equal(reasons["number_run.json"], "run");
    assert.equal(reasons["reusable_same.json"], "ok");
    assert.equal(reasons["reusable_other.json"], "workflow");
  });

  it("holds the oracle under seeded mutation", () => {
    const all = seeds("ci_claims").map(([, raw]) => JSON.parse(raw) as ClaimsSeed);
    const rand = rng(20261205);
    const keys = Object.keys(all[0]?.claims ?? {}).concat(["nbf", "job_workflow_ref"]);
    for (let n = 0; n < 4000; n++) {
      const base = choose(rand, all);
      const claims: Record<string, unknown> = { ...base.claims };
      let now = base.now;
      const pick = rand();
      if (pick < 0.6) {
        const key = choose(rand, keys);
        const text = mutate(rand, JSON.stringify(claims[key] ?? ""), CLAIM_FRAGMENTS);
        try {
          claims[key] = JSON.parse(text);
        } catch {
          claims[key] = text;
        }
      } else if (pick < 0.75) {
        delete claims[choose(rand, keys)];
      } else {
        now = base.now + Math.floor((rand() - 0.5) * 800_000);
      }
      checkClaims(claims, now, `iteration ${n}: ${JSON.stringify({ claims, now }).slice(0, 400)}`);
    }
  });
});
