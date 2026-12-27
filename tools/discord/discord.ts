// The few calls the bot makes to Discord's HTTP API, and the sans-IO
// reading of Discord's replies. No reply text is ever logged or passed on.

import { isObject } from "./library-key.ts";
import type { Message } from "./render.ts";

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

/** Waits before each new try to edit an answer, in milliseconds. */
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

/**
 * Sends one request to Discord.
 *
 * @param method - HTTP method.
 * @param path - Path under {@link API}, already encoded.
 * @param body - JSON body.
 * @param botToken - The bot token, for calls that need it.
 * @returns How it ended.
 */
async function call(
  method: "PATCH" | "POST",
  path: string,
  body: unknown,
  botToken?: string,
): Promise<Outcome> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    // Discord asks bots to name themselves in this form.
    "User-Agent": "DiscordBot (https://bookclerk.app, 1)",
  };
  if (botToken !== undefined) headers["Authorization"] = `Bot ${botToken}`;
  try {
    const response = await fetch(API + path, {
      method,
      headers,
      body: JSON.stringify(body),
      redirect: "manual",
      signal: AbortSignal.timeout(10_000),
    });
    return readOutcome(response.status, await response.text());
  } catch {
    // The network, or the time limit. The error may name the URL, which
    // holds the interaction token, so it goes no further.
    return "later";
  }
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
 * @returns How it ended.
 */
export async function editAnswer(
  application: string,
  token: string,
  message: Message,
): Promise<Outcome> {
  const path = `/webhooks/${encodeURIComponent(application)}/${encodeURIComponent(token)}`;
  const edit = (): Promise<Outcome> => call("PATCH", `${path}/messages/@original`, message);
  let outcome = await edit();
  for (const wait of EDIT_RETRY_MS) {
    if (outcome !== "missing" && outcome !== "later") break;
    await new Promise((done) => setTimeout(done, wait));
    outcome = await edit();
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
