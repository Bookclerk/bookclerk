// A small world for the tests: an empty routing database, a stand-in for
// Discord that signs interactions and records calls, and a stand-in for a
// library on the other end of the real WebSocket.

import assert from "node:assert/strict";
import { env as bindings } from "cloudflare:test";
import { vi } from "vitest";

import type { Env, RateLimiter } from "../env.ts";
import { PROTOCOL, type Question } from "../frames.ts";
import { encodeBase64Url, sha256 } from "../library-key.ts";
import type { Message } from "../render-parts.ts";
import { Routing } from "../routing.ts";
import { handle } from "../worker.ts";

/** The bot's origin in tests. */
export const ORIGIN = "https://discord.bookclerk.example";

/** Discord ids used by the tests. */
export const ID = {
  application: "123456789012345678",
  user: "200000000000000001",
  other: "200000000000000002",
  guild: "300000000000000001",
  channel: "400000000000000001",
} as const;

/** A limiter that never refuses. */
export const OPEN: RateLimiter = { limit: async () => ({ success: true }) };

/** A limiter that always refuses. */
export const SHUT: RateLimiter = { limit: async () => ({ success: false }) };

/** The Discord application's key pair. */
const KEYS = (await crypto.subtle.generateKey("Ed25519", true, [
  "sign",
  "verify",
])) as CryptoKeyPair;

/** Its public key, as Discord shows it. */
export const PUBLIC_KEY: string = [
  ...new Uint8Array((await crypto.subtle.exportKey("raw", KEYS.publicKey)) as ArrayBuffer),
]
  .map((byte) => byte.toString(16).padStart(2, "0"))
  .join("");

/**
 * The bindings, with limits that never refuse and no catalog: that is another
 * Worker, which does not run here. Tests that ask it bring their own.
 *
 * @param extra - Bindings to replace.
 * @returns The bindings.
 */
export function testEnv(extra: Partial<Env> = {}): Env {
  const { CATALOG: _catalog, ...own } = bindings;
  return {
    ...own,
    DISCORD_BOT_KEY: PUBLIC_KEY,
    LIMIT_LIBRARY: OPEN,
    LIMIT_REGISTER: OPEN,
    LIMIT_CODES: OPEN,
    LIMIT_COMMANDS: OPEN,
    LIMIT_SUGGEST: OPEN,
    LIMIT_THEMES: OPEN,
    LIMIT_CLUB: OPEN,
    LIMIT_TASTES: OPEN,
    ...extra,
  };
}

/**
 * Empties the routing database, making its tables the first time.
 *
 * @param now - The clock of the returned store.
 * @returns A store over it.
 */
export async function emptyRouting(now?: () => number): Promise<Routing> {
  const { ROUTING, ROUTING_SCHEMA } = bindings;
  const made = await ROUTING.prepare(
    "SELECT name FROM sqlite_master WHERE name = 'libraries'",
  ).first();
  if (made === null) {
    const statements = ROUTING_SCHEMA.replaceAll(/^\s*--.*$/gm, "")
      .split(";")
      .map((text) => text.trim())
      .filter((text) => text !== "");
    await ROUTING.batch(statements.map((text) => ROUTING.prepare(text)));
  }
  // Links, pairings and codes go with their library.
  await ROUTING.prepare("DELETE FROM libraries").run();
  await ROUTING.prepare("DELETE FROM clubs").run();
  await ROUTING.prepare("DELETE FROM catalog_calls").run();
  return new Routing(ROUTING, now);
}

/**
 * Sends a request to the Worker and waits for the work it left running.
 *
 * @param path - Path.
 * @param init - Request options.
 * @param env - Bindings.
 * @returns The response.
 */
export async function call(
  path: string,
  init: RequestInit = {},
  env: Env = testEnv(),
): Promise<Response> {
  const left: Promise<unknown>[] = [];
  const response = await handle(new Request(ORIGIN + path, init), env, {
    waitUntil: (work) => void left.push(work),
  });
  await Promise.all(left);
  return response;
}

/**
 * Signs a body as Discord does.
 *
 * @param body - The body.
 * @param timestamp - Unix seconds.
 * @returns The signature headers.
 */
export async function sign(
  body: string,
  timestamp = String(Math.floor(Date.now() / 1000)),
): Promise<Record<string, string>> {
  const signed = await crypto.subtle.sign(
    "Ed25519",
    KEYS.privateKey,
    new TextEncoder().encode(timestamp + body),
  );
  return {
    "X-Signature-Ed25519": [...new Uint8Array(signed)]
      .map((byte) => byte.toString(16).padStart(2, "0"))
      .join(""),
    "X-Signature-Timestamp": timestamp,
  };
}

/** Where and by whom an interaction is sent. */
export interface From {
  /** Discord user id. */
  readonly user?: string;
  /** Permission bits; present means it is sent in the test server. */
  readonly permissions?: string;
  /** Permission bits of the bot there; all it needs by default. */
  readonly bot?: string;
  /** Server id; the test server by default. */
  readonly guild?: string;
  /** Whether only this person added the bot, and not the server. */
  readonly personal?: boolean;
  /** Whether it is sent in a direct message with the bot. */
  readonly direct?: boolean;
  /** Original application response echoed in a signed button interaction. */
  readonly message?: unknown;
}

/** The first answer to an interaction, as the tests read it. */
export interface Answered {
  /** Response type. */
  readonly type: number;
  /** The message. */
  readonly data?: {
    /** Text. */
    readonly content?: string;
    /** Flag bits. */
    readonly flags: number;
    /** Button rows. */
    readonly components?: {
      components: { custom_id: string; options?: { label: string; value: string }[] }[];
    }[];
    /** A poll. */
    readonly poll?: {
      answers: { poll_media: { text: string } }[];
      duration: number;
    };
    /** Suggestions. */
    readonly choices?: { name: string; value: string }[];
  };
}

/**
 * Sends a signed interaction.
 *
 * @param type - 2 for a command, 3 for a button, 4 for typing, 5 for submitting a form.
 * @param data - Its data.
 * @param from - Who sends it.
 * @param env - Bindings.
 * @returns The first answer.
 */
export async function interact(
  type: 2 | 3 | 4 | 5,
  data: Record<string, unknown>,
  from: From = {},
  env: Env = testEnv(),
): Promise<Answered> {
  const guild = from.guild ?? ID.guild;
  const user = { id: from.user ?? ID.user, username: "reader", global_name: "A Reader" };
  const body = JSON.stringify({
    type,
    application_id: ID.application,
    token: "interaction-token",
    data,
    ...(from.message ? { message: from.message } : {}),
    ...(from.permissions === undefined
      ? // Else a direct message with somebody else.
        { user, context: from.direct === true ? 1 : 2 }
      : {
          guild_id: guild,
          channel_id: ID.channel,
          member: { user, permissions: from.permissions },
          // View Channel, Send Messages, Embed Links, Create Polls.
          app_permissions: from.bot ?? "562949953440768",
          authorizing_integration_owners: from.personal === true ? { 1: user.id } : { 0: guild },
        }),
  });
  const response = await call(
    "/v1/interactions",
    { method: "POST", body, headers: await sign(body) },
    env,
  );
  assert.equal(response.status, 200);
  return (await response.json()) as Answered;
}

/**
 * Types a command.
 *
 * @param name - Command name.
 * @param options - Its options.
 * @param from - Who types it.
 * @param env - Bindings.
 * @returns The first answer.
 */
export function type(
  name: string,
  options: Record<string, string | boolean> = {},
  from: From = {},
  env: Env = testEnv(),
): Promise<Answered> {
  const list = Object.entries(options).map(([key, value]) => ({
    type: typeof value === "boolean" ? 5 : 3,
    name: key,
    value,
  }));
  return interact(2, { name, options: list }, from, env);
}

/** A call the bot made to Discord. */
export interface DiscordCall {
  /** Method and path. */
  readonly line: string;
  /** The Authorization header, or null. */
  readonly authorization: string | null;
  /** The JSON body. */
  readonly body: Record<string, unknown> & { content: string };
}

/** Extract destinations from real link buttons on a single recorded Discord message. */
export function buttonUrls(call: DiscordCall | undefined): string[] {
  const rows = call?.body["components"] as Message["components"] | undefined;
  return (rows ?? []).flatMap((row) =>
    row.components.flatMap((button) =>
      button.type === 2 && button.style === 5 ? [button.url] : [],
    ),
  );
}

/**
 * Replaces the network with a stand-in for Discord until the test ends.
 *
 * @param answer - What it answers each call with.
 * @returns The calls it gets.
 */
export function fakeDiscord(
  answer: (line: string) => Response | Promise<Response> = () => new Response("{}"),
): DiscordCall[] {
  const calls: DiscordCall[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit): Promise<Response> => {
    const line = `${String(init.method)} ${url.replace("https://discord.com/api/v10", "")}`;
    calls.push({
      line,
      authorization: new Headers(init.headers).get("Authorization"),
      body: JSON.parse(
        String(init.body instanceof FormData ? init.body.get("payload_json") : (init.body ?? "{}")),
      ) as DiscordCall["body"],
    });
    return answer(line);
  });
  return calls;
}

/** A library on the other end of a socket. */
export class FakeLibrary {
  /** Its id. */
  readonly id: string;
  /** Its `Authorization` header. */
  readonly authorization: string;
  /** Messages received and not yet taken. */
  readonly #inbox: Record<string, unknown>[] = [];
  /** Its open socket. */
  #socket: WebSocket | undefined;
  /** The close the Worker sent, if any. */
  closed: { code: number; reason: string } | undefined;

  /**
   * Holds a registered library.
   *
   * @param id - Library id.
   * @param secret - Its secret.
   */
  constructor(id: string, secret: string) {
    this.id = id;
    this.authorization = `Bearer ${id}.${secret}`;
  }

  /**
   * Registers a library.
   *
   * @param name - Its name.
   * @returns The library, not connected yet.
   */
  static async register(name = "Maple Street"): Promise<FakeLibrary> {
    const secret = encodeBase64Url(crypto.getRandomValues(new Uint8Array(32)));
    const response = await call("/v1/libraries", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name, secretHash: await sha256(secret) }),
    });
    assert.equal(response.status, 201);
    const { id } = (await response.json()) as { id: string };
    return new FakeLibrary(id, secret);
  }

  /**
   * Opens the socket.
   *
   * @returns This library.
   */
  async connect(): Promise<this> {
    const response = await call("/v1/connect", {
      headers: {
        Upgrade: "websocket",
        "Sec-WebSocket-Protocol": PROTOCOL,
        Authorization: this.authorization,
      },
    });
    assert.equal(response.status, 101);
    assert.equal(response.headers.get("Sec-WebSocket-Protocol"), PROTOCOL);
    const socket = response.webSocket;
    assert.ok(socket);
    socket.accept();
    socket.addEventListener("message", (event) => {
      this.#inbox.push(JSON.parse(String(event.data)) as Record<string, unknown>);
    });
    socket.addEventListener("close", (event) => {
      this.closed = { code: event.code, reason: event.reason };
    });
    this.#socket = socket;
    return this;
  }

  /**
   * Sends a message.
   *
   * @param frame - An object sent as JSON, or raw text or bytes.
   */
  send(frame: Record<string, unknown> | string | ArrayBuffer): void {
    assert.ok(this.#socket);
    this.#socket.send(
      typeof frame === "string" || frame instanceof ArrayBuffer ? frame : JSON.stringify(frame),
    );
  }

  /** Closes the socket. */
  close(): void {
    this.#socket?.close(1000, "bye");
  }

  /**
   * Waits for the next message.
   *
   * @returns The message.
   */
  async next(): Promise<Record<string, unknown>> {
    return vi.waitFor(() => {
      const frame = this.#inbox.shift();
      if (frame === undefined) throw new Error("no message from the Worker");
      return frame;
    });
  }

  /**
   * Sends a request and waits for how it ended.
   *
   * @param frame - The request.
   * @returns The reply.
   */
  request(frame: Record<string, unknown> | string): Promise<Record<string, unknown>> {
    this.send(frame);
    return this.next();
  }

  /**
   * Waits for a question and answers it.
   *
   * @param answer - The answer.
   * @returns The question, and who asked.
   */
  async answer(answer: Record<string, unknown>): Promise<{ user: string; question: Question }> {
    const ask = await this.next();
    assert.equal(ask["type"], "ask");
    this.send({ type: "answer", nonce: ask["nonce"], answer });
    return ask as unknown as { user: string; question: Question };
  }
}

/**
 * Pairs a server with a library that agreed.
 *
 * @param routing - The routing database.
 * @param guild - Server id.
 * @param library - Library id.
 * @param channel - Channel id.
 * @returns Whether it is paired with it now.
 */
export async function pair(
  routing: Routing,
  guild: string,
  library: string,
  channel: string,
): Promise<boolean> {
  const request = await routing.requestPair(guild, library, channel);
  return request !== undefined && (await routing.pair(guild, library, request)) === "done";
}

/**
 * Links a person to a library that agreed.
 *
 * @param routing - The routing database.
 * @param user - Discord user id.
 * @param library - Library id.
 */
export async function link(routing: Routing, user: string, library: string): Promise<void> {
  await routing.reserveLink(user, library);
  await routing.link(user, library, await routing.requestLink(user, library));
}

/**
 * Registers a code for a library and types it in Discord, up to the
 * confirmation.
 *
 * @param library - A connected library.
 * @param command - `link` or `pair`.
 * @param from - Who types it.
 * @param code - The code.
 * @returns The confirm button's id.
 */
export async function typeCode(
  library: FakeLibrary,
  command: "link" | "pair",
  from: From = {},
  code = "ABCD2345",
): Promise<string> {
  const kind = command === "link" ? "patron" : "server";
  const done = await library.request({ type: "code", id: "c", kind, hash: await sha256(code) });
  assert.deepEqual(done, { type: "done", id: "c" });
  const shown = await type(command, { code }, from);
  return shown.data?.components?.[0]?.components[0]?.custom_id ?? "";
}
