/**
 * What each trigger of the plugin does, apart from the SDK, so that the unit
 * tests drive the code the isolate runs. Only types come from the SDK.
 */

import type {
  DatabaseBinding,
  DiscoverBinding,
  HealthOk,
  HostWebSocket,
  LibraryBinding,
  PatronsBinding,
  SocketMessageData,
  SocketsBinding,
  WishlistActivity,
} from "@bookclerk/plugin-sdk/workerd";
import { answer } from "./answers.ts";
import { connected, type Fetch } from "./connection.ts";
import { isCodeHash, parseFrame, write } from "./frames.ts";
import { gather, send, settle, tidy } from "./posts.ts";
import type { Settings } from "./settings.ts";
import { Store } from "./store.ts";

/** The bindings and settings one call works with. */
export interface Context {
  /** The settings. */
  readonly settings: Settings;
  /** Sends requests. */
  readonly fetch: Fetch;
  /** The `DISCORD_STATE` database. */
  readonly db: DatabaseBinding;
  /** The `SOCKETS` binding. */
  readonly sockets: SocketsBinding;
  /** The `PATRONS` binding, when allowed. */
  readonly patrons: PatronsBinding | undefined;
  /** The `LIBRARY` binding, when allowed. */
  readonly library: LibraryBinding | undefined;
  /** The `DISCOVER` binding, when allowed. */
  readonly discover: DiscoverBinding | undefined;
  /** The optional wishlist write binding for a reader's explicit request. */
  readonly addWish?: WishlistActivity["add"] | undefined;
  /** The clock, Unix milliseconds. */
  readonly now: () => number;
}

/** What the isolate keeps between calls. */
export interface GuestState {
  /** The socket being opened, so that two calls at once open one. */
  opening: Promise<HostWebSocket> | undefined;
}

/**
 * The connection to the bot, opened if there is none.
 *
 * @param state - The isolate's state.
 * @param ctx - The bindings.
 * @returns The socket.
 * @throws When the bot cannot be reached or refuses.
 */
function connection(state: GuestState, ctx: Context): Promise<HostWebSocket> {
  const { fetch, sockets, settings } = ctx;
  state.opening ??= connected({
    fetch,
    sockets,
    store: new Store(ctx.db),
    name: settings.libraryName,
  }).finally(() => {
    state.opening = undefined;
  });
  return state.opening;
}

/**
 * {@link connection}, logging a failure: the next round tries again.
 *
 * @param state - The isolate's state.
 * @param ctx - The bindings.
 * @returns The socket, or `undefined`.
 */
async function tryConnection(state: GuestState, ctx: Context): Promise<HostWebSocket | undefined> {
  try {
    return await connection(state, ctx);
  } catch (error) {
    const why = error instanceof Error ? error.message : String(error);
    console.warn(`could not connect to the Discord bot; trying again later: ${why}`);
    return undefined;
  }
}

/**
 * `RemoteLibrary.health`: whether the bot can reach the library.
 *
 * @param ctx - The bindings.
 * @returns Not ok while there is no connection.
 */
export async function health(ctx: Context): Promise<HealthOk> {
  const open = (await ctx.sockets.getWebSockets()).length > 0;
  return open
    ? { ok: true, detail: "connected to the bot" }
    : { ok: false, detail: "not connected to the bot; it tries again every 15 minutes" };
}

/**
 * `RemoteLibrary.start`: connects, and tells the bot the library's name,
 * which may have changed.
 *
 * @param state - The isolate's state.
 * @param ctx - The bindings.
 */
export async function start(state: GuestState, ctx: Context): Promise<void> {
  const socket = await tryConnection(state, ctx);
  await socket?.send(write({ type: "hello", name: ctx.settings.libraryName }));
}

/** The close code with which the bot turns a connection away. */
const TURNED_AWAY = 1008;

/**
 * A socket closed: opens another at once, so that a restart of the bot goes
 * unnoticed. One the bot turned away, such as with too many computers
 * connected, waits for the next round, or they would push each other out
 * without end.
 *
 * @param state - The isolate's state.
 * @param ctx - The bindings.
 * @param code - The close code.
 */
export async function onClose(state: GuestState, ctx: Context, code: number): Promise<void> {
  if (code !== TURNED_AWAY) await tryConnection(state, ctx);
}

/**
 * A book was acquired: notes it for the next round of posts.
 *
 * @param ctx - The bindings.
 * @param payload - The event's payload.
 */
export async function onAcquired(ctx: Context, payload: unknown): Promise<void> {
  if (!ctx.settings.postNewBooks) return;
  const edition: unknown = (payload as { editionId?: unknown } | null)?.editionId;
  if (typeof edition === "string" && edition !== "")
    await new Store(ctx.db).addFresh(edition, ctx.now());
}

/**
 * The round every quarter of an hour: connects if needed, and posts new
 * books.
 *
 * @param state - The isolate's state.
 * @param ctx - The bindings.
 * @throws The host's error when new books cannot be read; the host fires
 *   again.
 */
export async function onSchedule(state: GuestState, ctx: Context): Promise<void> {
  const store = new Store(ctx.db);
  await tidy(store, ctx.now());
  try {
    if (ctx.settings.postNewBooks) await gather(store, ctx.library, ctx.now());
    else await store.clearFresh();
  } finally {
    // Also when the books can't be read, or Discord would lose the library.
    const socket = await tryConnection(state, ctx);
    if (socket !== undefined && ctx.settings.postNewBooks) await send(store, socket, ctx.now());
  }
}

/**
 * Someone made a link code: tells the bot its hash, so that it knows which
 * library the code is for.
 *
 * @param state - The isolate's state.
 * @param ctx - The bindings.
 * @param made - The message, a `LinkCodeMade`.
 * @throws When the bot cannot be reached; the host delivers it again.
 */
export async function onCode(state: GuestState, ctx: Context, made: unknown): Promise<void> {
  const { kind, codeHash, expiresAtUnixMs } = (made ?? {}) as Record<string, unknown>;
  if (kind !== "patron" && kind !== "library") return;
  if (!isCodeHash(codeHash) || typeof expiresAtUnixMs !== "number") return;
  if (expiresAtUnixMs <= ctx.now()) return;
  const socket = await connection(state, ctx);
  await socket.send(
    write({
      type: "code",
      id: `c${codeHash.slice(0, 31)}`,
      kind: kind === "patron" ? "patron" : "server",
      hash: codeHash,
    }),
  );
}

/**
 * Takes back a link or a connection the bot never made.
 *
 * @param ctx - The bindings.
 * @param nonce - The question that was answered too late.
 */
async function takeBack(ctx: Context, nonce: string): Promise<void> {
  const store = new Store(ctx.db);
  const agreed = await store.takeAgreed(nonce);
  if (agreed?.kind === "link") await ctx.patrons?.unlink(agreed.who);
  if (agreed?.kind === "pair") await store.dropServer(agreed.who);
}

/**
 * A message from the bot.
 *
 * @param ctx - The bindings.
 * @param socket - The socket it came on.
 * @param data - The message.
 */
export async function onMessage(
  ctx: Context,
  socket: HostWebSocket,
  data: SocketMessageData,
): Promise<void> {
  const frame = typeof data === "string" ? parseFrame(data) : undefined;
  if (frame === undefined) return;
  const store = new Store(ctx.db);
  switch (frame.type) {
    case "ask": {
      const { patrons, library, discover, addWish } = ctx;
      const desk = { patrons, library, discover, addWish, store, now: ctx.now() };
      const { nonce, user, question } = frame;
      const reply = await answer(desk, nonce, user, question);
      try {
        await socket.send(write({ type: "answer", nonce, answer: reply }));
      } catch (error) {
        // The bot never heard of it, so it links nothing and says nothing.
        await takeBack(ctx, nonce);
        throw error;
      }
      return;
    }
    case "unlinked":
      await ctx.patrons?.unlink(frame.user);
      return;
    case "unpaired":
      await store.dropServer(frame.guild);
      return;
    case "done":
      await settle(store, frame.id, undefined);
      return;
    case "refused":
      await settle(store, frame.id, frame.reason);
      return;
    case "late":
      await takeBack(ctx, frame.nonce);
      return;
    case "unreadable":
      console.warn("the Discord bot could not read a message; the plugin may need an update");
      return;
  }
}
