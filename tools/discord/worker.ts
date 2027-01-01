// Bookclerk Discord bot Worker (docs/adr/discord-bot.md).
//
// Discord posts commands here, and libraries hold a WebSocket open to here.
// The Worker decides nothing about a library: it checks who is speaking,
// passes questions to the right library and writes the messages.
//
// Routes:
//
// - POST /v1/interactions: Discord, signed (signature.ts).
// - POST /v1/libraries: a library registers (library-key.ts).
// - DELETE /v1/libraries: a library deletes itself and everything of its own.
// - GET /v1/connect: a library's WebSocket (frames.ts, library.ts).

import { inTime, kept, RESPONSE, type FirstAnswer } from "./answers.ts";
import { onButton, onCommand } from "./bot.ts";
import { onSuggest } from "./club.ts";
import { Clubs } from "./clubs.ts";
import { stillIn } from "./discord.ts";
import { allowed, type Env } from "./env.ts";
import { PROTOCOL } from "./frames.ts";
import { MAX_INTERACTION, parseInteraction } from "./interactions.ts";
import {
  MAX_REGISTRATION,
  newLibraryId,
  parseCredential,
  parseRegistration,
  secretMatches,
} from "./library-key.ts";
import { LibrarySocket } from "./library.ts";
import { EPHEMERAL, message, TEXT } from "./render.ts";
import { Routing } from "./routing.ts";
import { isFromDiscord } from "./signature.ts";

export { LibrarySocket };

/** Path Discord posts interactions to. */
export const INTERACTIONS_PATH = "/v1/interactions";

/** Path of library registration and deletion. */
export const LIBRARIES_PATH = "/v1/libraries";

/** Path of a library's WebSocket. */
export const CONNECT_PATH = "/v1/connect";

/** Most abandoned libraries deleted by one daily run. */
export const MAX_PURGE = 200;

/** Most servers whose membership one daily run checks. */
export const MAX_SERVER_CHECKS = 500;

/** After how many checks in a row without an answer the run stops. */
const MAX_FAILURES = 3;

/** All autocomplete reads together, leaving time for Discord's reply, in ms. */
const SUGGEST_MS = 1800;

/** Headers on every answer. */
const SECURITY_HEADERS: Readonly<Record<string, string>> = {
  "Content-Security-Policy": "default-src 'none'; frame-ancestors 'none'; base-uri 'none'",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "no-referrer",
  "Cache-Control": "no-store",
  "Cross-Origin-Resource-Policy": "same-origin",
};

/**
 * Builds a response with the security headers.
 *
 * @param body - Body text, or null.
 * @param status - Status code.
 * @param headers - Extra headers.
 * @returns The response.
 */
function respond(
  body: string | null,
  status: number,
  headers: Record<string, string> = {},
): Response {
  return new Response(body, { status, headers: { ...SECURITY_HEADERS, ...headers } });
}

/**
 * A JSON response.
 *
 * @param value - The body.
 * @param status - Status code.
 * @param headers - Extra headers.
 * @returns The response.
 */
function json(value: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return respond(JSON.stringify(value), status, { "Content-Type": "application/json", ...headers });
}

/** The answer to a request over its rate limit. */
function tooMany(): Response {
  return json({ error: "too_many_requests" }, 429, { "Retry-After": "60" });
}

/**
 * Reads a request body, stopping once it passes a cap.
 *
 * @param request - The request.
 * @param cap - Most bytes read.
 * @returns The bytes, or undefined when there are more than cap.
 */
async function readCapped(request: Request, cap: number): Promise<Uint8Array | undefined> {
  if (request.body === null) return new Uint8Array();
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > cap) {
      await reader.cancel();
      return undefined;
    }
    chunks.push(value);
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return bytes;
}

/**
 * POST /v1/interactions: a command or a button from Discord.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param database - The routing database.
 * @param ctx - Keeps work going after the answer.
 * @returns The first answer, or 401 for anything Discord did not sign.
 */
async function interact(
  request: Request,
  env: Env,
  database: D1Database,
  ctx: Pick<ExecutionContext, "waitUntil">,
): Promise<Response> {
  const { DISCORD_BOT_KEY: key, DISCORD_BOT_ID: application } = env;
  if (key === undefined || key === "" || application === undefined || application === "")
    return json({ error: "not_configured" }, 503);
  const body = await readCapped(request, MAX_INTERACTION);
  if (body === undefined) return json({ error: "too_long" }, 413);
  const headers = {
    signature: request.headers.get("X-Signature-Ed25519"),
    timestamp: request.headers.get("X-Signature-Timestamp"),
  };
  if (!(await isFromDiscord(key, headers, body, Date.now())))
    return json({ error: "signature" }, 401);
  const interaction = parseInteraction(new TextDecoder().decode(body));
  if (interaction?.kind === "ping") return json({ type: 1 });
  if (interaction === undefined || interaction.origin.application !== application)
    return json({ type: 4, data: message(TEXT.unknown, EPHEMERAL) } satisfies FirstAnswer);
  const routing = new Routing(database);
  const later = (work: Promise<unknown>): void => {
    ctx.waitUntil(work);
  };
  const context = { env, routing, clubs: new Clubs(database), later };
  const { direct } = interaction.origin;
  switch (interaction.kind) {
    case "command":
      return json(kept(direct, await onCommand(context, interaction.origin, interaction.command)));
    case "button":
      return json(kept(direct, await onButton(context, interaction.origin, interaction.button)));
    case "suggest":
      // Discord can't defer autocomplete. A stalled limit or database read
      // has the same outcome as an unavailable catalog.
      return json(
        await inTime(onSuggest(context, interaction.origin, interaction.suggest), SUGGEST_MS).catch(
          () => ({ type: RESPONSE.suggestions, data: { choices: [] } }),
        ),
      );
  }
}

/**
 * POST /v1/libraries: registers a library.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param routing - The routing database.
 * @returns 201 with the library's id, or a refusal.
 */
async function register(request: Request, env: Env, routing: Routing): Promise<Response> {
  if (!(await allowed(env.LIMIT_REGISTER, "all"))) return tooMany();
  if ((request.headers.get("Content-Type") ?? "").split(";")[0]?.trim() !== "application/json")
    return json({ error: "content_type" }, 415);
  const body = await readCapped(request, MAX_REGISTRATION);
  if (body === undefined) return json({ error: "too_long" }, 413);
  const parsed = parseRegistration(new TextDecoder().decode(body));
  if (!parsed.ok) return json({ error: parsed.reason }, 400);
  const id = newLibraryId();
  await routing.addLibrary(id, parsed.value);
  return json({ id }, 201);
}

/**
 * Signs a library in.
 *
 * @param request - The request, with its `Authorization` header.
 * @param routing - The routing database.
 * @returns The library id, or undefined.
 */
async function signIn(request: Request, routing: Routing): Promise<string | undefined> {
  const credential = parseCredential(request.headers.get("Authorization"));
  if (credential === undefined) return undefined;
  const hash = await routing.secretHash(credential.id);
  if (hash === undefined || !(await secretMatches(credential.secret, hash))) return undefined;
  return credential.id;
}

/**
 * GET /v1/connect: a library's WebSocket.
 *
 * @param request - The upgrade request.
 * @param env - Bindings.
 * @param routing - The routing database.
 * @returns 101, or a refusal.
 */
async function connect(request: Request, env: Env, routing: Routing): Promise<Response> {
  if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket")
    return json({ error: "upgrade_required" }, 426, { Upgrade: "websocket" });
  const offered = (request.headers.get("Sec-WebSocket-Protocol") ?? "").split(",");
  if (!offered.some((protocol) => protocol.trim() === PROTOCOL))
    return json({ error: "protocol" }, 400);
  const id = await signIn(request, routing);
  if (id === undefined) return json({ error: "unauthorized" }, 401);
  await routing.seen(id);
  return env.LIBRARIES.getByName(id).fetch(`https://library/${id}`, {
    headers: { Upgrade: "websocket" },
  });
}

/**
 * Routes one request.
 *
 * @param request - The request.
 * @param env - Bindings.
 * @param ctx - Keeps work going after the answer.
 * @returns The response.
 */
export async function handle(
  request: Request,
  env: Env,
  ctx: Pick<ExecutionContext, "waitUntil">,
): Promise<Response> {
  const path = new URL(request.url).pathname;
  if (path === "/robots.txt" && request.method === "GET")
    return respond("User-agent: *\nDisallow: /\n", 200, { "Content-Type": "text/plain" });
  const methods: Readonly<Record<string, readonly string[]>> = {
    [INTERACTIONS_PATH]: ["POST"],
    [LIBRARIES_PATH]: ["POST", "DELETE"],
    [CONNECT_PATH]: ["GET"],
  };
  const allow = Object.hasOwn(methods, path) ? methods[path] : undefined;
  if (allow === undefined) return json({ error: "not_found" }, 404);
  if (!allow.includes(request.method))
    return json({ error: "method" }, 405, { Allow: allow.join(", ") });
  if (env.ROUTING === undefined) return json({ error: "not_configured" }, 503);
  const routing = new Routing(env.ROUTING);
  if (path === INTERACTIONS_PATH) return interact(request, env, env.ROUTING, ctx);
  const ip = request.headers.get("CF-Connecting-IP") ?? "unknown";
  if (!(await allowed(env.LIMIT_LIBRARY, ip))) return tooMany();
  if (path === CONNECT_PATH) return connect(request, env, routing);
  if (request.method === "POST") return register(request, env, routing);
  const id = await signIn(request, routing);
  if (id === undefined) return json({ error: "unauthorized" }, 401);
  await routing.removeLibrary(id);
  await env.LIBRARIES.getByName(id).remove();
  return respond(null, 204);
}

/**
 * Deletes the club of every checked server the bot is no longer in. Discord
 * tells a bot without a gateway connection nothing when it is removed.
 *
 * @param clubs - The club tables.
 * @param botToken - The bot token.
 */
async function purgeClubs(clubs: Clubs, botToken: string): Promise<void> {
  let failures = 0;
  for (const guild of await clubs.unchecked(MAX_SERVER_CHECKS)) {
    const answer = await stillIn(botToken, guild);
    failures = answer === undefined ? failures + 1 : 0;
    if (answer === false) await clubs.clear(guild);
    // Also when Discord did not say, so one server cannot hold up the rest.
    else await clubs.checked(guild);
    // Discord is unwell or refuses the token: asking on would not help.
    if (failures === MAX_FAILURES) return;
  }
}

/**
 * The daily clean-up: codes that ran out, registrations that were never
 * used, libraries that have not connected for half a year, and the clubs of
 * servers the bot was removed from.
 *
 * @param env - Bindings.
 */
export async function purge(env: Env): Promise<void> {
  if (env.ROUTING === undefined) return;
  const routing = new Routing(env.ROUTING);
  await routing.purge();
  for (const id of await routing.abandoned(MAX_PURGE)) {
    const library = env.LIBRARIES.getByName(id);
    // A socket can stay open longer than that: such a library is in use.
    if (await library.connected()) {
      await routing.seen(id);
      continue;
    }
    await routing.removeLibrary(id);
    await library.remove();
  }
  const botToken = env.DISCORD_BOT_TOKEN;
  const clubs = new Clubs(env.ROUTING);
  await clubs.purge();
  if (botToken !== undefined) await purgeClubs(clubs, botToken);
}

export default {
  /**
   * The Worker's fetch handler.
   *
   * @param request - The request.
   * @param env - Bindings.
   * @param ctx - Execution context.
   * @returns The response.
   */
  fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    return handle(request, env, ctx);
  },

  /**
   * The Worker's cron handler.
   *
   * @param _controller - The event, unused.
   * @param env - Bindings.
   */
  async scheduled(_controller: ScheduledController, env: Env): Promise<void> {
    await purge(env);
  },
} satisfies ExportedHandler<Env>;
