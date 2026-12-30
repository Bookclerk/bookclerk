/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module and the
 * renderer replaced by stand-ins (the real SDK module imports
 * `cloudflare:workers`, which only exists inside workerd; the renderer is
 * TSX, which Node's type stripping does not read).
 */

import assert from "node:assert/strict";
import { mock, test } from "node:test";

import { createTestConnect } from "@bookclerk/plugin-sdk/testkit";
import type { NotificationMessage } from "@bookclerk/plugin-sdk/workerd";
import { accepting, seen } from "./server.ts";
import { NO_THEME } from "./themes.ts";

/** Stand-in for the SDK's `PluginError`. */
class PluginError extends Error {
  /** Wire code. */
  readonly code: string;

  /**
   * Creates an error.
   *
   * @param code - Wire code.
   * @param message - Message.
   */
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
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

/** What the server saw. */
const s = seen();
mock.module("@bookclerk/plugin-sdk/workerd", {
  namedExports: {
    BookclerkEntrypoint: Entrypoint,
    NotifierEntrypoint: Entrypoint,
    PluginError,
    connect: createTestConnect({ serve: (conn) => accepting(conn, {}, s) }),
  },
});
mock.module("@bookclerk/email/render", {
  namedExports: { renderBranded: async () => "<!doctype html><html><body>branded</body></html>" },
});
const { Notifier, default: Plugin } = await import("../src/index.ts");

/**
 * A notifier with these settings and an approved server.
 *
 * @param config - `CONFIG`.
 * @param state - The server's grant state.
 * @returns The entrypoint.
 */
function notifier(config: Record<string, unknown>, state = "approved") {
  return new Notifier(
    {} as never,
    {
      CONFIG: config,
      SECRETS: {},
      NETWORK: {
        outbound: true,
        domains: [],
        tcp: [],
        settings: [{ key: "server", network: "tcp", destination: "relay.internal:25", state }],
      },
    } as never,
  );
}

/** Settings for an open relay. */
const OPEN = { security: "none", from_address: "clerk@example.com", to: "ops@example.com" };

/** A rendered message. */
const MESSAGE: NotificationMessage = {
  notificationId: "n-1",
  notificationType: "test",
  severity: "info",
  title: "Test",
  text: "Hello",
  fields: [],
  alertAction: "none",
  sensitive: false,
};

test("describe names the plugin", async () => {
  assert.deepEqual(await new Plugin({} as never, {} as never).describe(), {
    displayName: "Email (SMTP)",
  });
});

test("a send goes through the SDK's connect", async () => {
  assert.deepEqual(
    await notifier(OPEN).send({
      message: MESSAGE,
      destination: { kind: "channel", destinationId: "c1", addressJson: "" },
      theme: NO_THEME,
      recipients: [],
    }),
    { messageId: "n-1.c1@example.com", state: "accepted" },
  );
  assert.ok(s.commands.includes("RCPT TO:<ops@example.com>"));
  assert.ok(s.data.join("").includes("branded"));
});

test("health, validation and settings failures come back as plugin errors", async () => {
  assert.deepEqual(await notifier(OPEN).health(), { ok: true, detail: "" });
  assert.deepEqual(
    await notifier(OPEN).validateDestination({ addressJson: '{"email":"a@b.example"}' }),
    {
      addressJson: '{"email":"a@b.example"}',
      label: "a@b.example",
    },
  );
  await assert.rejects(
    notifier(OPEN).validateDestination({ addressJson: "{}" }),
    (err: unknown) => err instanceof PluginError && err.code === "invalid_params",
  );
  const pending = notifier(OPEN, "pending");
  assert.equal((await pending.health()).ok, false);
  await assert.rejects(
    pending.send({
      message: MESSAGE,
      destination: { kind: "channel", destinationId: "c1", addressJson: "" },
      theme: NO_THEME,
      recipients: [],
    }),
    (err: unknown) => err instanceof PluginError && err.code === "network_not_granted",
  );
  await assert.rejects(
    pending.checkDeliverability({ message: MESSAGE, theme: NO_THEME }),
    (err: unknown) => err instanceof PluginError && err.code === "network_not_granted",
  );
});

test("a bug is not dressed up as a plugin error", async () => {
  const broken = new Notifier(
    {} as never,
    { CONFIG: OPEN, SECRETS: {}, NETWORK: { settings: null } } as never,
  );
  await assert.rejects(broken.health(), TypeError);
});
