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
  parseCallbackTarget,
  parseMe,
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
 * @returns The options and the requests seen.
 */
function scripted(replies: Array<(seen: Seen) => Response | Promise<Response>>): {
  options: LinkOptions;
  seen: Seen[];
} {
  const seen: Seen[] = [];
  let clock = 1_000_000;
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
    sleep: (ms) => {
      clock += ms;
      return Promise.resolve();
    },
    now: () => clock,
  };
  return { options, seen };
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
 * @param pickup - Whether to include the pickup fields.
 * @returns The answer body.
 */
function relayAnswer(pickup: boolean): Record<string, unknown> {
  const session = "AbCdEfGhIjKlMnOpQrStUv";
  return {
    session,
    state: session,
    startUrl: `${RELAY_ORIGIN}/v1/start/${session}`,
    clientId: "client-1",
    redirectUri: `${RELAY_ORIGIN}/v1/hardcover`,
    issuer: ISSUER,
    expiresAt: 0,
    ...(pickup
      ? {
          pickupUrl: `${RELAY_ORIGIN}/v1/sessions/${session}/pickup`,
          pickupSecret: "s3cret-pickup",
        }
      : {}),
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
  assert.ok(parseRelaySession(relayAnswer(false), false));
  assert.ok(parseRelaySession(relayAnswer(true), true)?.pickup);
  assert.equal(parseRelaySession(relayAnswer(false), true), undefined);
  for (const [field, value] of [
    ["state", "other-state-value-x"],
    ["startUrl", "https://evil.example/v1/start/x"],
    ["redirectUri", "https://evil.example/cb"],
    ["issuer", "https://evil.example"],
    ["session", "short"],
    ["clientId", ""],
  ] as const) {
    assert.equal(
      parseRelaySession({ ...relayAnswer(false), [field]: value }, false),
      undefined,
      field,
    );
  }
  assert.equal(parseRelaySession(null, false), undefined);
});

test("callbacks must be this session's, from Hardcover", () => {
  const path = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";
  const ok = `${path}/callback?code=c1&state=S&iss=${encodeURIComponent(ISSUER)}`;
  assert.deepEqual(parseCallbackTarget(ok, path, "S"), { kind: "code", code: "c1" });
  assert.deepEqual(parseCallbackTarget(`${path}/callback?error=access_denied&state=S`, path, "S"), {
    kind: "error",
    error: "access_denied",
  });
  assert.equal(parseCallbackTarget(ok, path, "T"), undefined);
  assert.equal(parseCallbackTarget(ok.replace("iss=", "iss=x"), path, "S"), undefined);
  assert.equal(parseCallbackTarget(`${path}/other?code=c&state=S`, path, "S"), undefined);
  assert.equal(parseCallbackTarget(`${path}/callback`, path, "S"), undefined);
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
  assert.deepEqual(await openPickup(key, sealed), { kind: "code", code: "c9" });
  assert.deepEqual(await openPickup(key, await seal(key.publicKey, { error: "access_denied" })), {
    kind: "error",
    error: "access_denied",
  });
  assert.equal(
    await openPickup(key, await seal(key.publicKey, { code: "c", iss: "x" })),
    undefined,
  );
  const other = await pickupKey();
  assert.equal(await openPickup(other, sealed), undefined);
  assert.equal(await openPickup(key, "AAAA"), undefined);
  assert.equal(await openPickup(key, "not base64!"), undefined);
});

test("redirect mode: the browser brings the code back to the host's route", async () => {
  resetPending();
  const path = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";
  const { options, seen } = scripted([
    () => json(relayAnswer(false), 201),
    () => json(TOKEN),
    () => json(ME),
  ]);
  const started = await start(options, { path, origin: "https://books.example.com/" });
  assert.equal(started.url, `${RELAY_ORIGIN}/v1/start/${started.sessionId}`);
  const registration = JSON.parse(seen[0]?.body ?? "") as Record<string, unknown>;
  assert.equal(registration["mode"], "redirect");
  assert.equal(registration["returnUrl"], `https://books.example.com${path}/callback`);
  assert.deepEqual(registration["scopes"], [
    "read:catalog",
    "read:me",
    "read:library",
    "write:library",
    "write:reviews",
    "offline_access",
  ]);

  const finished = complete(options, started.sessionId);
  const page = request(
    started.sessionId,
    `${path}/callback?code=c1&state=${started.sessionId}&iss=${encodeURIComponent(ISSUER)}`,
  );
  assert.equal(page.status, 200);
  const { me, credentials } = await finished;
  assert.deepEqual(me, { id: "42", username: "reader" });
  assert.equal(credentials.accessToken, "access-1");
  const form = new URLSearchParams(seen[1]?.body ?? "");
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
  assert.equal(seen[2]?.headers.get("authorization"), "Bearer access-1");
  // The session is spent.
  assert.equal(request(started.sessionId, "/x").status, 404);
});

test("pickup mode: the plugin polls the relay and opens the sealed code", async () => {
  resetPending();
  let publicKey: Uint8Array = new Uint8Array();
  const { options, seen } = scripted([
    (req) => {
      const body = JSON.parse(req.body) as Record<string, unknown>;
      publicKey = fromBase64Url(String(body["pickupKey"])) ?? new Uint8Array();
      return json(relayAnswer(true), 201);
    },
    () => json({ status: "pending" }, 202),
    async () => json({ sealed: await seal(publicKey, { code: "c2", iss: ISSUER }) }),
    () => json(TOKEN),
    () => json(ME),
  ]);
  const started = await start(options, { path: "/api/portal/sign-in/x" });
  assert.equal((JSON.parse(seen[0]?.body ?? "") as Record<string, unknown>)["mode"], "pickup");
  const { me } = await complete(options, started.sessionId);
  assert.equal(me.id, "42");
  assert.equal(seen[1]?.headers.get("authorization"), "Bearer s3cret-pickup");
  assert.equal(new URLSearchParams(seen[3]?.body ?? "").get("code"), "c2");
});

test("a refused registration, a declined sign-in and a lost pickup fail", async () => {
  resetPending();
  const refused = scripted([() => json({ error: "scopes" }, 400)]);
  await assert.rejects(start(refused.options, { path: "/p" }), ProviderFailure);

  const declined = scripted([
    () => json(relayAnswer(true), 201),
    async () => json({ sealed: "AAAA" }),
  ]);
  const started = await start(declined.options, { path: "/p" });
  await assert.rejects(complete(declined.options, started.sessionId), ProviderFailure);
  await assert.rejects(complete(declined.options, started.sessionId), /unknown sign-in/);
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

/**
 * Options for a pickup sign-in whose relay hands back `message`, then
 * answers the later requests with `rest`.
 *
 * @param message - The sealed callback.
 * @param rest - Answers after the pickup.
 * @returns The scripted options.
 */
function pickupWith(
  message: unknown,
  rest: Array<(seen: Seen) => Response | Promise<Response>>,
): ReturnType<typeof scripted> {
  let publicKey: Uint8Array = new Uint8Array();
  return scripted([
    (req) => {
      const body = JSON.parse(req.body) as Record<string, unknown>;
      publicKey = fromBase64Url(String(body["pickupKey"])) ?? new Uint8Array();
      return json(relayAnswer(true), 201);
    },
    async () => json({ sealed: await seal(publicKey, message) }),
    ...rest,
  ]);
}

test("a declined, unusable or nameless sign-in fails with the reason", async () => {
  resetPending();
  const cases: Array<[ReturnType<typeof scripted>, RegExp]> = [
    [pickupWith({ error: "access_denied" }, []), /did not link the account \(access_denied\)/],
    [
      pickupWith({ code: "c", iss: ISSUER }, [() => json({ error: "invalid_grant" }, 400)]),
      /refused the sign-in/,
    ],
    [
      pickupWith({ code: "c", iss: ISSUER }, [() => json({ access_token: "a" })]),
      /token answer was not usable \(HTTP 200\)/,
    ],
    [
      pickupWith({ code: "c", iss: ISSUER }, [() => json(TOKEN), () => json({}, 401)]),
      /did not say who signed in \(HTTP 401\)/,
    ],
    [
      pickupWith({ code: "c", iss: ISSUER }, [
        () => json(TOKEN),
        () => new Response("not json", { status: 200 }),
      ]),
      /did not say who signed in/,
    ],
  ];
  for (const [{ options }, reason] of cases) {
    const started = await start(options, { path: "/p" });
    await assert.rejects(complete(options, started.sessionId), reason);
  }
});

test("a pickup nobody finishes gives up after ten minutes", async () => {
  resetPending();
  const pending = (): Response => json({ status: "pending" }, 202);
  const { options } = scripted([
    () => json(relayAnswer(true), 201),
    ...Array.from({ length: 400 }, () => pending),
  ]);
  const started = await start(options, { path: "/p" });
  await assert.rejects(complete(options, started.sessionId), /within ten minutes/);
});

test("a relay that cannot be reached fails as unavailable", async () => {
  resetPending();
  const { options } = scripted([
    () => {
      throw new Error("connection reset");
    },
  ]);
  await assert.rejects(start(options, { path: "/p" }), /failed: connection reset/);
});
