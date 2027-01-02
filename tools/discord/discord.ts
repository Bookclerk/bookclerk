// The few calls the bot makes to Discord's HTTP API, and the sans-IO
// reading of Discord's replies. No reply text is ever logged or passed on.

import { GLOBAL_EDIT_ATTEMPT_MS } from "./answers.ts";
import { radarImage } from "./taste-radar.ts";
import { layoutFallback, V2, wireMessage, type Display, RADAR } from "./discovery-layout.ts";
import { coverFile, coverSource } from "./public-media.ts";
import { isSnowflake } from "./interactions.ts";
import { isObject } from "./library-key.ts";
import type { Message } from "./render.ts";
import { EPHEMERAL } from "./render-parts.ts";

/** Discord's API. */
export const API = "https://discord.com/api/v10";

/** Largest reply read, in UTF-16 code units; Discord's errors are short. */
const MAX_REPLY = 64 * 1024;

/** How a call to Discord ended. */
export type Outcome =
  /** Done. */
  | "ok"
  /** The server or channel is gone, or the bot was removed from it. */
  | "gone"
  /** The bot may not do this there. */
  | "forbidden"
  /** Discord does not know the message or webhook. */
  | "missing"
  /** Rate limited, or Discord is unwell: later may work. */
  | "later"
  /** Anything else. */
  | "failed";

/** Waits for Discord to register a deferred acknowledgment, in milliseconds. */
const EDIT_RETRY_MS: readonly number[] = [250, 750, 2000];

/** Discord error codes for a server or channel the bot cannot find. */
const GONE_CODES: readonly unknown[] = [10003, 10004];

/**
 * Reads how a call ended.
 *
 * @param status - HTTP status.
 * @param body - Reply body.
 * @returns The outcome.
 */
export function readOutcome(status: number, body: string): Outcome {
  if (status >= 200 && status < 300) return "ok";
  if (status === 429 || status >= 500) return "later";
  if (status === 403) return "forbidden";
  if (status !== 404) return "failed";
  try {
    const json: unknown = JSON.parse(body.slice(0, MAX_REPLY));
    return isObject(json) && GONE_CODES.includes(json["code"]) ? "gone" : "missing";
  } catch {
    return "missing";
  }
}

/** What Discord replied. */
interface Reply {
  /** HTTP status; 503 when no reply came. */
  readonly status: number;
  /** Its text. */
  readonly body: string;
}

/**
 * Sends one request to Discord.
 *
 * @param method - HTTP method.
 * @param path - Path under {@link API}, already encoded.
 * @param options - What to send with it.
 * @param options.body - JSON object or prepared multipart upload.
 * @param options.botToken - The bot token, for calls that need it.
 * @param timeout - Time allowed for this request, in milliseconds.
 * @returns The reply.
 */
async function send(
  method: "GET" | "PATCH" | "POST",
  path: string,
  options: { body?: unknown; botToken?: string },
  timeout = 10_000,
): Promise<Reply> {
  const { body, botToken } = options;
  // Discord asks bots to name themselves in this form.
  const headers: Record<string, string> = {
    "User-Agent": "DiscordBot (https://bookclerk.app, 1)",
  };
  if (body !== undefined && !(body instanceof FormData))
    headers["Content-Type"] = "application/json";
  if (botToken !== undefined) headers["Authorization"] = `Bot ${botToken}`;
  try {
    const response = await fetch(API + path, {
      method,
      headers,
      ...(body === undefined
        ? {}
        : { body: body instanceof FormData ? body : JSON.stringify(body) }),
      redirect: "manual",
      signal: AbortSignal.timeout(timeout),
    });
    return { status: response.status, body: await response.text() };
  } catch {
    // The network, or the time limit. The error may name the URL, which
    // holds the interaction token, so it goes no further.
    return { status: 503, body: "" };
  }
}

/**
 * Sends one request and reads how it ended.
 *
 * @param method - HTTP method.
 * @param path - Path under {@link API}, already encoded.
 * @param body - JSON object or prepared multipart upload.
 * @param botToken - The bot token, for calls that need it.
 * @param timeout - Time allowed for this request, in milliseconds.
 * @returns How it ended.
 */
async function call(
  method: "PATCH" | "POST",
  path: string,
  body: unknown,
  botToken?: string,
  timeout?: number,
): Promise<Outcome> {
  const reply = await send(
    method,
    path,
    { body, ...(botToken === undefined ? {} : { botToken }) },
    timeout,
  );
  return readOutcome(reply.status, reply.body);
}

/**
 * Reads a JSON object from a reply.
 *
 * @param reply - The reply.
 * @returns The object, or undefined for a failure or anything else.
 */
function readObject(reply: Reply): Record<string, unknown> | undefined {
  if (readOutcome(reply.status, reply.body) !== "ok" || reply.body.length > MAX_REPLY)
    return undefined;
  try {
    const json: unknown = JSON.parse(reply.body);
    return isObject(json) ? json : undefined;
  } catch {
    return undefined;
  }
}

/** How a poll stands. */
export interface Tally {
  /** Whether it has ended and every vote is counted. */
  readonly final: boolean;
  /** Votes for each answer, in the poll's order. */
  readonly votes: readonly number[];
}

/**
 * Reads how a poll stands from its message.
 *
 * @param json - The message.
 * @param answers - The poll's answers as they were posted.
 * @returns The tally, or undefined when the message has no poll with exactly
 *   these answers, or Discord left the votes out.
 */
export function parseTally(json: unknown, answers: readonly string[]): Tally | undefined {
  const poll = isObject(json) ? json["poll"] : undefined;
  if (!isObject(poll) || !Array.isArray(poll["answers"]) || !isObject(poll["results"]))
    return undefined;
  const listed = poll["answers"] as unknown[];
  const counts: unknown = poll["results"]["answer_counts"];
  if (listed.length !== answers.length || !Array.isArray(counts)) return undefined;
  const votes: number[] = [];
  for (const [at, answer] of listed.entries()) {
    const media = isObject(answer) ? answer["poll_media"] : undefined;
    if (!isObject(answer) || !isObject(media) || media["text"] !== answers[at]) return undefined;
    // An answer nobody chose is left out of the counts.
    const row = (counts as unknown[])
      .filter(isObject)
      .find((entry) => entry["id"] === answer["answer_id"]);
    const count = row === undefined ? 0 : row["count"];
    if (!Number.isSafeInteger(count) || Number(count) < 0) return undefined;
    votes.push(Number(count));
  }
  return { final: poll["results"]["is_finalized"] === true, votes };
}

/**
 * Asks Discord how a poll of the bot stands.
 *
 * @param botToken - The bot token.
 * @param channel - Channel id.
 * @param id - Message id.
 * @param answers - The poll's answers as they were posted.
 * @returns The tally, or undefined when it cannot be read.
 */
export async function readTally(
  botToken: string,
  channel: string,
  id: string,
  answers: readonly string[],
): Promise<Tally | undefined> {
  const path = `/channels/${encodeURIComponent(channel)}/messages/${encodeURIComponent(id)}`;
  return parseTally(readObject(await send("GET", path, { botToken })), answers);
}

/** Discord error codes that say the bot is not in a server. */
const LEFT_CODES: readonly unknown[] = [10004, 50001];

/**
 * Reads whether the bot is in a server.
 *
 * @param status - HTTP status.
 * @param body - Reply body.
 * @returns True or false when Discord says so in its own words. A refusal
 *   without its code can come from anything in between, and is undefined.
 */
export function readMembership(status: number, body: string): boolean | undefined {
  if (readOutcome(status, body) === "ok") return true;
  if (status !== 403 && status !== 404) return undefined;
  try {
    const json: unknown = JSON.parse(body.slice(0, MAX_REPLY));
    return isObject(json) && LEFT_CODES.includes(json["code"]) ? false : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Whether the bot is still in a server.
 *
 * @param botToken - The bot token.
 * @param guild - Server id.
 * @returns The answer, or undefined when Discord gave none.
 */
export async function stillIn(botToken: string, guild: string): Promise<boolean | undefined> {
  const reply = await send("GET", `/guilds/${encodeURIComponent(guild)}`, { botToken });
  return readMembership(reply.status, reply.body);
}

/**
 * The path of an interaction's own webhook.
 *
 * @param application - Application id.
 * @param token - The interaction's token.
 * @returns The path for follow-up messages.
 */
function webhookPath(application: string, token: string): string {
  return `/webhooks/${encodeURIComponent(application)}/${encodeURIComponent(token)}`;
}

/** The private or public destination fixed by the first interaction response. */
function answerPath(application: string, token: string): string {
  return webhookPath(application, token) + "/messages/@original";
}

/** Report a failed private navigation without overwriting the usable original card. */
export async function privateFollowup(
  application: string,
  token: string,
  notice: Message,
): Promise<Outcome> {
  const path = webhookPath(application, token);
  const body = { ...notice, flags: EPHEMERAL };
  const post = () => call("POST", path, body, undefined, GLOBAL_EDIT_ATTEMPT_MS);
  let outcome = await post();
  // A quick denial can reach Discord before it registers the acknowledgment.
  // Retry only a definite miss. A timed-out POST may already have succeeded.
  for (const wait of EDIT_RETRY_MS) {
    if (outcome !== "missing") break;
    await new Promise((done) => setTimeout(done, wait));
    outcome = await post();
  }
  return outcome;
}

/**
 * Announce an accepted nomination after completing its private deferred reply.
 * Discord authorizes the follow-up with the interaction token. Never retry a
 * POST on an uncertain outcome, since the channel may already have received it.
 */
export function announceNomination(
  application: string,
  token: string,
  announcement: Message,
): Promise<Outcome> {
  return call("POST", webhookPath(application, token), announcement);
}

/**
 * Where Discord put the first answer to an interaction. It is asked again
 * when Discord has not taken the answer in yet.
 *
 * @param application - Application id.
 * @param token - The interaction's token.
 * @returns The message, or undefined when Discord does not say.
 */
export async function answeredMessage(
  application: string,
  token: string,
): Promise<{ channel: string; message: string } | undefined> {
  for (const wait of [...EDIT_RETRY_MS, 0]) {
    const json = readObject(await send("GET", answerPath(application, token), {}));
    const { id, channel_id: channel } = json ?? {};
    if (isSnowflake(id) && isSnowflake(channel)) return { channel, message: id };
    await new Promise((done) => setTimeout(done, wait));
  }
  return undefined;
}

/**
 * Prepares up to five public thumbnails once for all attempts to edit a reply.
 * For temporary failures and refused uploads, give Discord the original
 * public URL. Omit known misses and unsafe images, preserving all controls.
 *
 * @param original - Rendered message with optional attachment thumbnails.
 * @returns The best available body and its JSON-only fallback.
 */
export async function withCovers(
  original: Display,
): Promise<{ body: Message | FormData; fallback: Message }> {
  const names = new Set<string>();
  for (const embed of original.embeds ?? []) {
    const url = embed.thumbnail?.url;
    if (url?.startsWith("attachment://") && names.size < 5)
      names.add(url.slice("attachment://".length));
  }
  const axes = original[RADAR];
  if (!names.size && !axes) return { body: original, fallback: original };
  const chart = axes ? await radarImage(axes).catch(() => undefined) : undefined;
  const loaded = await Promise.all(
    [...names].map(async (name) => {
      const result = await coverFile(name);
      return {
        name,
        file: result === "retry" ? undefined : result,
        remote: result ? coverSource(name)?.url : undefined,
      };
    }),
  );
  const files: { name: string; file: Blob }[] = loaded.flatMap(({ name, file }) =>
    file ? [{ name, file }] : [],
  );
  if (chart) files.push({ name: "taste.png", file: chart });
  const cleaned = (all: boolean): Message => ({
    ...original,
    embeds: (original.embeds ?? []).map((embed) => {
      const { thumbnail, ...rest } = embed;
      if (!thumbnail?.url.startsWith("attachment://")) return embed;
      const source = loaded.find((f) => thumbnail.url === "attachment://" + f.name);
      if (!all && source?.file) return embed;
      return source?.remote ? { ...rest, thumbnail: { url: source.remote } } : rest;
    }),
  });
  const fallback = cleaned(true);
  if (!files.length) return { body: fallback, fallback };
  const body = new FormData();
  body.set(
    "payload_json",
    JSON.stringify({
      ...wireMessage(cleaned(false), !!chart),
      attachments: files.map(({ name }, id) => ({ id, filename: name })),
    }),
  );
  files.forEach(({ name, file }, id) => body.set("files[" + id + "]", file, name));
  return { body, fallback };
}

/**
 * Replaces the bot's answer to an interaction. The interaction's token is
 * the authorization, so no bot token is sent.
 *
 * A fast library can answer before Discord has taken in the note this
 * replaces. Discord then reports the message missing, so it is tried again.
 *
 * @param application - Application id.
 * @param token - The interaction's token.
 * @param message - The new message.
 * @param attemptMs - Limit for each try, in milliseconds.
 * @returns How it ended.
 */
export async function editAnswer(
  application: string,
  token: string,
  message: Message,
  attemptMs?: number,
): Promise<Outcome> {
  const upload = await withCovers(message);
  const fallback = wireMessage(upload.fallback);
  let body = upload.body instanceof FormData ? upload.body : fallback;
  const path = answerPath(application, token);
  let outcome = await call("PATCH", path, body, undefined, attemptMs);
  let classic = false;
  for (const [index, wait] of EDIT_RETRY_MS.entries()) {
    if (outcome === "missing" || outcome === "later") {
      await new Promise((done) => setTimeout(done, wait));
      // Leave one attempt without attachments, even if an upload rejection
      // would first arrive on the last retry.
      if (index === EDIT_RETRY_MS.length - 1 && !classic) body = fallback;
    } else if (body instanceof FormData && (outcome === "forbidden" || outcome === "failed")) {
      // A guild may allow embeds but refuse files. Use a remaining attempt
      // immediately, including when a retry was the first to report this.
      body = fallback;
    } else if (
      !classic &&
      fallback.flags === V2 &&
      (outcome === "forbidden" || outcome === "failed")
    ) {
      // Existing V2 panels must keep the flag even for the text fallback.
      body = layoutFallback(upload.fallback);
      classic = true;
    } else {
      break;
    }
    outcome = await call("PATCH", path, body, undefined, attemptMs);
  }
  return outcome;
}

/**
 * Posts a message in a channel.
 *
 * @param botToken - The bot token.
 * @param channel - Channel id.
 * @param message - The message.
 * @param nonce - At most 25 characters; a repeat within a few minutes posts
 *   nothing new.
 * @returns How it ended.
 */
export function postMessage(
  botToken: string,
  channel: string,
  message: Message,
  nonce: string,
): Promise<Outcome> {
  const body = { ...message, nonce, enforce_nonce: true };
  return call("POST", `/channels/${encodeURIComponent(channel)}/messages`, body, botToken);
}
