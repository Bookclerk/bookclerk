/**
 * Tests for linking a Hardcover account through the sign-in relay
 * (`src/link.ts`) and the sans-IO pieces it uses (`src/signin.ts`).
 *
 * The relay and Hardcover are scripted `fetch` answers. Pickup sealing is
 * done here the way the relay's `seal.ts` documents it, so the test checks
 * the format rather than the plugin against itself.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import { ProviderFailure } from "../src/hardcover.ts";
import { complete, refresh, request, resetPending, start, type LinkOptions } from "../src/link.ts";
import {
  ISSUER,
  PICKUP_KEY_BYTES,
  RELAY_ORIGIN,
  base64Url,
  decodeCredentials,
  encodeCredentials,
  fromBase64Url,
  openPickup,
  parseFinishForm,
  parseMe,
  parsePickupReply,
  parseRelaySession,
  parseTokenReply,
  pickupKey,
  pkce,
} from "../src/signin.ts";

/** One request the scripted `fetch` saw. */
interface Seen {
  /** URL. */
  url: string;
  /** Method. */
  method: string | undefined;
  /** Request body as text. */
  body: string;
  /** Headers. */
  headers: Headers;
}

/**
 * Link options whose `fetch` answers from `replies`, in order.
 *
 * @param replies - Builds each answer from the request.
 * @returns The options, the requests seen, and the timers running.
 */
function scripted(replies: Array<(seen: Seen) => Response | Promise<Response>>): {
  options: LinkOptions;
  seen: Seen[];
  timers: Set<() => void>;
} {
  const seen: Seen[] = [];
  const timers = new Set<() => void>();
  const options: LinkOptions = {
    fetch: (url, init) => {
      const entry = {
        url,
        method: init.method,
        body: typeof init.body === "string" ? init.body : "",
        headers: new Headers(init.headers),
      };
      seen.push(entry);
      const next = replies.shift();
      if (next === undefined) return Promise.reject(new Error("no reply scripted"));
      return Promise.resolve(next(entry));
    },
    version: "0.1.0",
    timer: (_ms, fire) => {
      timers.add(fire);
      return () => timers.delete(fire);
    },
    now: () => 1_000_000,
  };
  return { options, seen, timers };
}

/**
 * A JSON response.
 *
 * @param body - Body value.
 * @param status - HTTP status.
 * @returns The response.
 */
function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status });
}

/**
 * The relay's registration answer.
 *
 * @returns The answer body.
 */
function relayAnswer(): Record<string, unknown> {
  const session = "AbCdEfGhIjKlMnOpQrStUv";
  return {
    session,
    state: session,
    startUrl: `${RELAY_ORIGIN}/v1/start/${session}`,
    clientId: "client-1",
    redirectUri: `${RELAY_ORIGIN}/v1/hardcover`,
    issuer: ISSUER,
    expiresAt: 0,
    pickupUrl: `${RELAY_ORIGIN}/v1/sessions/${session}/pickup`,
    pickupSecret: "s3cret-pickup",
  };
}

/** Hardcover's token answer. */
const TOKEN = {
  access_token: "access-1",
  refresh_token: "refresh-1",
  token_type: "Bearer",
  expires_in: 604800,
};

/** Hardcover's `me` answer. */
const ME = { data: { me: [{ id: 42, username: "reader" }] } };

/**
 * Seals a pickup message the way the relay does (an independent copy of
 * `tools/link/seal.ts`).
 *
 * @param recipient - The plugin's public key, raw.
 * @param message - The message.
 * @returns Sealed base64url.
 */
async function seal(recipient: Uint8Array, message: unknown): Promise<string> {
  const curve = { name: "ECDH", namedCurve: "P-384" } as const;
  const eph = (await crypto.subtle.generateKey(curve, true, ["deriveBits"])) as CryptoKeyPair;
  const ephPublic = new Uint8Array(await crypto.subtle.exportKey("raw", eph.publicKey));
  const peer = await crypto.subtle.importKey("raw", Uint8Array.from(recipient), curve, false, []);
  const shared = await crypto.subtle.deriveBits(
    { name: "ECDH", public: peer },
    eph.privateKey,
    384,
  );
  const hkdf = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  const salt = Uint8Array.from([...ephPublic, ...recipient]);
  const key = await crypto.subtle.deriveKey(
    {
      name: "HKDF",
      hash: "SHA-256",
      salt,
      info: new TextEncoder().encode("bookclerk-link v1 pickup"),
    },
    hkdf,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
  );
  const nonce = crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: nonce },
      key,
      new TextEncoder().encode(JSON.stringify(message)),
    ),
  );
  return base64Url(new Uint8Array([...ephPublic, ...nonce, ...ct]));
}

test("PKCE challenges are the S256 of their verifier", async () => {
  const pair = await pkce();
  assert.match(pair.verifier, /^[A-Za-z0-9_-]{43}$/);
  const digest = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(pair.verifier)),
  );
  assert.equal(pair.challenge, base64Url(digest));
  assert.deepEqual(fromBase64Url(base64Url(digest)), digest);
  assert.equal(fromBase64Url("a"), undefined);
  assert.equal(fromBase64Url("a+b/"), undefined);
});

test("credentials round-trip and refuse anything else", () => {
  const credentials = {
    accessToken: "a-1",
    refreshToken: "r-1",
    expiresAtMs: 5,
    clientId: "c-1",
  };
  assert.deepEqual(decodeCredentials(encodeCredentials(credentials)), credentials);
  for (const bad of [
    "",
    "{",
    "[]",
    JSON.stringify({ v: 2, ...credentials }),
    JSON.stringify({ v: 1, ...credentials, accessToken: "has space" }),
    JSON.stringify({ v: 1, ...credentials, expiresAtMs: -1 }),
    JSON.stringify({ v: 1, ...credentials, expiresAtMs: 1.5 }),
  ]) {
    assert.equal(decodeCredentials(new TextEncoder().encode(bad)), undefined, bad);
  }
  assert.equal(decodeCredentials(new Uint8Array([0xff, 0xfe])), undefined);
});

test("relay answers are checked field by field", () => {
  assert.ok(parseRelaySession(relayAnswer()));
  for (const [field, value] of [
    ["state", "other-state-value-x"],
    ["startUrl", "https://evil.example/v1/start/x"],
    ["redirectUri", "https://evil.example/cb"],
    ["issuer", "https://evil.example"],
    ["session", "short"],
    ["clientId", ""],
    ["pickupUrl", "https://evil.example/pickup"],
    ["pickupSecret", undefined],
  ] as const) {
    assert.equal(parseRelaySession({ ...relayAnswer(), [field]: value }), undefined, field);
  }
  assert.equal(parseRelaySession(null), undefined);
});

test("a finish code is read however people type it", () => {
  const form = (text: string): string | undefined =>
    parseFinishForm(new TextEncoder().encode(text));
  for (const typed of ["BCDF-GHJK", "bcdfghjk", "+bcdf+ghjk+", "code=x&"])
    assert.equal(form(`code=${typed}`), typed.startsWith("code") ? undefined : "BCDFGHJK", typed);
  for (const bad of ["", "code=", "code=BCDF", "code=ABCDFGHJ", "code=BCDFGHJK&code=BCDFGHJK"])
    assert.equal(form(bad), undefined, bad);
  assert.equal(form(`code=BCDFGHJK&x=${"y".repeat(2000)}`), undefined);
});

test("relay answers to a finish code say what they mean", () => {
  assert.deepEqual(parsePickupReply(200, { sealed: "AAAA" }), { kind: "sealed", sealed: "AAAA" });
  assert.deepEqual(parsePickupReply(422, { left: 3 }), { kind: "wrong", left: 3 });
  assert.deepEqual(parsePickupReply(409, undefined), { kind: "pending" });
  assert.deepEqual(parsePickupReply(404, undefined), { kind: "gone" });
  for (const [status, body] of [
    [200, {}],
    [200, "x"],
    [422, { left: 99 }],
    [422, { left: 0.5 }],
    [429, {}],
    [0, undefined],
  ] as const)
    assert.deepEqual(parsePickupReply(status, body), { kind: "busy" }, `${status}`);
});

test("token answers need a bearer token with a lifetime", () => {
  assert.deepEqual(parseTokenReply(TOKEN, "c", 1000), {
    accessToken: "access-1",
    refreshToken: "refresh-1",
    expiresAtMs: 1000 + 604800 * 1000,
    clientId: "c",
  });
  const { refresh_token: _dropped, ...noRefresh } = TOKEN;
  assert.equal(parseTokenReply(noRefresh, "c", 0, "old-refresh")?.refreshToken, "old-refresh");
  assert.equal(parseTokenReply(noRefresh, "c", 0), undefined);
  assert.equal(parseTokenReply({ ...TOKEN, token_type: "mac" }, "c", 0), undefined);
  assert.equal(parseTokenReply({ ...TOKEN, expires_in: 0 }, "c", 0), undefined);
  assert.equal(parseTokenReply("x", "c", 0), undefined);
});

test("me names the account from a list or an object", () => {
  assert.deepEqual(parseMe(ME), { id: "42", username: "reader" });
  assert.deepEqual(parseMe({ data: { me: { id: 7 } } }), { id: "7", username: "" });
  assert.equal(parseMe({ data: { me: [] } }), undefined);
  assert.equal(parseMe({ data: { me: [{ id: "42" }] } }), undefined);
  assert.equal(parseMe({ errors: [] }), undefined);
});

test("a sealed pickup opens only with its own key", async () => {
  const key = await pickupKey();
  assert.equal(key.publicKey.length, PICKUP_KEY_BYTES);
  const sealed = await seal(key.publicKey, { code: "c9", iss: ISSUER });
  assert.equal(await openPickup(key, sealed), "c9");
  assert.equal(
    await openPickup(key, await seal(key.publicKey, { error: "access_denied" })),
    undefined,
  );
  assert.equal(
    await openPickup(key, await seal(key.publicKey, { code: "c", iss: "x" })),
    undefined,
  );
  const other = await pickupKey();
  assert.equal(await openPickup(other, sealed), undefined);
  assert.equal(await openPickup(key, "AAAA"), undefined);
  assert.equal(await openPickup(key, "not base64!"), undefined);
});

/** The host's sign-in path in the tests. */
const PATH = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";

/**
 * Sends a browser request to the plugin's page.
 *
 * @param options - Link options.
 * @param sessionId - The sign-in.
 * @param code - The finish code to post, or `undefined` for a page load.
 * @returns The status, the page's text and whether the browser is done.
 */
async function visit(
  options: LinkOptions,
  sessionId: string,
  code?: string,
): Promise<{ status: number; text: string; finished: boolean }> {
  const answer = await request(options, sessionId, {
    method: code === undefined ? "GET" : "POST",
    target: PATH,
    body: new TextEncoder().encode(code === undefined ? "" : `code=${code}`),
  });
  return {
    status: answer.status,
    text: new TextDecoder().decode(answer.body),
    finished: answer.finished,
  };
}

/**
 * Options for a sign-in whose relay answers the first finish code with
 * `message`, sealed, then answers the later requests with `rest`.
 *
 * @param message - The sealed message.
 * @param rest - Answers after the pickup.
 * @param before - Answers to finish codes before the right one.
 * @returns The scripted options.
 */
function relayWith(
  message: unknown,
  rest: Array<(seen: Seen) => Response | Promise<Response>>,
  before: Array<() => Response> = [],
): ReturnType<typeof scripted> {
  let publicKey: Uint8Array = new Uint8Array();
  return scripted([
    (req) => {
      const body = JSON.parse(req.body) as Record<string, unknown>;
      publicKey = fromBase64Url(String(body["pickupKey"])) ?? new Uint8Array();
      return json(relayAnswer(), 201);
    },
    ...before,
    async () => json({ sealed: await seal(publicKey, message) }),
    ...rest,
  ]);
}

test("an account is linked for the finish code typed into the library", async () => {
  resetPending();
  const { options, seen, timers } = relayWith(
    { code: "c1", iss: ISSUER },
    [() => json(TOKEN), () => json(ME)],
    [
      () => json({ error: "pending" }, 409),
      () => json({ error: "wrong_code", left: 4 }, 422),
      () => json({ error: "wrong_code", left: 1 }, 422),
      () => json({}, 429),
    ],
  );
  const started = await start(options, PATH);
  assert.equal(started.url, PATH);
  const registration = JSON.parse(seen[0]?.body ?? "") as Record<string, unknown>;
  assert.deepEqual(Object.keys(registration).sort(), [
    "challenge",
    "pickupKey",
    "provider",
    "scopes",
  ]);
  assert.deepEqual(registration["scopes"], [
    "read:catalog",
    "read:me",
    "read:library",
    "write:library",
    "write:reviews",
    "offline_access",
  ]);

  const linked = complete(options, started.sessionId);
  const steps = await visit(options, started.sessionId);
  assert.equal(steps.status, 200);
  assert.ok(steps.text.includes(`href="${RELAY_ORIGIN}/v1/start/${started.sessionId}"`));
  assert.match(steps.text, /<form method="post">/);
  assert.match((await visit(options, started.sessionId, "nope")).text, /not a code/);
  assert.equal(seen.length, 1, "a code that cannot be right is not sent");
  assert.match((await visit(options, started.sessionId, "BCDFGHJK")).text, /Finish step 1 first/);
  assert.match((await visit(options, started.sessionId, "BCDFGHJK")).text, /4 tries left/);
  assert.match((await visit(options, started.sessionId, "BCDFGHJK")).text, /1 try left/);
  assert.match((await visit(options, started.sessionId, "BCDFGHJK")).text, /Try again/);
  const done = await visit(options, started.sessionId, "zzzz-zzzz");
  assert.ok(done.finished);

  const { me, credentials } = await linked;
  assert.deepEqual(me, { id: "42", username: "reader" });
  assert.equal(credentials.accessToken, "access-1");
  assert.equal(seen[5]?.url, `${RELAY_ORIGIN}/v1/sessions/${started.sessionId}/pickup`);
  assert.equal(seen[5]?.method, "POST");
  assert.equal(seen[5]?.headers.get("authorization"), "Bearer s3cret-pickup");
  assert.deepEqual(JSON.parse(seen[5]?.body ?? ""), { code: "ZZZZZZZZ" });
  const form = new URLSearchParams(seen[6]?.body ?? "");
  assert.equal(form.get("grant_type"), "authorization_code");
  assert.equal(form.get("code"), "c1");
  assert.equal(form.get("client_id"), "client-1");
  assert.equal(form.get("redirect_uri"), `${RELAY_ORIGIN}/v1/hardcover`);
  const challenge = base64Url(
    new Uint8Array(
      await crypto.subtle.digest(
        "SHA-256",
        new TextEncoder().encode(form.get("code_verifier") ?? ""),
      ),
    ),
  );
  assert.equal(challenge, registration["challenge"]);
  assert.equal(seen[7]?.headers.get("authorization"), "Bearer access-1");
  // The sign-in is spent, and its timer stopped.
  assert.equal((await visit(options, started.sessionId)).status, 404);
  assert.equal(timers.size, 0);
});

test("a form sent twice at once is checked once", async () => {
  resetPending();
  const { options, seen } = relayWith({ code: "c1", iss: ISSUER }, [
    () => json(TOKEN),
    () => json(ME),
  ]);
  const { sessionId } = await start(options, PATH);
  const linked = complete(options, sessionId);
  const both = await Promise.all([
    visit(options, sessionId, "BCDFGHJK"),
    visit(options, sessionId, "BCDFGHJK"),
  ]);
  assert.ok(both.every((page) => page.finished));
  await linked;
  assert.equal(seen.filter((req) => req.url.endsWith("/pickup")).length, 1);
});

test("a sign-in without a page, a refused one and another address fail", async () => {
  resetPending();
  await assert.rejects(start(scripted([]).options, ""), /from Accounts in the web app/);
  const refused = scripted([() => json({ error: "scopes" }, 400)]);
  await assert.rejects(start(refused.options, PATH), ProviderFailure);
  const { options } = scripted([() => json(relayAnswer(), 201)]);
  const { sessionId } = await start(options, PATH);
  const elsewhere = await request(options, sessionId, {
    method: "GET",
    target: `${PATH}/callback?code=c`,
    body: new Uint8Array(),
  });
  assert.equal(elsewhere.status, 404);
  await assert.rejects(complete(options, "other"), /unknown sign-in/);
});

test("a sign-in the relay ended fails with the reason", async () => {
  const cases: Array<[() => Response, RegExp]> = [
    [() => json({ error: "wrong_code", left: 0 }, 422), /too many wrong finish codes/],
    [() => json({ error: "gone" }, 404), /declined, or took too long/],
    [() => json({ sealed: "AAAA" }), /could not be opened/],
  ];
  for (const [reply, reason] of cases) {
    resetPending();
    const { options } = scripted([() => json(relayAnswer(), 201), reply]);
    const { sessionId } = await start(options, PATH);
    const ended = await visit(options, sessionId, "BCDFGHJK");
    assert.equal(ended.status, 410);
    assert.match(ended.text, /Start again/);
    assert.ok(!ended.finished);
    await assert.rejects(complete(options, sessionId), reason);
  }
});

test("refresh renews only near expiry and keeps a rotated token", async () => {
  const stored = {
    accessToken: "a",
    refreshToken: "r-old",
    expiresAtMs: 1_000_000 + 3_600_000,
    clientId: "c",
  };
  const quiet = scripted([]);
  assert.equal(await refresh(quiet.options, stored, 60_000), undefined);
  const { options, seen } = scripted([() => json({ ...TOKEN, refresh_token: "r-new" })]);
  const renewed = await refresh(options, stored, 7_200_000);
  assert.equal(renewed?.refreshToken, "r-new");
  const form = new URLSearchParams(seen[0]?.body ?? "");
  assert.equal(form.get("grant_type"), "refresh_token");
  assert.equal(form.get("refresh_token"), "r-old");
  const denied = scripted([() => json({ error: "invalid_grant" }, 400)]);
  await assert.rejects(refresh(denied.options, stored, 7_200_000), /link the account again/);
  const busy = scripted([() => json({}, 429)]);
  await assert.rejects(refresh(busy.options, stored, 7_200_000), /fewer requests/);
});

test("an unusable or nameless sign-in fails with the reason", async () => {
  const code = { code: "c", iss: ISSUER };
  const cases: Array<[ReturnType<typeof scripted>, RegExp]> = [
    [relayWith(code, [() => json({ error: "invalid_grant" }, 400)]), /refused the sign-in/],
    [
      relayWith(code, [() => json({ access_token: "a" })]),
      /token answer was not usable \(HTTP 200\)/,
    ],
    [
      relayWith(code, [() => json(TOKEN), () => json({}, 401)]),
      /did not say who signed in \(HTTP 401\)/,
    ],
    [
      relayWith(code, [() => json(TOKEN), () => new Response("not json", { status: 200 })]),
      /did not say who signed in/,
    ],
  ];
  for (const [{ options }, reason] of cases) {
    resetPending();
    const { sessionId } = await start(options, PATH);
    assert.ok((await visit(options, sessionId, "BCDFGHJK")).finished);
    await assert.rejects(complete(options, sessionId), reason);
  }
});

test("a sign-in nobody finishes gives up after ten minutes", async () => {
  resetPending();
  const { options, timers } = scripted([() => json(relayAnswer(), 201)]);
  const { sessionId } = await start(options, PATH);
  const linked = complete(options, sessionId);
  for (const fire of timers) fire();
  await assert.rejects(linked, /within ten minutes/);
});

test("a relay that cannot be reached fails as unavailable", async () => {
  resetPending();
  const { options } = scripted([
    () => {
      throw new Error("connection reset");
    },
  ]);
  await assert.rejects(start(options, PATH), /failed: connection reset/);
});
