/** Reading a service account key and signing its token request. */

import assert from "node:assert/strict";
import { createVerify, generateKeyPairSync } from "node:crypto";
import { test } from "node:test";

import "./sdk.ts";
import { KEY_FIELDS, KEY_JSON, PUBLIC_KEY } from "./keys.ts";

const {
  KeyError,
  SCOPE,
  TOKEN_URI,
  keyToken,
  metadataToken,
  parseServiceAccountKey,
  signedAssertion,
} = await import("../src/account.ts");

/** Asserts a key is refused with a message matching `match`. */
function refused(text: string, match: RegExp): void {
  assert.throws(
    () => parseServiceAccountKey(text),
    (err: unknown) => err instanceof KeyError && match.test(err.message),
  );
}

/** Decodes one base64url JWT part as JSON. */
function part(text: string): Record<string, unknown> {
  return JSON.parse(Buffer.from(text, "base64url").toString("utf8")) as Record<string, unknown>;
}

test("a key's parts are read", () => {
  const key = parseServiceAccountKey(`  ${KEY_JSON}\n`);
  assert.equal(key.clientEmail, KEY_FIELDS.client_email);
  assert.equal(key.privateKeyId, "abc123");
  assert.equal(key.projectId, "my-project");
  assert.ok(key.privateKey.length > 1000);
  const { token_uri: _, ...noUri } = KEY_FIELDS;
  assert.equal(parseServiceAccountKey(JSON.stringify(noUri)).projectId, "my-project");
});

test("keys that cannot work are refused without repeating them", () => {
  const with_ = (over: Record<string, unknown>) => JSON.stringify({ ...KEY_FIELDS, ...over });
  refused("not json", /not JSON/);
  refused("[]", /not a JSON object/);
  refused("x".repeat(20_000), /too long/);
  refused(with_({ type: "authorized_user" }), /not a service account key/);
  refused(with_({ token_uri: "https://evil.example/token" }), /token_uri/);
  refused(with_({ client_email: undefined }), /no client_email/);
  refused(with_({ client_email: "no-at-sign" }), /client_email/);
  refused(with_({ private_key_id: "a b" }), /private_key_id/);
  refused(with_({ project_id: "X" }), /project_id/);
  refused(
    with_({ private_key: "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----" }),
    /PEM PRIVATE KEY/,
  );
  refused(
    with_({ private_key: "-----BEGIN PRIVATE KEY-----\n=A=\n-----END PRIVATE KEY-----" }),
    /base64/,
  );
});

test("the assertion is an RS256 JWT for Google's token endpoint", async () => {
  const jwt = await signedAssertion(parseServiceAccountKey(KEY_JSON), 1_700_000_000_500);
  const [header, claims, signature] = jwt.split(".") as [string, string, string];
  assert.deepEqual(part(header), { alg: "RS256", typ: "JWT", kid: "abc123" });
  assert.deepEqual(part(claims), {
    iss: KEY_FIELDS.client_email,
    scope: SCOPE,
    aud: TOKEN_URI,
    iat: 1_700_000_000,
    exp: 1_700_003_600,
  });
  const verify = createVerify("RSA-SHA256");
  verify.update(`${header}.${claims}`);
  assert.ok(verify.verify(PUBLIC_KEY, Buffer.from(signature, "base64url")));
});

test("a key that is not RSA is refused when signing", async () => {
  const ec = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const pem = ec.privateKey.export({ type: "pkcs8", format: "pem" }).toString();
  const key = parseServiceAccountKey(JSON.stringify({ ...KEY_FIELDS, private_key: pem }));
  await assert.rejects(signedAssertion(key, 0), KeyError);
});

test("the token request posts the assertion as a JWT bearer grant", async () => {
  const seen: { url: string; init: RequestInit }[] = [];
  const token = await keyToken(
    parseServiceAccountKey(KEY_JSON),
    (url, init) => {
      seen.push({ url, init });
      return Promise.resolve(
        Response.json({ access_token: "ya29.token", expires_in: 3599, token_type: "Bearer" }),
      );
    },
    () => 1_000,
  );
  assert.deepEqual(token, { value: "ya29.token", expiresAtMs: 1_000 + 3_599_000 });
  const [{ url, init }] = seen as [{ url: string; init: RequestInit }];
  assert.equal(url, TOKEN_URI);
  assert.equal(init.method, "POST");
  assert.equal(init.redirect, "manual");
  const form = new URLSearchParams(String(init.body));
  assert.equal(form.get("grant_type"), "urn:ietf:params:oauth:grant-type:jwt-bearer");
  assert.equal(form.get("assertion")?.split(".").length, 3);
});

test("the metadata server is asked with its flavor header", async () => {
  let headers: Headers | undefined;
  const token = await metadataToken(
    (_, init) => {
      headers = new Headers(init.headers);
      return Promise.resolve(Response.json({ access_token: "meta", expires_in: 100 }));
    },
    () => 0,
  );
  assert.equal(token.value, "meta");
  assert.equal(headers?.get("metadata-flavor"), "Google");
});
