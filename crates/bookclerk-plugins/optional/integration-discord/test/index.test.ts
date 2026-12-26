/**
 * Unit tests for the entrypoint glue, with the SDK's isolate module replaced
 * by stand-ins (the real one imports `cloudflare:workers`, which only exists
 * inside workerd).
 */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mock, test, type TestContext } from "node:test";
import { BOT_HOST } from "../src/connection.ts";
import { STATE_BINDING } from "../src/store.ts";
import { book, HASH, ID, NOW, world, type World } from "./support.ts";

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
  namedExports: { BookclerkEntrypoint: Entrypoint, RemoteLibraryEntrypoint: Entrypoint },
});
const { codeDelay, default: Plugin, RemoteLibrary } = await import("../src/index.ts");

/**
 * A world, its bindings as the isolate gets them, and the clock and the
 * network the entrypoints use.
 *
 * @param t - The test, at whose end everything is put back.
 * @returns The world and its `env`.
 */
async function isolate(t: TestContext): Promise<{ w: World; env: never }> {
  const w = await world();
  t.after(() => w.close());
  t.mock.method(Date, "now", () => NOW);
  const real = globalThis.fetch;
  t.mock.method(globalThis, "fetch", ((url: string, init: RequestInit) =>
    // The test database is reached by `fetch` too.
    String(url).includes(BOT_HOST) ? w.ctx.fetch(url, init) : real(url, init)) as typeof fetch);
  const env = {
    CONFIG: { library_name: "Maple Street", post_new_books: true },
    DISCORD_STATE: w.ctx.db,
    SOCKETS: w.ctx.sockets,
    PATRONS: w.ctx.patrons,
    LIBRARY: w.ctx.library,
    DISCOVER: w.ctx.discover,
  };
  return { w, env: env as never };
}

/**
 * A delivered message that records what was done with it.
 *
 * @param body - Its JSON.
 * @param outcomes - Where that is recorded.
 * @returns The message.
 */
function message(body: unknown, outcomes: unknown[]): unknown {
  return {
    attempts: 1,
    json: () => body,
    ack: () => outcomes.push("ack"),
    retry: (options: unknown) => outcomes.push(options),
  };
}

test("describes itself and its database", async (t) => {
  const { env } = await isolate(t);
  const plugin = new Plugin({} as never, env);
  assert.deepEqual(await plugin.describe(), { displayName: "Discord" });
  assert.ok(plugin.databaseMigrations(STATE_BINDING).length > 0);
});

test("starts, says whether it is connected, and connects again after a close", async (t) => {
  const { w, env } = await isolate(t);
  const remote = new RemoteLibrary({} as never, env);
  assert.equal((await remote.health()).ok, false);
  await remote.start();
  assert.equal((await remote.health()).ok, true);
  assert.equal(w.opened.length, 1);
  w.sockets.length = 0;
  await new Plugin({} as never, env).webSocketClose({} as never, 1006);
  assert.equal(w.opened.length, 2);
});

test("an acquired book is posted by the next round", async (t) => {
  const { w, env } = await isolate(t);
  const plugin = new Plugin({} as never, env);
  const outcomes: unknown[] = [];
  w.books.set("e1", book(1));
  await w.store.addServer(ID.guild);
  await plugin.event({ messages: [message({ editionId: "e1" }, outcomes)] } as never);
  assert.deepEqual(outcomes, ["ack"]);
  await plugin.scheduled();
  assert.equal(w.sockets[0]?.sent.at(-1)?.type, "added");
});

test("a code that does not reach the bot is delivered again soon", async (t) => {
  const { w, env } = await isolate(t);
  const plugin = new Plugin({} as never, env);
  const outcomes: unknown[] = [];
  const made = { kind: "patron", codeHash: HASH, expiresAtUnixMs: NOW + 60_000 };
  w.refusals.push(new Error("the server refused the socket with HTTP 503"));
  await plugin.queue({ messages: [message(made, outcomes)] } as never);
  await plugin.queue({ messages: [message(made, outcomes)] } as never);
  assert.deepEqual(outcomes, [{ delaySeconds: 5, reason: "the bot was not reached" }, "ack"]);
  assert.equal(w.sockets[0]?.sent.at(-1)?.type, "code");
  // The retries `plugin.toml` allows last as long as a code does.
  const manifest = readFileSync(new URL("../plugin.toml", import.meta.url), "utf8");
  const retries = Number(/^max_retries = (\d+)$/m.exec(manifest)?.[1]);
  const delays = Array.from({ length: retries }, (_, at) => codeDelay(at + 1));
  assert.deepEqual(delays.slice(0, 6), [5, 10, 20, 40, 60, 60]);
  assert.ok(delays.reduce((sum, delay) => sum + delay, 0) >= 600);
});

test("a message from the bot is answered on its socket", async (t) => {
  const { w, env } = await isolate(t);
  await new RemoteLibrary({} as never, env).start();
  const [socket] = w.sockets;
  assert.ok(socket);
  const ask = { type: "ask", nonce: "n1", user: ID.user, question: { kind: "recommend" } };
  await new Plugin({} as never, env).webSocketMessage(socket as never, JSON.stringify(ask));
  assert.deepEqual(socket.sent.at(-1), {
    type: "answer",
    nonce: "n1",
    answer: { kind: "refused", reason: "not_linked" },
  });
});
