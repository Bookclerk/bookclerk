/** Getting a token from Entra ID or the instance metadata service. */

import assert from "node:assert/strict";
import { test } from "node:test";

import "./sdk.ts";

const { fetchToken } = await import("../src/token.ts");
const { TokenError } = await import("@bookclerk/cloud-telemetry/oauth");

/** A GUID. */
const GUID = "11111111-2222-3333-4444-555555555555";

test("a client secret is exchanged with Entra ID in the body", async () => {
  const seen: { url: string; init: RequestInit }[] = [];
  const token = await fetchToken(
    {
      kind: "clientSecret",
      tenantId: "contoso.onmicrosoft.com",
      clientId: GUID,
      clientSecret: "s&c=ret",
    },
    (url, init) => {
      seen.push({ url, init });
      return Promise.resolve(
        Response.json({
          token_type: "Bearer",
          expires_in: 3599,
          ext_expires_in: 3599,
          access_token: "entra",
        }),
      );
    },
    () => 0,
  );
  assert.deepEqual(token, { value: "entra", expiresAtMs: 3_599_000 });
  const [request] = seen;
  assert.equal(
    request?.url,
    "https://login.microsoftonline.com/contoso.onmicrosoft.com/oauth2/v2.0/token",
  );
  assert.equal(request?.init.method, "POST");
  assert.equal(request?.init.redirect, "manual");
  const form = new URLSearchParams(request?.init.body as string);
  assert.deepEqual(Object.fromEntries(form), {
    grant_type: "client_credentials",
    client_id: GUID,
    client_secret: "s&c=ret",
    scope: "https://monitor.azure.com/.default",
  });
  assert.ok(!request?.url.includes("ret"), "the secret is not in the URL");
});

test("a managed identity asks the metadata service", async () => {
  const urls: string[] = [];
  const headers: Headers[] = [];
  const fetcher = (url: string, init: RequestInit): Promise<Response> => {
    urls.push(url);
    headers.push(new Headers(init.headers));
    return Promise.resolve(
      Response.json({ access_token: "mi", expires_in: "86399", token_type: "Bearer" }),
    );
  };
  assert.equal(
    (await fetchToken({ kind: "managedIdentity", clientId: undefined }, fetcher)).value,
    "mi",
  );
  await fetchToken({ kind: "managedIdentity", clientId: GUID }, fetcher);
  assert.equal(
    urls[0],
    "http://169.254.169.254/metadata/identity/oauth2/token?api-version=2018-02-01&resource=https%3A%2F%2Fmonitor.azure.com",
  );
  assert.equal(new URL(urls[1] ?? "").searchParams.get("client_id"), GUID);
  assert.equal(headers[0]?.get("metadata"), "true");
});

test("a refused secret names Entra ID's error", async () => {
  const err = await fetchToken(
    { kind: "clientSecret", tenantId: GUID, clientId: GUID, clientSecret: "bad" },
    () =>
      Promise.resolve(
        Response.json(
          {
            error: "invalid_client",
            error_description: "AADSTS7000215: Invalid client secret provided.",
          },
          { status: 401 },
        ),
      ),
  ).catch((e: unknown) => e);
  assert.ok(err instanceof TokenError);
  assert.equal(err.retry, false);
  assert.equal(
    err.message,
    "Entra ID token: HTTP 401 (invalid_client: AADSTS7000215: Invalid client secret provided.)",
  );
});
