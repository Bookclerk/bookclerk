// B2 native API replies: seed corpus replay and seeded mutation fuzzing.
//
// The replies come from B2, outside the project, and a session reply names
// the hosts the bucket's token is then sent to (fuzzing ADR decision 6).
// Each check must accept exactly what an independent reading accepts and
// return the same values. Seeds are named by the reply they hold:
// session-*, names-*, versions-*, upload-* and error-*.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import {
  MAX_ERROR_MESSAGE,
  parseErrorReply,
  parseFileNames,
  parseSession,
  parseUploadTarget,
  parseVersions,
} from "./b2-replies.ts";
import { choose, mutate, rng, seeds } from "./test-support/fuzz.ts";

/** The bucket the session seeds name. */
const BUCKET = "bookclerk-catalog";

/** Fragments the mutator splices in. */
const FRAGMENTS = [
  '"',
  ",",
  "[",
  "]",
  "{",
  "}",
  ":",
  "null",
  "0",
  '""',
  '"bookclerk-catalog"',
  "https://",
  "http://",
  ".backblazeb2.com",
  ".evil.example",
  "@",
  "-",
  "/",
  " ",
  "\\u0000",
  "é",
  "x".repeat(1025),
  '"fileName"',
  '"fileId"',
  '"nextFileName"',
  '"nextFileId"',
];

/**
 * Whether a value is a plain JSON object.
 *
 * @param v - The value.
 * @returns True for an object that is not an array or null.
 */
function isObject(v: unknown): v is Record<string, unknown> {
  return Object.prototype.toString.call(v) === "[object Object]";
}

/**
 * The oracle's token check: printable ASCII without spaces, 1 to 4,096 characters.
 *
 * @param v - The value.
 * @returns True when it is a token.
 */
function token(v: unknown): v is string {
  if (typeof v !== "string" || v.length === 0 || v.length > 4096) return false;
  for (let i = 0; i < v.length; i++) {
    const c = v.charCodeAt(i);
    if (c <= 32 || c >= 127) return false;
  }
  return true;
}

/**
 * The oracle's host check, through URL parsing.
 *
 * @param v - The value.
 * @param pathAllowed - Whether a path is allowed after the host, and the
 *   host may also be under backblaze.com (upload pods).
 * @returns True for an https URL on one label under backblazeb2.com (or
 *   backblaze.com for an upload URL).
 */
function b2Host(v: unknown, pathAllowed: boolean): boolean {
  if (typeof v !== "string") return false;
  let url: URL;
  try {
    url = new URL(v);
  } catch {
    return false;
  }
  if (url.protocol !== "https:" || url.port !== "" || url.username !== "" || url.password !== "")
    return false;
  if (!pathAllowed && v !== url.origin) return false;
  const labels = url.hostname.split(".");
  const domain = labels[1] === "backblazeb2" || (pathAllowed && labels[1] === "backblaze");
  if (labels.length !== 3 || !domain || labels[2] !== "com") return false;
  const label = labels[0] ?? "";
  if (label.length === 0 || label.length > 63 || label.startsWith("-") || label.endsWith("-"))
    return false;
  for (const c of label) if (!"abcdefghijklmnopqrstuvwxyz0123456789-".includes(c)) return false;
  // The URL as written must be the host the parser saw, without escapes.
  return v.slice("https://".length).split("/")[0] === url.hostname;
}

/**
 * The oracle's name check.
 *
 * @param v - The value.
 * @returns True for a string of 1 to 1,024 UTF-8 bytes.
 */
function name(v: unknown): v is string {
  return typeof v === "string" && v.length > 0 && new Blob([v]).size <= 1024;
}

/**
 * The oracle for a session reply.
 *
 * @param v - The parsed reply.
 * @returns What the check should return.
 */
function expectSession(v: unknown): unknown {
  if (!isObject(v) || !isObject(v["apiInfo"])) return undefined;
  const storage = v["apiInfo"]["storageApi"];
  if (!isObject(storage) || !isObject(storage["allowed"])) return undefined;
  const allowed = storage["allowed"];
  if (!token(v["authorizationToken"])) return undefined;
  if (!b2Host(storage["apiUrl"], false) || !b2Host(storage["downloadUrl"], false)) return undefined;
  let id: unknown;
  if (Array.isArray(allowed["buckets"])) {
    // The last entry naming the bucket wins.
    for (const b of allowed["buckets"]) if (isObject(b) && b["name"] === BUCKET) id = b["id"];
  } else if (allowed["bucketName"] === BUCKET) id = allowed["bucketId"];
  if (!token(id)) return undefined;
  return {
    token: v["authorizationToken"],
    apiUrl: storage["apiUrl"],
    downloadUrl: storage["downloadUrl"],
    bucketId: id,
  };
}

/**
 * The oracle for a file-name page.
 *
 * @param v - The parsed reply.
 * @returns What the check should return.
 */
function expectNames(v: unknown): unknown {
  if (!isObject(v) || !Array.isArray(v["files"]) || v["files"].length > 1000) return undefined;
  const next = v["nextFileName"];
  if (next !== undefined && next !== null && !name(next)) return undefined;
  const keys: string[] = [];
  for (const f of v["files"]) {
    if (!isObject(f) || !name(f["fileName"])) return undefined;
    keys.push(f["fileName"]);
  }
  return typeof next === "string" ? { keys, cursor: next } : { keys };
}

/**
 * The oracle for a version page.
 *
 * @param v - The parsed reply.
 * @returns What the check should return.
 */
function expectVersions(v: unknown): unknown {
  if (!isObject(v) || !Array.isArray(v["files"]) || v["files"].length > 1000) return undefined;
  const versions: { name: string; id: string }[] = [];
  for (const f of v["files"]) {
    if (!isObject(f) || !name(f["fileName"]) || !token(f["fileId"])) return undefined;
    versions.push({ name: f["fileName"], id: f["fileId"] });
  }
  const nextName = v["nextFileName"] === undefined ? null : v["nextFileName"];
  const nextId = v["nextFileId"] === undefined ? null : v["nextFileId"];
  if (nextName === null && nextId === null) return { versions };
  if (!name(nextName) || !token(nextId)) return undefined;
  return { versions, next: { name: nextName, id: nextId } };
}

/**
 * The oracle for an upload target.
 *
 * @param v - The parsed reply.
 * @returns What the check should return.
 */
function expectUpload(v: unknown): unknown {
  if (!isObject(v) || !token(v["authorizationToken"]) || typeof v["uploadUrl"] !== "string")
    return undefined;
  return b2Host(v["uploadUrl"], true)
    ? { url: v["uploadUrl"], token: v["authorizationToken"] }
    : undefined;
}

/**
 * The oracle for an error reply, read with status 401.
 *
 * @param v - The parsed reply.
 * @returns What the check should return.
 */
function expectError(v: unknown): unknown {
  const r = isObject(v) ? v : {};
  const code = r["code"];
  let codeOk = typeof code === "string" && code.length > 0 && code.length <= 64;
  if (codeOk) for (const c of code as string) if (c !== "_" && (c < "a" || c > "z")) codeOk = false;
  const message = r["message"];
  return {
    status: 401,
    code: codeOk ? code : "unknown",
    message: typeof message === "string" ? message.substring(0, MAX_ERROR_MESSAGE) : "",
  };
}

/** Each reply's check and oracle, by seed name prefix. */
const KINDS: Record<string, { check: (v: unknown) => unknown; oracle: (v: unknown) => unknown }> = {
  session: { check: (v) => parseSession(v, BUCKET), oracle: expectSession },
  names: { check: parseFileNames, oracle: expectNames },
  versions: { check: parseVersions, oracle: expectVersions },
  upload: { check: parseUploadTarget, oracle: expectUpload },
  error: { check: (v) => parseErrorReply(v, 401), oracle: expectError },
};

/**
 * Checks one reply text against its oracle.
 *
 * @param kind - The reply kind.
 * @param text - The reply text.
 * @param label - Names the case in failures.
 */
function check(kind: string, text: string, label: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return;
  }
  const { check: run, oracle } = KINDS[kind] ?? assert.fail(`unknown kind ${kind}`);
  assert.deepEqual(run(value), oracle(value), label);
}

describe("B2 reply checks fuzz", () => {
  it("replays the seed corpus", () => {
    let accepted = 0;
    for (const [file, text] of seeds("b2_replies")) {
      const kind = file.split("-")[0] ?? "";
      check(kind, text, file);
      if (KINDS[kind]?.check(JSON.parse(text)) !== undefined) accepted++;
      // The seeds named for a wrong host must be refused.
      if (file.includes("wrong-host"))
        assert.equal(KINDS[kind]?.check(JSON.parse(text)), undefined, file);
    }
    assert.ok(accepted >= 6);
  });

  it("survives seeded mutations", () => {
    const corpus = seeds("b2_replies");
    for (let s = 1; s <= 5000; s++) {
      const rand = rng(s);
      const [file, text] = choose(rand, corpus);
      check(file.split("-")[0] ?? "", mutate(rand, text, FRAGMENTS), `${file} seed ${s}`);
    }
  });

  it("refuses oversized pages", () => {
    const files = Array.from({ length: 1001 }, (_, i) => ({ fileName: `f${i}`, fileId: `i${i}` }));
    assert.equal(parseFileNames({ files, nextFileName: null }), undefined);
    assert.equal(parseVersions({ files, nextFileName: null, nextFileId: null }), undefined);
  });
});
