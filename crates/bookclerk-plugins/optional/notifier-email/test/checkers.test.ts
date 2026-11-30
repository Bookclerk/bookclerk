/**
 * The HTTPS checkers against a stubbed global `fetch`: the requests they
 * make, the body cap, and how failures read.
 */

import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { CheckerFailure, HttpCheckers, readCapped } from "../src/checkers.ts";
import { MAX_ANSWER_BYTES } from "../src/deliverability.ts";

/** The real `fetch`, put back after each test. */
const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

/** Requests the stub saw. */
let seen: { url: string; init: RequestInit | undefined }[] = [];

/**
 * Stubs `fetch` with `reply`.
 *
 * @param reply - What each request gets.
 */
function stub(reply: () => Response | Promise<Response>): void {
  seen = [];
  globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
    seen.push({ url: String(input), init });
    return Promise.resolve().then(reply);
  };
}

/**
 * The failure `p` rejects with.
 *
 * @param p - The call.
 * @returns Its message.
 */
async function failure(p: Promise<unknown>): Promise<string> {
  try {
    await p;
  } catch (err) {
    assert.ok(err instanceof CheckerFailure, String(err));
    return err.message;
  }
  assert.fail("expected a failure");
}

test("each checker asks its service the documented way", async () => {
  stub(() => new Response("{}"));
  const checkers = new HttpCheckers();
  assert.equal(await checkers.spamcheck("Subject: x\r\n\r\nhi"), "{}");
  assert.equal(seen[0]!.url, "https://spamcheck.postmarkapp.com/filter");
  assert.equal(seen[0]!.init?.method, "POST");
  assert.deepEqual(JSON.parse(String(seen[0]!.init?.body)), {
    email: "Subject: x\r\n\r\nhi",
    options: "long",
  });
  assert.ok(seen[0]!.init?.signal instanceof AbortSignal);
  await checkers.txt("_dmarc.example.com");
  assert.equal(
    seen[1]!.url,
    "https://cloudflare-dns.com/dns-query?name=_dmarc.example.com&type=TXT",
  );
  await checkers.mailTester("acct-tok/..");
  assert.equal(seen[2]!.url, "https://www.mail-tester.com/acct-tok%2F..?format=json");
  const started = Date.now();
  await checkers.pause(5);
  assert.ok(Date.now() - started >= 4);
});

test("failures say which host and why", async () => {
  stub(() => Promise.reject(new TypeError("fetch failed")));
  assert.match(
    await failure(readCapped("https://x", {}, "x.example")),
    /^x\.example could not be reached/,
  );
  stub(() => new Response("no", { status: 503 }));
  assert.equal(
    await failure(readCapped("https://x", {}, "x.example")),
    "x.example answered HTTP 503",
  );
  stub(
    () =>
      new Response("refused", {
        status: 403,
        headers: { "x-bookclerk-error": "network_not_granted" },
      }),
  );
  assert.match(await failure(readCapped("https://x", {}, "x.example")), /not approved/);
  stub(() => new Response(new Uint8Array([0xff, 0xfe])));
  assert.match(await failure(readCapped("https://x", {}, "x.example")), /not text/);
  stub(() => new Response(new Uint8Array(MAX_ANSWER_BYTES + 1)));
  assert.match(await failure(readCapped("https://x", {}, "x.example")), /too long/);
  stub(
    () =>
      new Response(
        new ReadableStream({
          pull: (c) => c.error(new Error("reset")),
        }),
      ),
  );
  assert.match(await failure(readCapped("https://x", {}, "x.example")), /could not be reached/);
  stub(() => new Response(null, { status: 204 }));
  assert.equal(await readCapped("https://x", {}, "x.example"), "");
});
