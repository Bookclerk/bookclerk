/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module replaced
 * by stand-ins (the real one imports `cloudflare:workers`, which only exists
 * inside workerd).
 */

import assert from "node:assert/strict";
import { mock, test } from "node:test";

import type { NotificationMessage, NotifySendParams } from "@bookclerk/plugin-sdk/workerd";

/** Stand-in for the SDK's `PluginError`. */
class PluginError extends Error {
  /** Wire code. */
  readonly code: string;
  /** Detail object. */
  readonly details: Record<string, unknown> | undefined;

  /**
   * Creates an error.
   *
   * @param code - Wire code.
   * @param message - Message.
   * @param details - Detail object.
   */
  constructor(code: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.code = code;
    this.details = details;
  }
}

/** Stand-in for the SDK's entrypoint base classes. */
class Entrypoint {
  /** Bindings. */
  readonly env: unknown;

  /**
   * Keeps the bindings, as `WorkerEntrypoint` does.
   *
   * @param _ctx - Execution context (unused).
   * @param env - Bindings.
   */
  constructor(_ctx: unknown, env: unknown) {
    this.env = env;
  }
}

mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: { BookclerkEntrypoint: Entrypoint, NotifierEntrypoint: Entrypoint, PluginError },
});
const { Notifier, default: Plugin } = await import("../src/index.ts");

/** A link of the right shape that no webhook has. */
const LINK = "https://discord.com/api/webhooks/100000000000000001/not-a-real-webhook-token";

/** Requests the stubbed global `fetch` saw. */
const seen: { url: string; init: RequestInit | undefined }[] = [];
/** What the stubbed global `fetch` does next. */
let reply: () => Response | Promise<Response> = () => new Response(null, { status: 204 });
globalThis.fetch = (input: string | URL | Request, init?: RequestInit) => {
  seen.push({ url: String(input), init });
  return Promise.resolve().then(reply);
};

/**
 * A notifier with this link.
 *
 * @param link - The `webhook_url` secret.
 * @returns The entrypoint.
 */
function notifier(link: string | undefined = LINK) {
  return new Notifier(
    {} as never,
    {
      SECRETS: link === "" ? {} : { webhook_url: link },
    } as never,
  );
}

/** A rendered message. */
const MESSAGE: NotificationMessage = {
  notificationId: "n-7",
  notificationType: "test",
  severity: "info",
  title: "Test",
  text: "Hello",
  fields: [],
  alertAction: "none",
  sensitive: false,
};

/** A send without a look; a webhook has no use for one. */
const NO_THEME: NotifySendParams["theme"] = {
  revision: "",
  name: "",
  page: "",
  card: "",
  panel: "",
  text: "",
  mutedText: "",
  accent: "",
  line: "",
  buttonBackground: "",
  buttonText: "",
  headingFont: "",
  bodyFont: "",
  cornerRadiusPx: 0,
  logo: { png: new Uint8Array(), width: 0, height: 0, alt: "" },
};

/** Params for a channel send. */
const SEND: NotifySendParams = {
  message: MESSAGE,
  destination: { kind: "channel", destinationId: "d1", addressJson: "" },
  recipients: [],
  theme: NO_THEME,
};

/**
 * Asserts `promise` rejects with a `PluginError` of `code`.
 *
 * @param promise - The call.
 * @param code - Expected wire code.
 * @returns The error.
 */
async function rejectsWith(promise: Promise<unknown>, code: string): Promise<PluginError> {
  let caught: PluginError | undefined;
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof PluginError);
    assert.equal(err.code, code);
    caught = err;
    return true;
  });
  assert.ok(caught);
  return caught;
}

test("describe names the plugin", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Discord webhook",
  });
});

test("health checks the link without a request", async () => {
  seen.length = 0;
  assert.deepEqual(await notifier().health(), { ok: true, detail: "" });
  assert.equal((await notifier("").health()).ok, true);
  const wrong = await notifier("https://example.net/not-a-real-webhook-token").health();
  assert.equal(wrong.ok, false);
  assert.doesNotMatch(wrong.detail, /example|not-a-real/);
  assert.equal(seen.length, 0);
});

test("a send posts one message without following redirects", async () => {
  seen.length = 0;
  reply = () => Response.json({ id: "100000000000000009", channel_id: "200000000000000001" });
  assert.deepEqual(await notifier().send(SEND), {
    state: "delivered",
    providerId: "100000000000000009",
    place: "discord:channel:200000000000000001",
  });
  assert.equal(seen.length, 1);
  const [call] = seen;
  assert.equal(
    call?.url,
    "https://discord.com/api/v10/webhooks/100000000000000001/not-a-real-webhook-token?wait=true",
  );
  assert.equal(call?.init?.method, "POST");
  assert.equal(call?.init?.redirect, "manual");
  const body = JSON.parse(String(call?.init?.body)) as Record<string, unknown>;
  assert.deepEqual(body["allowed_mentions"], { parse: [] });
});

test("an answer that cannot be read still counts by its status", async () => {
  reply = () => new Response(null, { status: 204 });
  assert.deepEqual(await notifier().send(SEND), { state: "delivered" });
  reply = () => new Response(`{"id":"100000000000000009","x":"${"x".repeat(70_000)}"}`);
  assert.deepEqual(await notifier().send(SEND), { state: "delivered" });
  reply = () =>
    new Response(
      new ReadableStream({
        start(controller) {
          controller.error(new Error("cut off"));
        },
      }),
    );
  assert.deepEqual(await notifier().send(SEND), { state: "delivered" });
});

test("a personal send posts to the patron's own webhook", async () => {
  seen.length = 0;
  reply = () => new Response(null, { status: 204 });
  const own = LINK.replace("000001/", "000007/");
  const send = (addressJson: string) =>
    notifier("").send({
      message: MESSAGE,
      destination: { kind: "personal", destinationId: "p1", addressJson },
      recipients: [],
      theme: NO_THEME,
    });
  await send(JSON.stringify({ webhook_url: own }));
  assert.match(seen[0]?.url ?? "", /webhooks\/100000000000000007\//);
  await rejectsWith(send("{}"), "invalid_params");
  assert.equal(seen.length, 1);
});

test("validateDestination keeps the link and labels it without the token", async () => {
  seen.length = 0;
  const check = (addressJson: string) => notifier("").validateDestination({ addressJson });
  assert.deepEqual(await check(JSON.stringify({ webhook_url: ` ${LINK} ` })), {
    addressJson: JSON.stringify({ webhook_url: LINK }),
    label: "Discord webhook …0001",
  });
  const err = await rejectsWith(
    check(JSON.stringify({ webhook_url: `${LINK}/slack` })),
    "invalid_params",
  );
  assert.doesNotMatch(err.message, /not-a-real/);
  assert.equal(seen.length, 0);
});

test("failures carry their codes and Discord's wait, never the link", async () => {
  await rejectsWith(notifier("").send(SEND), "invalid_params");
  reply = () => Response.json({ retry_after: 7.2 }, { status: 429 });
  const limited = await rejectsWith(notifier().send(SEND), "rate_limited");
  assert.deepEqual(limited.details, { retryAfterMs: 7200 });
  reply = () => new Response(null, { status: 404 });
  const gone = await rejectsWith(notifier().send(SEND), "not_found");
  assert.equal(gone.details, undefined);
  reply = () => Promise.reject(new TypeError(`cannot reach ${LINK}`));
  const down = await rejectsWith(notifier().send(SEND), "unavailable");
  for (const err of [limited, gone, down]) assert.doesNotMatch(err.message, /not-a-real/);
});

test("other errors pass through unchanged", async () => {
  const broken = new Notifier(
    {} as never,
    {
      get SECRETS(): never {
        throw new RangeError("unexpected");
      },
    } as never,
  );
  await assert.rejects(broken.send(SEND), RangeError);
  assert.throws(() => broken.health(), RangeError);
});
