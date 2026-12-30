// The relay's routes end to end, over in-memory sessions and rate limits.

import assert from "node:assert/strict";
import { beforeEach, describe, it } from "vitest";

import { escapeHtml, STYLE, STYLE_HASH } from "./pages.ts";
import { encodeBase64Url, FINISH_CODE_ALPHABET } from "./requests.ts";
import { open } from "./seal.ts";
import { MAX_WRONG_CODES, SESSION_TTL_MS } from "./session.ts";
import { CountingLimiter, MemoryNamespace } from "./test-support/memory.ts";
import worker, {
  cookieName,
  finishCode,
  handle,
  HARDCOVER_ISSUER,
  readCookie,
  type Env,
} from "./worker.ts";

/** The relay's origin in tests. */
const ORIGIN = "https://link.bookclerk.app";

/** A PKCE challenge. */
const CHALLENGE = "Bi_s9WU_Rdm6pzMRYJfp2XTPExEeIefgEUL1sFt2h7M";

/** Bindings under test. */
let env: Env & { SESSIONS: MemoryNamespace };

beforeEach(() => {
  env = {
    PUBLIC_ORIGIN: ORIGIN,
    HARDCOVER_CLIENT_ID: "client-123",
    SESSIONS: new MemoryNamespace(),
    LIMIT_REGISTER: new CountingLimiter(),
    LIMIT_BROWSER: new CountingLimiter(),
    LIMIT_PICKUP: new CountingLimiter(),
    LIMIT_TOTAL: new CountingLimiter(),
  };
});

/**
 * Sends a request to the Worker.
 *
 * @param path - Path and query.
 * @param init - Request options.
 * @returns The response.
 */
function call(path: string, init: RequestInit = {}): Promise<Response> {
  return handle(new Request(ORIGIN + path, init), env);
}

/** A library's pickup key pair. */
interface LibraryKey {
  /** The private half. */
  readonly privateKey: CryptoKey;
  /** The public half, raw uncompressed. */
  readonly publicKey: Uint8Array;
}

/**
 * Makes a library's pickup key pair.
 *
 * @returns The pair.
 */
async function libraryKey(): Promise<LibraryKey> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-384" }, true, [
    "deriveBits",
  ])) as CryptoKeyPair;
  const raw = (await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer;
  return { privateKey: pair.privateKey, publicKey: new Uint8Array(raw) };
}

/**
 * Registers a session.
 *
 * @param key - The library's key; a fresh one by default.
 * @returns The registration answer.
 */
async function register(key?: LibraryKey): Promise<Record<string, string>> {
  const response = await call("/v1/sessions", {
    method: "POST",
    headers: { "Content-Type": "application/json", "CF-Connecting-IP": "203.0.113.9" },
    body: JSON.stringify({
      provider: "hardcover",
      challenge: CHALLENGE,
      scopes: ["read:catalog", "offline_access"],
      pickupKey: encodeBase64Url((key ?? (await libraryKey())).publicKey),
    }),
  });
  assert.equal(response.status, 201);
  return (await response.json()) as Record<string, string>;
}

/**
 * Presents a finish code as a library does.
 *
 * @param session - Session id.
 * @param secret - Pickup secret.
 * @param code - The code's letters.
 * @returns The response.
 */
function present(session: string, secret: string, code: string): Promise<Response> {
  return call(`/v1/sessions/${session}/pickup`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: `Bearer ${secret}` },
    body: JSON.stringify({ code }),
  });
}

/**
 * The finish code a page shows.
 *
 * @param page - The page's HTML.
 * @returns Its letters.
 */
function codeOn(page: string): string {
  const code = /<p class="code">([A-Z]{4})-([A-Z]{4})<\/p>/.exec(page);
  assert.ok(code !== null, "the page shows a finish code");
  return `${code[1]}${code[2]}`;
}

/**
 * Presses Continue on the confirm screen.
 *
 * @param session - Session id.
 * @returns The redirect and the cookie set.
 */
async function pressContinue(session: string): Promise<{ location: string; cookie: string }> {
  const response = await call(`/v1/start/${session}`, {
    method: "POST",
    // What a browser sends for the page's form under `no-referrer`.
    headers: { Origin: "null", "Sec-Fetch-Site": "same-origin" },
  });
  assert.equal(response.status, 303);
  const setCookie = response.headers.get("Set-Cookie") ?? "";
  const cookie = setCookie.split(";")[0] ?? "";
  assert.match(
    setCookie,
    /^__Host-link-[A-Za-z0-9_-]{22}=[A-Za-z0-9_-]{43}; Path=\/; Secure; HttpOnly; SameSite=Lax; Max-Age=600$/,
  );
  return { location: response.headers.get("Location") ?? "", cookie };
}

/**
 * Hardcover's callback from the browser.
 *
 * @param query - Query fields.
 * @param cookie - Cookie header.
 * @returns The response.
 */
function hardcover(query: Record<string, string>, cookie: string): Promise<Response> {
  return call(`/v1/hardcover?${new URLSearchParams(query).toString()}`, {
    headers: { Cookie: cookie },
  });
}

describe("pages", () => {
  it("allow their one style sheet by its hash, and nothing else to run", async () => {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(STYLE));
    const hash = btoa(String.fromCharCode(...new Uint8Array(digest)));
    assert.equal(STYLE_HASH, `'sha256-${hash}'`);
    const reg = await register();
    const page = await call(`/v1/start/${reg["session"] ?? ""}`);
    const text = await page.text();
    const policy = page.headers.get("Content-Security-Policy") ?? "";
    assert.match(policy, new RegExp(`style-src ${STYLE_HASH.replaceAll("+", "\\+")};`));
    assert.match(policy, /img-src data:;/);
    assert.doesNotMatch(policy, /script-src|unsafe/);
    assert.doesNotMatch(text, /<script|\son[a-z]+=|style="/i);
    assert.equal(text.match(/<style>/g)?.length, 1);
    for (const src of text.matchAll(/<img src="([^"]+)"/g))
      assert.match(src[1] ?? "", /^data:image\//);
    assert.match(text, /alt="Hardcover"/);
  });
});

describe("relay", () => {
  it("gives a library its sealed code for the finish code, once", async () => {
    const key = await libraryKey();
    const reg = await register(key);
    assert.equal(reg["clientId"], "client-123");
    assert.equal(reg["redirectUri"], `${ORIGIN}/v1/hardcover`);
    assert.equal(reg["issuer"], HARDCOVER_ISSUER);
    assert.equal(reg["state"], reg["session"]);
    const session = reg["session"] ?? "";
    const secret = reg["pickupSecret"] ?? "";
    assert.equal(reg["pickupUrl"], `${ORIGIN}/v1/sessions/${session}/pickup`);
    const page = await call(`/v1/start/${session}`);
    assert.equal(page.status, 200);
    assert.match(await page.text(), /the Bookclerk library that sent you here/);
    assert.match(
      page.headers.get("Content-Security-Policy") ?? "",
      /default-src 'none';.*form-action 'self' https:\/\/hardcover\.app;/,
    );
    assert.equal((await present(session, secret, "BCDFGHJK")).status, 409);
    const { location, cookie } = await pressContinue(session);
    const authorize = new URL(location);
    assert.equal(authorize.origin + authorize.pathname, "https://hardcover.app/oauth2/authorize");
    assert.deepEqual(Object.fromEntries(authorize.searchParams), {
      response_type: "code",
      client_id: "client-123",
      redirect_uri: `${ORIGIN}/v1/hardcover`,
      scope: "read:catalog offline_access",
      state: session,
      code_challenge: CHALLENGE,
      code_challenge_method: "S256",
    });
    const answer = { code: "hc_ac_1", state: session, iss: HARDCOVER_ISSUER };
    const back = await hardcover(answer, cookie);
    assert.equal(back.status, 200);
    assert.equal(back.headers.get("Location"), null);
    assert.match(back.headers.get("Set-Cookie") ?? "", /Max-Age=0/);
    const text = await back.text();
    assert.doesNotMatch(text, /hc_ac_1/);
    const code = codeOn(text);
    assert.equal((await hardcover(answer, cookie)).status, 403);

    const stranger = "A".repeat(42) + "E";
    assert.equal((await present(session, stranger, code)).status, 403);
    const wrong = await present(session, secret, code === "ZZZZZZZZ" ? "BBBBBBBB" : "ZZZZZZZZ");
    assert.equal(wrong.status, 422);
    assert.deepEqual(await wrong.json(), { error: "wrong_code", left: MAX_WRONG_CODES - 1 });
    const ready = await present(session, secret, code);
    assert.equal(ready.status, 200);
    const { sealed } = (await ready.json()) as { sealed: string };
    assert.deepEqual(await open(key.privateKey, key.publicKey, sealed), {
      code: "hc_ac_1",
      iss: HARDCOVER_ISSUER,
    });
    assert.equal((await present(session, secret, code)).status, 404);
  });

  it("ends a sign-in after five wrong finish codes", async () => {
    const reg = await register();
    const session = reg["session"] ?? "";
    const secret = reg["pickupSecret"] ?? "";
    const { cookie } = await pressContinue(session);
    const back = await hardcover({ code: "c", state: session, iss: HARDCOVER_ISSUER }, cookie);
    const code = codeOn(await back.text());
    const wrong = code === "ZZZZZZZZ" ? "BBBBBBBB" : "ZZZZZZZZ";
    for (let left = MAX_WRONG_CODES - 1; left >= 0; left--)
      assert.deepEqual(await (await present(session, secret, wrong)).json(), {
        error: "wrong_code",
        left,
      });
    assert.equal((await present(session, secret, code)).status, 404);
  });

  it("ends a sign-in Hardcover refused", async () => {
    const reg = await register();
    const session = reg["session"] ?? "";
    const { cookie } = await pressContinue(session);
    const back = await hardcover({ error: "access_denied", state: session }, cookie);
    assert.match(await back.text(), /did not link/);
    assert.equal((await present(session, reg["pickupSecret"] ?? "", "BCDFGHJK")).status, 404);
  });

  it("reads a pickup request before it looks at the session", async () => {
    const session = "A".repeat(22);
    const post = (headers: Record<string, string>, body: string): Promise<Response> =>
      call(`/v1/sessions/${session}/pickup`, { method: "POST", headers, body });
    const auth = { Authorization: `Bearer ${"A".repeat(42)}E` };
    const type = { "Content-Type": "application/json" };
    assert.equal((await post(type, "{}")).status, 401);
    assert.equal((await post(auth, "{}")).status, 415);
    assert.equal((await post({ ...auth, ...type }, "{}")).status, 400);
    assert.equal((await post({ ...auth, ...type }, " ".repeat(2000))).status, 413);
    assert.equal((await post({ ...auth, ...type }, '{"code":"BCDFGHJK"}')).status, 404);
  });

  it("draws every letter of a finish code", () => {
    const seen = new Set<string>();
    for (let i = 0; i < 200; i++) {
      const code = finishCode();
      assert.match(code, /^[A-Z]{8}$/);
      for (const letter of code) seen.add(letter);
    }
    assert.deepEqual([...seen].sort().join(""), FINISH_CODE_ALPHABET);
  });

  it("refuses a callback from another browser, a bad issuer, or an unknown session", async () => {
    const session = (await register())["session"] ?? "";
    assert.equal(
      (await hardcover({ code: "c", state: session, iss: HARDCOVER_ISSUER }, "")).status,
      403,
    );
    const { cookie } = await pressContinue(session);
    const other = `${cookieName(session)}=${"B".repeat(42)}E`;
    assert.equal(
      (await hardcover({ code: "c", state: session, iss: HARDCOVER_ISSUER }, other)).status,
      403,
    );
    assert.equal(
      (await hardcover({ code: "c", state: session, iss: "https://evil.example" }, cookie)).status,
      400,
    );
    assert.equal((await call("/v1/hardcover?code=c")).status, 400);
    const unknown = "A".repeat(21) + "A";
    assert.equal(
      (
        await hardcover(
          { code: "c", state: unknown, iss: HARDCOVER_ISSUER },
          `${cookieName(unknown)}=x`,
        )
      ).status,
      404,
    );
  });

  it("refuses a callback after the session expired", async () => {
    const session = (await register())["session"] ?? "";
    const { cookie } = await pressContinue(session);
    env.SESSIONS.now += SESSION_TTL_MS;
    assert.equal(
      (await hardcover({ code: "c", state: session, iss: HARDCOVER_ISSUER }, cookie)).status,
      404,
    );
  });

  it("only lets the relay's own page press Continue, once", async () => {
    const session = (await register())["session"] ?? "";
    const forged = await call(`/v1/start/${session}`, {
      method: "POST",
      headers: { Origin: "https://evil.example" },
    });
    assert.equal(forged.status, 403);
    for (const site of ["cross-site", "same-site", "none"]) {
      const opaque = await call(`/v1/start/${session}`, {
        method: "POST",
        headers: { Origin: "null", "Sec-Fetch-Site": site },
      });
      assert.equal(opaque.status, 403, site);
    }
    const bare = await call(`/v1/start/${session}`, {
      method: "POST",
      headers: { Origin: "null" },
    });
    assert.equal(bare.status, 403);
    await pressContinue(session);
    const twice = await call(`/v1/start/${session}`, {
      method: "POST",
      headers: { Origin: ORIGIN },
    });
    assert.equal(twice.status, 404);
    assert.equal((await call(`/v1/start/${session}`)).status, 404);
    assert.equal((await call("/v1/start/not-an-id")).status, 404);
    assert.equal((await call(`/v1/start/${session}`, { method: "PUT" })).status, 405);
  });

  it("refuses bad registrations", async () => {
    const post = (body: string, type = "application/json"): Promise<Response> =>
      call("/v1/sessions", { method: "POST", headers: { "Content-Type": type }, body });
    assert.equal((await post("{}", "text/plain")).status, 415);
    assert.deepEqual(await (await post("{}")).json(), { error: "shape" });
    const noScopes = JSON.stringify({
      provider: "hardcover",
      challenge: CHALLENGE,
      scopes: [],
      pickupKey: "",
    });
    assert.deepEqual(await (await post(noScopes)).json(), { error: "scopes" });
    const huge = await call("/v1/sessions", {
      method: "POST",
      headers: { "Content-Type": "application/json", "Content-Length": "999999" },
      body: "{}",
    });
    assert.equal(huge.status, 413);
    // A streamed body has no Content-Length: the cap stops it while reading.
    let sent = 0;
    const endless = new ReadableStream<Uint8Array>({
      pull(controller) {
        sent += 1024;
        controller.enqueue(new Uint8Array(1024).fill(0x20));
      },
    });
    const streamed = await call("/v1/sessions", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: endless,
    });
    assert.equal(streamed.status, 413);
    const empty = await call("/v1/sessions", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
    });
    assert.equal(empty.status, 400);
    assert.ok(sent <= 4 * 4096 + 2048, `read ${sent} bytes`);
    assert.equal((await call("/v1/sessions")).status, 405);
    const unset: Env = { ...env, HARDCOVER_CLIENT_ID: "" };
    const off = await handle(
      new Request(ORIGIN + "/v1/sessions", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: "{}",
      }),
      unset,
    );
    assert.equal(off.status, 503);
  });

  it("rate limits each route", async () => {
    env = {
      ...env,
      LIMIT_REGISTER: new CountingLimiter(0),
      LIMIT_BROWSER: new CountingLimiter(0),
      LIMIT_PICKUP: new CountingLimiter(0),
    };
    const id = "A".repeat(22);
    assert.equal((await call("/v1/sessions", { method: "POST", body: "{}" })).status, 429);
    assert.equal((await call(`/v1/start/${id}`)).status, 429);
    assert.equal((await call("/v1/hardcover?state=x")).status, 429);
    assert.equal((await call(`/v1/sessions/${id}/pickup`, { method: "POST" })).status, 429);
  });

  it("counts every address of an IPv6 /64 as one client", async () => {
    env = {
      ...env,
      LIMIT_REGISTER: new CountingLimiter(1),
      LIMIT_BROWSER: new CountingLimiter(1),
      LIMIT_PICKUP: new CountingLimiter(1),
    };
    const id = "A".repeat(22);
    for (const [path, init] of [
      ["/v1/sessions", { method: "POST", body: "{}" }],
      [`/v1/start/${id}`, {}],
      [`/v1/sessions/${id}/pickup`, { method: "POST" }],
    ] as const) {
      const from = async (address: string) =>
        (await call(path, { ...init, headers: { "CF-Connecting-IP": address } })).status;
      assert.notEqual(await from("2001:db8:1:2::1"), 429, path);
      assert.equal(await from("2001:db8:1:2:a:b:c:d"), 429, path);
      assert.notEqual(await from("2001:db8:1:3::1"), 429, path);
    }
  });

  it("answers robots, unknown paths and wrong methods", async () => {
    assert.match(await (await call("/robots.txt")).text(), /Disallow: \//);
    assert.equal((await call("/")).status, 404);
    assert.equal((await call("/v1/hardcover", { method: "POST" })).status, 405);
    const id = "A".repeat(22);
    assert.equal((await call(`/v1/sessions/${id}/pickup`)).status, 405);
    const viaDefault = await worker.fetch(new Request(ORIGIN + "/robots.txt"), env, {
      waitUntil: () => assert.fail("only the confirm screen is counted"),
    });
    assert.equal(viaDefault.status, 200);
  });

  it("counts the confirm screen as a visit, with nothing about the sign-in", async () => {
    const { session } = await register();
    const visits: unknown[] = [];
    const later: Promise<unknown>[] = [];
    const visit = async (path: string): Promise<number> => {
      const headers = {
        "Sec-Fetch-Mode": "navigate",
        "Sec-Fetch-Dest": "document",
        "Sec-Fetch-Site": "cross-site",
        "Accept-Language": "nl-NL,nl;q=0.9",
      };
      const answer = await worker.fetch(
        new Request(ORIGIN + path, { headers }),
        { ...env, VISITS: { visit: async (v) => visits.push(v) } },
        { waitUntil: (work) => void later.push(work) },
      );
      await Promise.all(later);
      return answer.status;
    };
    assert.equal(await visit(`/v1/start/${session}`), 200);
    assert.deepEqual(visits, [{ site: "sign-in", country: null, language: "nl-NL" }]);
    assert.equal(await visit(`/v1/start/${"A".repeat(22)}`), 404, "a link that has expired");
    assert.equal(visits.length, 1);
  });

  it("reads cookies and escapes page text", () => {
    assert.equal(readCookie("a=1; b=2", "b"), "2");
    assert.equal(readCookie("a=1", "b"), undefined);
    assert.equal(readCookie(null, "b"), undefined);
    assert.equal(
      escapeHtml(`<a href="x">'&'</a>`),
      "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;",
    );
  });
});
