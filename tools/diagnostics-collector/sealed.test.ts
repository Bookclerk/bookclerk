// Sealed CI report tests: identity token verification, upload, encryption
// at rest, same-run read-back, the maintainers' dashboard pages, the expiry
// sweep and the Worker's B2 wiring, run in the Workers runtime against real
// D1 (test-support/d1.ts), a scripted GitHub and an in-memory object store.

import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { afterEach, beforeEach, describe, it } from "vitest";
import { ACTIONS_JWKS_URL, bearerToken, forgetKeys, verifyCiToken } from "./ci-identity.ts";
import { Budget, metered } from "./dashboard/budget.ts";
import { all, first, run } from "./dashboard/db.ts";
import { clearTokenCache } from "./dashboard/github.ts";
import { isSealedPath, sealedFetch, sealedFileName } from "./dashboard/sealed.ts";
import { SESSION_COOKIE, createSession } from "./dashboard/session.ts";
import type { DashboardEnv, Env } from "./env.ts";
import {
  MAX_SEALED_BYTES,
  RECORD_CHECK_MS,
  RECORD_GRACE_MS,
  SEALED_KINDS,
  openBytes,
  parseSealKey,
  sealBytes,
  sealedCiFetch,
  sweepSealed,
  trackSealedRecords,
  type SealedStore,
} from "./sealed-reports.ts";
import type { AdvisoryRecord } from "./sealed-meta.ts";
import { createD1 } from "./test-support/d1.ts";
import { gzip, tar } from "./test-support/tar.ts";
import worker, { b2SealedStore } from "./worker.ts";

const ORIGIN = "https://diagnostics.example.test";
const NOW = Date.UTC(2026, 11, 3, 6, 0, 0);
const NOW_S = Math.floor(NOW / 1000);
const KEY_TEXT = "q1Jt4m0v6M4tq0bWJ9p9mQ0n3h4Bq9cXr8G1aZ2kYfE=";
const SHA = "0123456789abcdef0123456789abcdef01234567";
const { privateKey: APP_KEY } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const APP_PEM = APP_KEY.export({ type: "pkcs1", format: "pem" }).toString();

/** The test's GitHub Actions signing key. */
let signer: CryptoKeyPair;
/** Its public half, as GitHub's key set lists it. */
let publicJwk: JsonWebKey;

/**
 * Encodes bytes or text as unpadded base64url.
 *
 * @param data - Bytes or text.
 * @returns The encoding.
 */
function b64url(data: Uint8Array | string): string {
  const bytes = typeof data === "string" ? new TextEncoder().encode(data) : data;
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/**
 * Claims of a job of the given workflow.
 *
 * @param workflow - Workflow file name under `.github/workflows/`.
 * @param overrides - Claims to replace.
 * @returns The claims.
 */
function claimsFor(
  workflow: string,
  overrides: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    iss: "https://token.actions.githubusercontent.com",
    aud: ORIGIN,
    repository: "Bookclerk/bookclerk",
    workflow_ref: `Bookclerk/bookclerk/.github/workflows/${workflow}@refs/heads/main`,
    ref: "refs/heads/main",
    sha: SHA,
    run_id: "4242",
    run_attempt: "1",
    iat: NOW_S - 30,
    exp: NOW_S + 300,
    ...overrides,
  };
}

/**
 * Signs a token with the test key.
 *
 * @param claims - Payload.
 * @param kid - Key ID in the header.
 * @returns The compact token.
 */
async function token(claims: Record<string, unknown>, kid = "test-key"): Promise<string> {
  const input = `${b64url(JSON.stringify({ alg: "RS256", typ: "JWT", kid }))}.${b64url(JSON.stringify(claims))}`;
  const sig = await crypto.subtle.sign(
    "RSASSA-PKCS1-v1_5",
    signer.privateKey,
    new TextEncoder().encode(input),
  );
  return `${input}.${b64url(new Uint8Array(sig))}`;
}

/** What the scripted network does. */
type Net = {
  /** Requests seen, as `METHOD url`. */
  calls: string[];
  /** The key set answer. */
  jwks: () => Response;
  /** The repository role GitHub reports, or a status to fail with. */
  role: string | number | null;
  /** B2 objects by file ID. */
  b2: Map<string, Uint8Array>;
  /** B2 objects deleted, by key. */
  b2Deleted: string[];
  /** Repository advisories GitHub lists, as raw API objects. */
  advisories: Record<string, unknown>[];
};

/** The scripted network for the current test. */
let net: Net;
/** The real fetch, put back after each test. */
const realFetch = globalThis.fetch;

/**
 * Answers the scripted network's requests.
 *
 * @param input - URL.
 * @param init - Request options.
 * @returns The answer.
 */
async function scripted(input: RequestInfo | URL, init: RequestInit = {}): Promise<Response> {
  const url = String(input);
  const method = init.method ?? "GET";
  net.calls.push(`${method} ${url}`);
  if (url === ACTIONS_JWKS_URL) return net.jwks();
  if (url === "https://api.github.com/repos/Bookclerk/bookclerk/installation")
    return Response.json({ id: 42 });
  if (url === "https://api.github.com/app/installations/42/access_tokens")
    return Response.json({
      token: "ghs_installation",
      expires_at: new Date(NOW + 3_600_000).toISOString(),
    });
  if (url.startsWith("https://api.github.com/repos/Bookclerk/bookclerk/collaborators/")) {
    if (typeof net.role === "number") return new Response("{}", { status: net.role });
    if (net.role === null) return new Response("{}", { status: 404 });
    return Response.json({ role_name: net.role, user: { id: 7, login: "octo" } });
  }
  if (url === "https://api.github.com/repos/Bookclerk/bookclerk/security-advisories?per_page=100")
    return Response.json(net.advisories);
  if (url.endsWith("/b2api/v2/b2_authorize_account"))
    return Response.json({
      apiUrl: "https://b2.test",
      downloadUrl: "https://b2dl.test",
      authorizationToken: "b2tok",
    });
  if (url === "https://b2.test/b2api/v2/b2_get_upload_url")
    return Response.json({ uploadUrl: "https://b2up.test/upload", authorizationToken: "up" });
  if (url === "https://b2up.test/upload") {
    const headers = new Headers(init.headers);
    assert.equal(headers.get("content-type"), "application/octet-stream");
    const id = `file-${net.b2.size + 1}`;
    net.b2.set(id, new Uint8Array(init.body as Uint8Array));
    return Response.json({ fileId: id });
  }
  if (url.startsWith("https://b2dl.test/b2api/v2/b2_download_file_by_id?fileId=")) {
    const id = new URL(url).searchParams.get("fileId") ?? "";
    const bytes = net.b2.get(id);
    if (!bytes) return new Response("{}", { status: 404 });
    const range = /^bytes=(\d+)-(\d+)$/.exec(new Headers(init.headers).get("range") ?? "");
    return range
      ? new Response(bytes.slice(Number(range[1]), Number(range[2]) + 1), { status: 206 })
      : new Response(bytes);
  }
  if (url === "https://b2.test/b2api/v2/b2_list_file_versions") {
    const key = String(JSON.parse(String(init.body)).prefix);
    return Response.json({ files: [{ fileName: key, fileId: `v:${key}` }] });
  }
  if (url === "https://b2.test/b2api/v2/b2_delete_file_version") {
    net.b2Deleted.push(String(JSON.parse(String(init.body)).fileName));
    return Response.json({});
  }
  throw new Error(`unscripted fetch ${method} ${url}`);
}

beforeEach(async () => {
  signer ??= (await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair;
  publicJwk ??= (await crypto.subtle.exportKey("jwk", signer.publicKey)) as JsonWebKey;
  net = {
    calls: [],
    jwks: () =>
      Response.json({
        keys: [{ kty: "RSA", kid: "test-key", use: "sig", n: publicJwk.n, e: publicJwk.e }],
      }),
    role: "maintain",
    b2: new Map(),
    b2Deleted: [],
    advisories: [],
  };
  globalThis.fetch = scripted;
  forgetKeys();
  clearTokenCache();
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

/**
 * An in-memory object store.
 *
 * @returns The store and its contents.
 */
function memoryStore(): SealedStore & {
  objects: Map<string, Uint8Array>;
  removed: string[];
} {
  const objects = new Map<string, Uint8Array>();
  const removed: string[] = [];
  return {
    objects,
    removed,
    put: async (key, bytes) => {
      objects.set(key, bytes);
      return `id:${key}`;
    },
    get: async (fileId) => {
      const bytes = objects.get(fileId.slice(3));
      if (!bytes) throw new Error(`no object ${fileId}`);
      return bytes;
    },
    getRange: async (fileId, start, length) => {
      const bytes = objects.get(fileId.slice(3));
      if (!bytes) throw new Error(`no object ${fileId}`);
      return bytes.slice(start, start + length);
    },
    remove: async (key) => {
      removed.push(key);
      objects.delete(key);
    },
  };
}

/**
 * Worker bindings with the dashboard and sealing on.
 *
 * @param overrides - Bindings to replace.
 * @returns The bindings.
 */
function makeEnv(overrides: Partial<DashboardEnv> = {}): DashboardEnv {
  return {
    DASHBOARD_DB: createD1(),
    GITHUB_REPOSITORY: "Bookclerk/bookclerk",
    GITHUB_APP_CLIENT_ID: "Iv23liTestClient",
    GITHUB_APP_CLIENT_SECRET: "test-client-secret",
    GITHUB_APP_PRIVATE_KEY: APP_PEM,
    SEALED_REPORTS_KEY: KEY_TEXT,
    ...overrides,
  };
}

/**
 * Calls the CI routes like worker.ts does.
 *
 * @param env - Bindings.
 * @param req - Request.
 * @param store - Object store.
 * @param now - Unix ms.
 * @returns The answer (the test fails on a null one).
 */
async function ci(env: Env, req: Request, store: SealedStore, now = NOW): Promise<Response> {
  const res = await sealedCiFetch(req, env, new URL(req.url).pathname, store, now);
  assert.ok(res, "the CI routes serve the path");
  return res;
}

/**
 * An upload request.
 *
 * @param kind - Kind in the path.
 * @param body - Report bytes.
 * @param auth - Authorization header, if any.
 * @returns The request.
 */
function upload(kind: string, body: BodyInit | null, auth: string | null): Request {
  const headers: Record<string, string> = {};
  if (auth !== null) headers["Authorization"] = auth;
  return new Request(`${ORIGIN}/ci/sealed/${kind}`, { method: "POST", headers, body });
}

/**
 * Uploads a report as a cflite-batch job.
 *
 * @param env - Bindings.
 * @param store - Object store.
 * @param body - Report text.
 * @param claims - Claims to replace.
 * @returns The answer's JSON.
 */
async function uploaded(
  env: Env,
  store: SealedStore,
  body: BodyInit = "tar bytes",
  claims: Record<string, unknown> = {},
): Promise<{ id: string; url: string; kind: string; expires_at: number }> {
  const res = await ci(
    env,
    upload("fuzz-crashes", body, `Bearer ${await token(claimsFor("cflite-batch.yml", claims))}`),
    store,
  );
  assert.equal(res.status, 201);
  return res.json();
}

/**
 * Uploads a report of any kind.
 *
 * @param env - Bindings.
 * @param store - Object store.
 * @param kind - Kind.
 * @param meta - `X-Sealed-Meta` header, or null for none.
 * @param claims - Claims to replace.
 * @returns The answer.
 */
async function send(
  env: Env,
  store: SealedStore,
  kind: string,
  meta: string | null,
  claims: Record<string, unknown> = {},
): Promise<Response> {
  const workflow = SEALED_KINDS[kind]?.workflow.replace(".github/workflows/", "") ?? "x.yml";
  const req = upload(kind, "report", `Bearer ${await token(claimsFor(workflow, claims))}`);
  if (meta !== null) req.headers.set("X-Sealed-Meta", meta);
  return ci(env, req, store);
}

/**
 * IDs of the listed reports (unexpired, not consumed), oldest first.
 *
 * @param env - Bindings.
 * @param now - Unix ms.
 * @returns The IDs and kinds.
 */
async function live(env: DashboardEnv, now = NOW): Promise<{ id: string; kind: string }[]> {
  return all<{ id: string; kind: string }>(
    env.DASHBOARD_DB,
    "SELECT id, kind FROM sealed_reports WHERE expires_at > ? AND consumed_at IS NULL ORDER BY created_at, id",
    now,
  );
}

/**
 * A signed-in member's Cookie header.
 *
 * @param env - Bindings.
 * @param now - Sign-in time, Unix ms.
 * @returns The header.
 */
async function signedIn(env: DashboardEnv, now = NOW): Promise<string> {
  const setCookie = await createSession(
    env.DASHBOARD_DB,
    { userId: 7, login: "octo", role: "member" },
    now,
  );
  return setCookie.split(";")[0] ?? "";
}

/**
 * Calls the dashboard pages like worker.ts does.
 *
 * @param env - Bindings.
 * @param path - Path.
 * @param store - Object store.
 * @param init - Request options.
 * @param now - Unix ms.
 * @returns The answer, or null when the pages do not serve it.
 */
function page(
  env: Env,
  path: string,
  store: SealedStore,
  init: RequestInit = {},
  now = NOW,
): Promise<Response | null> {
  return sealedFetch(new Request(`${ORIGIN}${path}`, init), env, path, store, now);
}

describe("sealing", () => {
  it("reads only a base64 32-byte key", () => {
    assert.equal(parseSealKey(KEY_TEXT)?.length, 32);
    assert.equal(parseSealKey(` ${KEY_TEXT}\n`)?.length, 32);
    assert.equal(parseSealKey(undefined), null);
    assert.equal(parseSealKey(KEY_TEXT.slice(1)), null);
    assert.equal(parseSealKey(`${KEY_TEXT.slice(0, -1)}A`), null);
    assert.equal(parseSealKey(KEY_TEXT.replace("q", "-")), null);
  });

  it("round-trips and refuses tampering, another ID or another format", async () => {
    const key = parseSealKey(KEY_TEXT);
    assert.ok(key);
    const id = crypto.randomUUID();
    const plain = new TextEncoder().encode("crash input");
    const sealed = await sealBytes(key, id, plain);
    assert.equal(new TextDecoder().decode(sealed.slice(0, 4)), "BCS1");
    assert.ok(!new TextDecoder().decode(sealed).includes("crash input"));
    assert.deepEqual(await openBytes(key, id, sealed), plain);
    assert.equal(await openBytes(key, crypto.randomUUID(), sealed), null);
    const flipped = sealed.slice();
    flipped[flipped.length - 1] = (flipped[flipped.length - 1] ?? 0) ^ 1;
    assert.equal(await openBytes(key, id, flipped), null);
    const magic = sealed.slice();
    magic[0] = 0x58;
    assert.equal(await openBytes(key, id, magic), null);
    assert.equal(await openBytes(key, id, sealed.slice(0, 20)), null);
  });
});

describe("identity tokens", () => {
  it("reads bearer tokens", () => {
    assert.equal(bearerToken(null), null);
    assert.equal(bearerToken("Basic abc"), null);
    assert.equal(bearerToken("Bearer  "), null);
    assert.equal(bearerToken("Bearer abc "), "abc");
  });

  it("verifies GitHub's signature and caches the key set", async () => {
    const policy = { audience: ORIGIN, repository: "Bookclerk/bookclerk", now: NOW };
    const good = await token(claimsFor("cflite-batch.yml"));
    const who = await verifyCiToken(good, policy);
    assert.deepEqual(who, {
      repository: "Bookclerk/bookclerk",
      workflow: ".github/workflows/cflite-batch.yml",
      ref: "refs/heads/main",
      sha: SHA,
      runId: 4242,
      runAttempt: 1,
    });
    assert.deepEqual(await verifyCiToken(good, policy), who);
    assert.equal(net.calls.filter((c) => c.endsWith("/.well-known/jwks")).length, 1);

    const [h, p] = good.split(".");
    const other = await token({ ...claimsFor("cflite-batch.yml"), run_id: "1" });
    assert.equal(await verifyCiToken(`${h}.${p}.${other.split(".")[2]}`, policy), "signature");
    assert.equal(await verifyCiToken("not a token", policy), "malformed");
    assert.equal(
      await verifyCiToken(
        await token(claimsFor("cflite-batch.yml", { aud: "https://x.test" })),
        policy,
      ),
      "audience",
    );
  });

  it("refetches the key set for an unknown key at most once a minute", async () => {
    const policy = { audience: ORIGIN, repository: "Bookclerk/bookclerk", now: NOW };
    const rotated = await token(claimsFor("cflite-batch.yml"), "rotated");
    assert.equal(await verifyCiToken(rotated, policy), "unknown key");
    assert.equal(await verifyCiToken(rotated, { ...policy, now: NOW + 1000 }), "unknown key");
    assert.equal(net.calls.length, 1, "no refetch within the gap");
    net.jwks = () =>
      Response.json({
        keys: [{ kty: "RSA", kid: "rotated", n: publicJwk.n, e: publicJwk.e }],
      });
    const later = await verifyCiToken(rotated, { ...policy, now: NOW + 61_000 });
    assert.equal(typeof later, "object");
    assert.equal(net.calls.length, 2);
  });

  it("throws when the key set cannot be fetched or read", async () => {
    const policy = { audience: ORIGIN, repository: "Bookclerk/bookclerk", now: NOW };
    const good = await token(claimsFor("cflite-batch.yml"));
    net.jwks = () => new Response("down", { status: 503 });
    await assert.rejects(verifyCiToken(good, policy), /HTTP 503/);
    net.jwks = () => new Response("[]");
    await assert.rejects(verifyCiToken(good, policy), /unreadable/);
  });
});

describe("CI routes", () => {
  it("stores a report encrypted and lets the same run read it back", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const answer = await uploaded(env, store, "secret crash bytes");
    assert.equal(answer.kind, "fuzz-crashes");
    assert.equal(answer.url, `${ORIGIN}/sealed/${answer.id}`);
    assert.equal(answer.expires_at, NOW + 7 * 86_400_000);
    const object = store.objects.get(`sealed/fuzz-crashes/${answer.id}.bin`);
    assert.ok(object);
    assert.ok(!new TextDecoder().decode(object).includes("secret crash bytes"));
    const rows = await all(env.DASHBOARD_DB, "SELECT * FROM sealed_reports");
    assert.equal(rows.length, 1);
    assert.equal(rows[0]?.["ref"], "refs/heads/main");
    assert.equal(rows[0]?.["run_id"], 4242);

    const read = (claims: Record<string, unknown>, id = answer.id): Promise<Response> =>
      token(claimsFor("cflite-batch.yml", claims)).then((t) =>
        ci(
          env,
          new Request(`${ORIGIN}/ci/sealed/${id}`, { headers: { Authorization: `Bearer ${t}` } }),
          store,
        ),
      );
    const back = await read({ run_attempt: "2" });
    assert.equal(back.status, 200);
    assert.equal(back.headers.get("content-type"), "application/octet-stream");
    assert.equal(await back.text(), "secret crash bytes");
    assert.equal((await read({ run_id: "4243" })).status, 404);
    const osv = await token(claimsFor("osv-advisories.yml"));
    const fromOsv = await ci(
      env,
      new Request(answer.url.replace("/sealed/", "/ci/sealed/"), {
        headers: { Authorization: `Bearer ${osv}` },
      }),
      store,
    );
    assert.equal(fromOsv.status, 404);

    // An object that no longer decrypts is reported, not served.
    store.objects.set(`sealed/fuzz-crashes/${answer.id}.bin`, new Uint8Array(40));
    assert.equal((await read({})).status, 500);
  });

  it("refuses what it must", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const batch = `Bearer ${await token(claimsFor("cflite-batch.yml"))}`;
    const status = async (req: Request, e: Env = env): Promise<number> =>
      (await ci(e, req, store)).status;
    assert.equal(await status(upload("fuzz-crashes", "x", null)), 401);
    assert.equal(await status(upload("fuzz-crashes", "x", "Bearer junk")), 401);
    assert.equal(await status(upload("osv-advisories-report", "x", batch)), 403);
    assert.equal(await status(upload("nope", "x", batch)), 404);
    assert.equal(await status(upload("fuzz-crashes", null, batch)), 400);
    assert.equal(
      await status(upload("fuzz-crashes", new Uint8Array(MAX_SEALED_BYTES + 1), batch)),
      413,
    );
    assert.equal(
      await status(
        new Request(`${ORIGIN}/ci/sealed/fuzz-crashes`, { headers: { Authorization: batch } }),
      ),
      405,
    );
    assert.equal(
      await status(
        new Request(`${ORIGIN}/ci/sealed/${crypto.randomUUID()}`, {
          method: "POST",
          headers: { Authorization: batch },
        }),
      ),
      405,
    );
    assert.equal(
      await status(upload("fuzz-crashes", "x", batch), makeEnv({ SEALED_REPORTS_KEY: "short" })),
      503,
    );
    assert.equal(
      await status(upload("fuzz-crashes", "x", batch), makeEnv({ GITHUB_REPOSITORY: "nope" })),
      503,
    );
    assert.equal(
      await sealedCiFetch(upload("x", "x", null), env, "/ci/other/x/y", store, NOW),
      null,
    );
    assert.equal(store.objects.size, 0);
  });

  it("indexes archives at upload and refuses those past the reader's limits", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const archive = await gzip(tar([["logs/a.txt", new TextEncoder().encode("hello")]]));
    const ok = await uploaded(env, store, archive);
    const row = await first<Record<string, unknown>>(
      env.DASHBOARD_DB,
      "SELECT index_state, index_key, unpacked, members FROM sealed_reports WHERE id = ?",
      ok.id,
    );
    assert.equal(row?.index_state, "ready");
    assert.equal(row?.index_key, `sealed/fuzz-crashes/${ok.id}.idx`);
    assert.equal(row?.members, 1);
    assert.equal(row?.unpacked, 512 + 512 + 1024);
    const idx = store.objects.get(`sealed/fuzz-crashes/${ok.id}.idx`);
    assert.ok(idx && !new TextDecoder().decode(idx).includes("hello"));

    // Not a tar.gz: kept for download, marked unreadable for agents.
    const odd = await uploaded(env, store, "plain bytes");
    const oddRow = await first<Record<string, unknown>>(
      env.DASHBOARD_DB,
      "SELECT index_state, index_key FROM sealed_reports WHERE id = ?",
      odd.id,
    );
    assert.deepEqual(oddRow, { index_state: "unreadable", index_key: null });

    const many = await gzip(
      tar(
        Array.from({ length: 1001 }, (_, i): [string, Uint8Array] => [`f${i}`, new Uint8Array(0)]),
      ),
    );
    const before = store.objects.size;
    const refused = await ci(
      env,
      upload("fuzz-crashes", many, `Bearer ${await token(claimsFor("cflite-batch.yml"))}`),
      store,
    );
    assert.equal(refused.status, 413);
    assert.deepEqual(await refused.json(), { error: "archive too large to index" });
    assert.equal(store.objects.size, before);

    // The sweep removes the derived object too, before the archive.
    store.removed.length = 0;
    await sweepSealed(env.DASHBOARD_DB, store, NOW + 8 * 86_400_000);
    const idxAt = store.removed.indexOf(`sealed/fuzz-crashes/${ok.id}.idx`);
    assert.ok(idxAt >= 0);
    assert.ok(store.removed.indexOf(`sealed/fuzz-crashes/${ok.id}.bin`) > idxAt);
  });

  it("caps uploads per day for each kind", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const cap = SEALED_KINDS["fuzz-crashes"]?.dailyUploads ?? 0;
    for (let i = 0; i < cap; i++) {
      await run(
        env.DASHBOARD_DB,
        "INSERT INTO sealed_uploads (kind, at) VALUES ('fuzz-crashes', ?)",
        NOW - 1000,
      );
    }
    assert.equal((await send(env, store, "fuzz-crashes", null)).status, 429);
    // Another kind keeps its own allowance.
    assert.equal(
      (await send(env, store, "osv-advisories-report", '{"actionable":true}')).status,
      201,
    );
    // Unkept uploads count too, and the sweep forgets counts after a day.
    const osvCap = SEALED_KINDS["osv-advisories-report"]?.dailyUploads ?? 0;
    for (let i = 1; i < osvCap; i++) {
      assert.equal(
        (await send(env, store, "osv-advisories-report", '{"actionable":false}')).status,
        200,
      );
    }
    assert.equal(
      (await send(env, store, "osv-advisories-report", '{"actionable":false}')).status,
      429,
    );
    await sweepSealed(env.DASHBOARD_DB, store, NOW + 86_400_000);
    const left = await first<{ n: number }>(
      env.DASHBOARD_DB,
      "SELECT COUNT(*) AS n FROM sealed_uploads",
    );
    assert.equal(left?.n, 0);
  });

  it("removes the object when the index row cannot be written", async () => {
    const real = createD1();
    const failing = {
      prepare: (sql: string) => {
        if (sql.startsWith("INSERT INTO sealed_reports")) throw new Error("D1 down");
        return real.prepare(sql);
      },
    } as unknown as D1Database;
    const store = memoryStore();
    await assert.rejects(
      ci(
        makeEnv({ DASHBOARD_DB: failing }),
        upload("fuzz-crashes", "x", `Bearer ${await token(claimsFor("cflite-batch.yml"))}`),
        store,
      ),
      /D1 down/,
    );
    assert.equal(store.objects.size, 0);
    assert.equal(store.removed.length, 1);
  });
});

describe("lifetimes", () => {
  it("refuses an unreadable meta header and stores signatures", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const bad = await send(env, store, "fuzz-triage", '{"actionable":"yes"}');
    assert.equal(bad.status, 400);
    assert.deepEqual(await bad.json(), { error: "unreadable meta" });
    const sig = "a".repeat(64);
    const ok = await send(env, store, "fuzz-triage", `{"actionable":true,"signatures":["${sig}"]}`);
    assert.equal(ok.status, 201);
    const row = await first<{ signatures: string }>(
      env.DASHBOARD_DB,
      "SELECT signatures FROM sealed_reports",
    );
    assert.equal(row?.signatures, JSON.stringify([sig]));
  });

  it("keeps only the newest actionable OSV report of a branch", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const first1 = await send(env, store, "osv-advisories-report", '{"actionable":true}');
    const other = await send(env, store, "osv-advisories-report", '{"actionable":true}', {
      ref: "refs/heads/try",
      workflow_ref: "Bookclerk/bookclerk/.github/workflows/osv-advisories.yml@refs/heads/try",
    });
    const second = await send(env, store, "osv-advisories-report", '{"actionable":true}', {
      run_id: "4300",
    });
    const ids = (await live(env)).map((r) => r.id);
    const [a, b, c] = await Promise.all([
      first1.json<{ id: string }>(),
      other.json<{ id: string }>(),
      second.json<{ id: string }>(),
    ]);
    assert.ok(!ids.includes(a.id));
    assert.ok(ids.includes(b.id));
    assert.ok(ids.includes(c.id));

    // A scan with nothing to act on stores nothing and retires main's report.
    const quiet = await send(env, store, "osv-advisories-report", '{"actionable":false}');
    assert.equal(quiet.status, 200);
    assert.deepEqual(await quiet.json(), { kept: false, kind: "osv-advisories-report" });
    assert.deepEqual(
      (await live(env)).map((r) => r.id),
      [b.id],
    );
    // The sweep then deletes the retired reports' objects.
    assert.equal(await sweepSealed(env.DASHBOARD_DB, store, NOW), 2);
  });

  it("retires a run's crashes once its triage report is in", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const crashes = await uploaded(env, store);
    const otherRun = await uploaded(env, store, "other", { run_id: "5000" });
    // A triage whose reproduce step failed keeps the crashes for a retry.
    const failed = await send(env, store, "fuzz-triage", '{"actionable":true,"retires":false}');
    assert.equal(failed.status, 201);
    assert.ok((await live(env)).some((r) => r.id === crashes.id));
    // The triage job reads the crashes back first.
    const triage = await send(env, store, "fuzz-triage", '{"actionable":false}');
    assert.equal(triage.status, 200);
    const ids = (await live(env)).map((r) => r.id);
    assert.ok(!ids.includes(crashes.id));
    assert.ok(ids.includes(otherRun.id));
    // A re-run of the triage job (a later step failed) still reads it back.
    const again = await ci(
      env,
      new Request(`${ORIGIN}/ci/sealed/${crashes.id}`, {
        headers: {
          Authorization: `Bearer ${await token(claimsFor("cflite-batch.yml", { run_attempt: "2" }))}`,
        },
      }),
      store,
    );
    assert.equal(again.status, 200);
    assert.equal(await again.text(), "tar bytes");
    // It is deleted at its own expiry.
    assert.equal(await sweepSealed(env.DASHBOARD_DB, store, NOW), 0);
  });

  it("keeps a triage report until the advisories it backs are closed", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const sigA = "a".repeat(64);
    const sigB = "b".repeat(64);
    const res = await send(
      env,
      store,
      "fuzz-triage",
      JSON.stringify({ actionable: true, signatures: [sigA, sigB] }),
    );
    const { id, expires_at } = await res.json<{ id: string; expires_at: number }>();
    const adv = (ghsa: string, sigs: string[], endedAt: number | null): AdvisoryRecord => ({
      ghsa,
      state: endedAt === null ? "draft" : "closed",
      endedAt,
      signatures: sigs,
    });
    const row = () =>
      first<{ expires_at: number; records: string; records_checked_at: number }>(
        env.DASHBOARD_DB,
        "SELECT expires_at, records, records_checked_at FROM sealed_reports WHERE id = ?",
        id,
      );
    let listed: AdvisoryRecord[] = [
      adv("GHSA-2222-3333-4444", [sigA], NOW),
      adv("GHSA-5555-6666-7777", [sigB], null),
    ];
    let complete = true;
    const list = async () => ({ advisories: listed, complete });

    assert.equal(await trackSealedRecords(env.DASHBOARD_DB, list, NOW), 1);
    assert.equal((await row())?.expires_at, expires_at);
    assert.deepEqual(JSON.parse((await row())?.records ?? ""), [
      { ghsa: "GHSA-2222-3333-4444", state: "closed" },
      { ghsa: "GHSA-5555-6666-7777", state: "draft" },
    ]);
    // Checked again only after RECORD_CHECK_MS.
    listed = [
      adv("GHSA-2222-3333-4444", [sigA], NOW),
      adv("GHSA-5555-6666-7777", [sigB], NOW + 1000),
    ];
    assert.equal(await trackSealedRecords(env.DASHBOARD_DB, list, NOW + 1000), 0);
    // A listing cut short records states but moves no expiry.
    complete = false;
    const later = NOW + RECORD_CHECK_MS;
    assert.equal(await trackSealedRecords(env.DASHBOARD_DB, list, later), 1);
    assert.equal((await row())?.expires_at, expires_at);
    complete = true;
    assert.equal(await trackSealedRecords(env.DASHBOARD_DB, list, later + RECORD_CHECK_MS), 1);
    assert.equal((await row())?.expires_at, NOW + 1000 + RECORD_GRACE_MS);
    // A reopened advisory gives the report back its full term.
    listed = [adv("GHSA-2222-3333-4444", [sigA], NOW), adv("GHSA-5555-6666-7777", [sigB], null)];
    assert.equal(await trackSealedRecords(env.DASHBOARD_DB, list, later + 2 * RECORD_CHECK_MS), 1);
    assert.equal((await row())?.expires_at, expires_at);
  });

  it("refreshes every due report in two D1 calls", async () => {
    const env = makeEnv();
    const store = memoryStore();
    for (const c of ["c", "d", "e"]) {
      const res = await send(
        env,
        store,
        "fuzz-triage",
        JSON.stringify({ actionable: true, signatures: [c.repeat(64)] }),
      );
      assert.equal(res.status, 201);
    }
    const budget = new Budget(2);
    const list = async () => ({ advisories: [], complete: true });
    assert.equal(await trackSealedRecords(metered(env.DASHBOARD_DB, budget), list, NOW), 3);
    assert.equal(budget.used, 2);
  });
});

describe("maintainers' pages", () => {
  it("lists and downloads reports for a maintainer, logging each download", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const a = await uploaded(env, store, "first");
    const cookie = await signedIn(env);
    const list = await page(env, "/sealed", store, { headers: { Cookie: cookie } });
    assert.equal(list?.status, 200);
    const body = (await list?.text()) ?? "";
    assert.match(body, /Fuzz crashes \(inputs and batch log\)/);
    assert.ok(body.includes("2026-12-10 (in 7 days)"));
    assert.match(body, /OSV advisory verdicts/);
    assert.ok(body.includes(`href="/sealed/${a.id}"`));
    assert.match(
      body,
      /href="https:\/\/github\.com\/Bookclerk\/bookclerk\/actions\/runs\/4242\/attempts\/1"/,
    );

    const dl = await page(env, `/sealed/${a.id}`, store, { headers: { Cookie: cookie } });
    assert.equal(dl?.status, 200);
    assert.equal(dl?.headers.get("content-type"), "application/gzip");
    assert.equal(
      dl?.headers.get("content-disposition"),
      `attachment; filename="fuzz-crashes-4242-${a.id.slice(0, 8)}.tar.gz"`,
    );
    assert.equal(dl?.headers.get("cache-control"), "no-store");
    assert.equal(await dl?.text(), "first");
    const log = await all(env.DASHBOARD_DB, "SELECT login, action, report_id FROM access_log");
    assert.deepEqual(log, [{ login: "octo", action: "open-sealed", report_id: a.id }]);
    assert.ok(net.calls.some((c) => c.includes("/collaborators/octo/permission")));
  });

  it("checks the repository role on every request", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const a = await uploaded(env, store);
    const cookie = await signedIn(env);
    const get = (path: string): Promise<Response | null> =>
      page(env, path, store, { headers: { Cookie: cookie } });
    net.role = "admin";
    assert.equal((await get("/sealed"))?.status, 200);
    for (const role of ["write", "triage", "read", null]) {
      net.role = role;
      assert.equal((await get("/sealed"))?.status, 403, String(role));
      assert.equal((await get(`/sealed/${a.id}`))?.status, 403, String(role));
    }
    net.role = 500;
    assert.equal((await get("/sealed"))?.status, 503);
    assert.equal((await all(env.DASHBOARD_DB, "SELECT * FROM access_log")).length, 0);
  });

  it("sends signed-out visitors to sign in", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const out = await page(env, "/sealed", store);
    assert.equal(out?.status, 303);
    assert.equal(out?.headers.get("location"), "/?next=%2Fsealed");
    const hop = await page(env, "/sealed", store, {
      headers: {
        "Sec-Fetch-Site": "cross-site",
        "Sec-Fetch-Mode": "navigate",
        "Sec-Fetch-Dest": "document",
        "Sec-Fetch-User": "?1",
      },
    });
    assert.equal(hop?.status, 200);
    assert.ok(net.calls.length === 0, "no GitHub call for a signed-out visitor");
  });

  it("answers missing, expired, unreadable and unconfigured reports", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const a = await uploaded(env, store);
    const cookie = await signedIn(env);
    const get = (path: string, e: Env = env, now = NOW): Promise<Response | null> =>
      page(e, path, store, { headers: { Cookie: cookie } }, now);
    assert.equal((await get(`/sealed/${crypto.randomUUID()}`))?.status, 404);
    assert.equal((await get("/sealed/00000000-0000-0000-0000-000000000000"))?.status, 404);
    const later = NOW + 8 * 86_400_000;
    const laterCookie = await signedIn(env, later);
    const expired = await page(
      env,
      `/sealed/${a.id}`,
      store,
      { headers: { Cookie: laterCookie } },
      later,
    );
    assert.equal(expired?.status, 404);
    assert.equal((await get(`/sealed/${a.id}`, { ...env, SEALED_REPORTS_KEY: "" }))?.status, 503);
    const other = btoa(String.fromCharCode(...new Uint8Array(32).fill(9)));
    assert.equal(
      (await get(`/sealed/${a.id}`, { ...env, SEALED_REPORTS_KEY: other }))?.status,
      500,
    );
    const post = await page(env, "/sealed", store, { method: "POST", headers: { Cookie: cookie } });
    assert.equal(post?.status, 405);
    assert.equal(await page(env, "/reports", store), null);
    const { DASHBOARD_DB: _db, ...off } = env;
    assert.equal(await page(off, "/sealed", store), null);
  });

  it("names downloads safely", () => {
    assert.equal(sealedFileName("fuzz-triage", 12, "abcdef01-x"), "fuzz-triage-12-abcdef01.tar.gz");
    assert.equal(sealedFileName('a"b', -1, 'ZZ"\r\n0123'), "report-0-012.tar.gz");
    assert.ok(isSealedPath("/sealed"));
    assert.ok(!isSealedPath("/sealed/"));
    assert.ok(!isSealedPath("/sealed/x"));
  });
});

describe("expiry", () => {
  it("deletes expired reports, object first", async () => {
    const env = makeEnv();
    const store = memoryStore();
    const a = await uploaded(env, store);
    assert.equal(await sweepSealed(env.DASHBOARD_DB, store, NOW + 86_400_000), 0);
    assert.equal(await sweepSealed(env.DASHBOARD_DB, store, NOW + 7 * 86_400_000), 1);
    assert.deepEqual(store.removed, [`sealed/fuzz-crashes/${a.id}.bin`]);
    assert.equal((await all(env.DASHBOARD_DB, "SELECT * FROM sealed_reports")).length, 0);
  });
});

describe("Worker wiring", () => {
  /** Bindings with B2 credentials for the scripted B2. */
  const b2Env = (): DashboardEnv =>
    makeEnv({ B2_KEY_ID: "k", B2_APPLICATION_KEY: "s", B2_BUCKET_ID: "bucket" });
  const ctx = (): ExecutionContext & { tasks: Promise<unknown>[] } => {
    const tasks: Promise<unknown>[] = [];
    return {
      tasks,
      waitUntil: (t: Promise<unknown>) => void tasks.push(t),
      passThroughOnException: () => {},
    } as unknown as ExecutionContext & { tasks: Promise<unknown>[] };
  };

  it("routes uploads and maintainer downloads through B2", async () => {
    const env = b2Env();
    // worker.fetch reads the clock, so the token and session follow it.
    const nowS = Math.floor(Date.now() / 1000);
    const t = await token(claimsFor("cflite-batch.yml", { iat: nowS - 30, exp: nowS + 300 }));
    const res = await worker.fetch(
      new Request(`${ORIGIN}/ci/sealed/fuzz-crashes`, {
        method: "POST",
        headers: { Authorization: `Bearer ${t}` },
        body: "via b2",
      }),
      env,
      ctx(),
    );
    assert.equal(res.status, 201);
    const { id } = await res.json<{ id: string }>();
    assert.equal(net.b2.size, 1);
    const cookie = await signedIn(env, Date.now());
    const dl = await worker.fetch(
      new Request(`${ORIGIN}/sealed/${id}`, { headers: { Cookie: `${cookie}` } }),
      env,
      ctx(),
    );
    assert.equal(dl.status, 200);
    assert.equal(await dl.text(), "via b2");
    assert.ok(cookie.startsWith(SESSION_COOKIE));

    await b2SealedStore(env).remove(`sealed/fuzz-crashes/${id}.bin`);
    assert.deepEqual(net.b2Deleted, [`sealed/fuzz-crashes/${id}.bin`]);
  });

  it("sweeps expired reports on the cron", async () => {
    const env = b2Env();
    const store = memoryStore();
    await uploaded(env, store);
    await run(env.DASHBOARD_DB, "UPDATE sealed_reports SET expires_at = 1");
    const c = ctx();
    await worker.scheduled({} as ScheduledController, env, c);
    await Promise.allSettled(c.tasks);
    assert.equal((await all(env.DASHBOARD_DB, "SELECT * FROM sealed_reports")).length, 0);
    assert.equal(net.b2Deleted.length, 1);
  });
  it("reads the advisories triage reports back on the cron and shows them", async () => {
    const env = b2Env();
    const store = memoryStore();
    const sig = "c".repeat(64);
    const res = await send(
      env,
      store,
      "fuzz-triage",
      JSON.stringify({ actionable: true, signatures: [sig] }),
    );
    const { id } = await res.json<{ id: string }>();
    // The cron reads the clock: a closed advisory a month back ends the report now.
    net.advisories = [
      {
        ghsa_id: "GHSA-9f3h-c5w8-q2rx",
        state: "closed",
        description: `<!-- fuzz-crash-signature: ${sig} -->`,
        closed_at: new Date(Date.now() - 30 * 86_400_000).toISOString(),
      },
    ];
    await run(
      env.DASHBOARD_DB,
      "UPDATE sealed_reports SET expires_at = ?",
      Date.now() + 86_400_000,
    );
    const c = ctx();
    await worker.scheduled({} as ScheduledController, env, c);
    await Promise.allSettled(c.tasks);
    assert.ok(net.calls.some((u) => u.includes("/security-advisories?per_page=100")));
    const row = await first<{ expires_at: number; records: string }>(
      env.DASHBOARD_DB,
      "SELECT expires_at, records FROM sealed_reports WHERE id = ?",
      id,
    );
    assert.ok((row?.expires_at ?? Infinity) < Date.now());
    assert.deepEqual(JSON.parse(row?.records ?? ""), [
      { ghsa: "GHSA-9f3h-c5w8-q2rx", state: "closed" },
    ]);

    // While it is listed, the page links each advisory.
    await run(env.DASHBOARD_DB, "UPDATE sealed_reports SET expires_at = ?", NOW + 86_400_000);
    const cookie = await signedIn(env);
    const list = await page(env, "/sealed", store, { headers: { Cookie: cookie } });
    const body = (await list?.text()) ?? "";
    assert.ok(
      body.includes(
        'href="https://github.com/Bookclerk/bookclerk/security/advisories/GHSA-9f3h-c5w8-q2rx"',
      ),
    );
    assert.match(body, /None kept right now\./);
  });
});
