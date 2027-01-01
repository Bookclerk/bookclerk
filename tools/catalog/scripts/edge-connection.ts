/** Replay public book and podcast queries over the authenticated API. No user queries or credentials are logged. */
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { sessionBody } from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/client.ts";
import {
  ORIGIN,
  SESSION_WORK_BITS,
} from "../../../crates/bookclerk-plugins/optional/metadata-catalog/src/protocol.ts";
const origin = process.env["STAGE_ORIGIN"] ?? ORIGIN;
const secret = process.env["STAGE_KEY"];
export const staging = origin !== ORIGIN;
if (staging) {
  assert.equal(origin, "http://127.0.0.1:8787");
  assert.ok(secret);
} else assert.ok(!secret);
const headers = new Headers({ "content-type": "application/json" });
if (secret) headers.set("x-stage-key", secret);
const session = "/catalog/v1/session";
const search = "/catalog/v1/search";
/** Refuse redirects, including those of a transient preview. */
export function send(path: string, body: string, auth = headers, titles = false) {
  const requestHeaders = new Headers(auth);
  if (titles) requestHeaders.set("x-catalog-view", "titles");
  return fetch(origin + path, {
    method: "POST",
    headers: requestHeaders,
    body,
    redirect: "error",
    signal: AbortSignal.timeout(20000),
  });
}

/** Wait for preview startup without sending a session credential. */
export async function connect() {
  for (let attempt = 0; attempt < 14; attempt++) {
    const result = await send(search, "{}").catch(() => undefined);
    await result?.body?.cancel();
    if (result?.status === 401) break;
    if (!staging || attempt === 13) throw new Error("unavailable");
    await delay(4000);
  }
  if (staging) {
    const blocked = await send(search, "{}", new Headers());
    await blocked.body?.cancel();
    assert.equal(blocked.status, 404);
  }

  const url = (staging ? "https://stage.invalid" : origin) + session;
  const response = await send(
    session,
    await sessionBody(url, Math.floor(Date.now() / 1000), SESSION_WORK_BITS),
  );
  assert.equal(response.status, 200);
  const { token } = (await response.json()) as { token: string };
  assert.ok(token);
  headers.set("authorization", "Bearer " + token);
}
