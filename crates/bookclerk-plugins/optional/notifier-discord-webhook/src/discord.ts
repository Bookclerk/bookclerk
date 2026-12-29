/**
 * Discord webhook delivery, with no I/O of its own.
 *
 * Everything the notifier reads from outside is parsed here: the webhook
 * link an administrator or a patron pasted, and Discord's answer. The message
 * is laid out here too, as one embed within Discord's limits
 * (https://docs.discord.com/developers/resources/webhook#execute-webhook).
 * `index.ts` only makes the call, so the unit tests and the fuzzer drive the
 * same code the guest runs.
 *
 * No error text carries the link or the message: the link holds the token
 * that lets anyone post in the channel.
 */

import type { NotificationMessage, NotifySendResult } from "@bookclerk/plugin-sdk/workerd";

/** Longest link accepted, in characters. */
export const MAX_URL_CHARS = 512;

/** Longest address document read, in characters. */
export const MAX_ADDRESS_CHARS = 4096;

/** Longest wait a rate limit may ask for, in milliseconds (the host's cap). */
export const MAX_RETRY_AFTER_MS = 3_600_000;

/** Longest answer read, in bytes. Discord sends the message it stored back. */
export const MAX_REPLY_BYTES = 64 * 1024;

/** How long one delivery may take before it counts as unavailable, in milliseconds. */
export const SEND_TIMEOUT_MS = 20_000;

/** Longest embed title, in characters. */
export const MAX_TITLE_CHARS = 256;

/** Longest embed description, in characters. Discord allows 4096; the rest is left to fields. */
export const MAX_DESCRIPTION_CHARS = 3000;

/** Longest embed field name, in characters. */
export const MAX_FIELD_NAME_CHARS = 256;

/** Longest embed field value, in characters. */
export const MAX_FIELD_VALUE_CHARS = 1024;

/** Most fields one embed holds. */
export const MAX_FIELDS = 25;

/** Most characters all of an embed's text may add up to. */
export const MAX_EMBED_CHARS = 6000;

/** The hosts Discord's apps copy webhook links with. All serve the same API. */
const LINK_HOSTS: ReadonlySet<string> = new Set([
  "discord.com",
  "ptb.discord.com",
  "canary.discord.com",
  "discordapp.com",
]);

/** A failure with the plugin error code it maps to. */
export class DiscordFailure extends Error {
  /** `PluginErrorCode` wire string. */
  readonly code: string;
  /** For `rate_limited`: how long Discord asked to wait, in milliseconds. */
  readonly retryAfterMs: number | undefined;

  /**
   * Creates a failure.
   *
   * @param code - `PluginErrorCode` wire string.
   * @param message - Operator-facing text, never holding the link or message.
   * @param retryAfterMs - Wait Discord asked for, in milliseconds.
   */
  constructor(code: string, message: string, retryAfterMs?: number) {
    super(message);
    this.name = "DiscordFailure";
    this.code = code;
    this.retryAfterMs = retryAfterMs;
  }
}

/**
 * Reads a pasted webhook link into the URL to post to.
 *
 * The answer always names `discord.com`, whichever of Discord's hosts the
 * link was copied with, so the plugin needs that one host only. It asks
 * Discord to wait until the message is stored, so a message it drops is an
 * error rather than a silent success.
 *
 * @param raw - The `webhook_url` setting, when set.
 * @returns The URL to post to.
 * @throws {DiscordFailure} `invalid_params` when it is missing or is not a
 *   Discord webhook link.
 */
export function parseWebhookUrl(raw: string | undefined): string {
  const text = (raw ?? "").trim();
  if (text === "") throw new DiscordFailure("invalid_params", "set the webhook link");
  const url = text.length > MAX_URL_CHARS ? null : URL.parse(text);
  if (
    url === null ||
    url.protocol !== "https:" ||
    url.port !== "" ||
    url.username !== "" ||
    url.password !== "" ||
    text.includes("#") ||
    !LINK_HOSTS.has(url.hostname)
  ) {
    throw new DiscordFailure(
      "invalid_params",
      "the webhook link must start with https://discord.com/api/webhooks/",
    );
  }
  const path =
    /^\/api(?:\/v[0-9]{1,2})?\/webhooks\/([0-9]{15,20})\/([A-Za-z0-9_-]{20,128})\/?$/.exec(
      url.pathname,
    );
  if (path === null) {
    throw new DiscordFailure(
      "invalid_params",
      "the webhook link is incomplete; copy it from Discord again",
    );
  }
  let thread = "";
  for (const [key, value] of url.searchParams) {
    if (key !== "thread_id" || thread !== "" || !/^[0-9]{15,20}$/.test(value)) {
      throw new DiscordFailure(
        "invalid_params",
        "only ?thread_id= and one thread's id may follow the webhook link",
      );
    }
    thread = `&thread_id=${value}`;
  }
  return `https://discord.com/api/v10/webhooks/${path[1]}/${path[2]}?wait=true${thread}`;
}

/** A patron's own webhook. */
export interface Address {
  /** The URL to post to. */
  url: string;
  /** The address as it is stored: the link as pasted, trimmed. */
  addressJson: string;
  /** What the patron sees: the end of the webhook's id, never its token. */
  label: string;
}

/**
 * Reads a patron's address document, `{"webhook_url": "…"}`.
 *
 * @param addressJson - The document, as the host passes it.
 * @returns The patron's webhook.
 * @throws {DiscordFailure} `invalid_params` when it holds anything but a
 *   Discord webhook link.
 */
export function parseAddress(addressJson: string): Address {
  const fields = addressJson.length > MAX_ADDRESS_CHARS ? {} : jsonObject(addressJson);
  const link = fields["webhook_url"];
  if (typeof link !== "string" || Object.keys(fields).length !== 1) {
    throw new DiscordFailure("invalid_params", "the address must hold a webhook link only");
  }
  const url = parseWebhookUrl(link);
  const id = /webhooks\/([0-9]+)\//.exec(url)?.[1] ?? "";
  return {
    url,
    addressJson: JSON.stringify({ webhook_url: link.trim() }),
    label: `Discord webhook …${id.slice(-4)}`,
  };
}

/**
 * Makes outside text safe to show in Discord and cuts it to a length.
 *
 * Every ASCII punctuation character is escaped, so Discord reads none of it
 * as a link, a mention or formatting. Control and invisible characters
 * become a space; line breaks are kept when `lines` is set. A cut never
 * splits a character or an escape.
 *
 * @param text - Untrusted text.
 * @param max - Most characters of the result, escapes included.
 * @param lines - Whether line breaks stay.
 * @returns The text for an embed; empty when nothing visible is left.
 */
export function plain(text: string, max: number, lines: boolean): string {
  const clean = text
    .replaceAll(/\r\n?|[\u2028\u2029]/g, "\n")
    .replaceAll(lines ? /[^\S\n]|(?!\n)[\p{Cc}\p{Cf}\p{Cs}]/gu : /[\s\p{Cc}\p{Cf}\p{Cs}]+/gu, " ")
    .trim();
  let out = "";
  // Where to cut if the rest does not fit: room for the ellipsis is left.
  let cut = "";
  for (const char of clean) {
    const piece = /[!-/:-@[-`{-~]/.test(char) ? `\\${char}` : char;
    if (out.length + piece.length > max) return `${cut.trimEnd()}…`;
    out += piece;
    if (out.length < max) cut = out;
  }
  return out;
}

/** One name and value of an embed. */
export interface EmbedField {
  /** What the value is. */
  name: string;
  /** The value. */
  value: string;
  /** Whether it may stand beside other fields. */
  inline: boolean;
}

/** The one embed of a message. */
export interface Embed {
  /** The heading. */
  title: string;
  /** Where the heading leads. */
  url?: string;
  /** The text under the heading. */
  description?: string;
  /** The stripe's color, as 0xRRGGBB. */
  color: number;
  /** Names and values under the text. */
  fields: EmbedField[];
}

/** The JSON body posted to Discord. */
export interface WebhookBody {
  /** The one embed. */
  embeds: [Embed];
  /** Nobody is ever pinged. */
  allowed_mentions: {
    /** Kinds of mention that ping: none. */
    parse: [];
  };
}

/** Stripe color of an alert that is over: green. */
const COLOR_RESOLVED = 0x2e9e5b;

/** Stripe color by severity: blue, amber and red. */
const COLORS: Readonly<Record<NotificationMessage["severity"], number>> = {
  info: 0x3b7dd8,
  warning: 0xe0a100,
  critical: 0xd23f3f,
};

/**
 * The link an embed may carry. Discord refuses a whole message over a link
 * it finds malformed, and a link to a name only the local network knows is
 * no use in Discord, so such a link is left out.
 *
 * @param link - The message's link, when it has one.
 * @returns The link, or `undefined` when Discord might refuse it.
 */
export function embedLink(link: string | undefined): string | undefined {
  const url = link === undefined || link.length > 2048 ? null : URL.parse(link);
  if (url === null || !/^https?:$/.test(url.protocol) || !/[^.]\.[^.]/.test(url.hostname)) {
    return undefined;
  }
  return url.href.length > 2048 ? undefined : url.href;
}

/**
 * Lays a notification out as a Discord message.
 *
 * Fields that no longer fit Discord's total are left out from the end.
 *
 * @param message - The rendered notification.
 * @returns The body to post.
 * @throws {DiscordFailure} `invalid_params` for a sensitive message, which
 *   must not reach a place others may read.
 */
export function webhookBody(message: NotificationMessage): WebhookBody {
  if (message.sensitive) {
    throw new DiscordFailure("invalid_params", "a private message is not posted to Discord");
  }
  const resolved = message.alertAction === "resolve";
  const heading = `${resolved ? "Resolved: " : ""}${message.title}`;
  const title = plain(heading, MAX_TITLE_CHARS, false) || "Bookclerk";
  const description = plain(message.text, MAX_DESCRIPTION_CHARS, true);
  const fields: EmbedField[] = [];
  let room = MAX_EMBED_CHARS - title.length - description.length;
  for (const field of message.fields.slice(0, MAX_FIELDS)) {
    const name = plain(field.name, MAX_FIELD_NAME_CHARS, false);
    const value = plain(field.value, MAX_FIELD_VALUE_CHARS, true);
    // Discord refuses a field with an empty name or value.
    if (name === "" || value === "") continue;
    if (name.length + value.length > room) break;
    room -= name.length + value.length;
    fields.push({ name, value, inline: value.length <= 40 });
  }
  const url = embedLink(message.link);
  return {
    embeds: [
      {
        title,
        ...(url === undefined ? {} : { url }),
        ...(description === "" ? {} : { description }),
        color: resolved ? COLOR_RESOLVED : COLORS[message.severity],
        fields,
      },
    ],
    allowed_mentions: { parse: [] },
  };
}

/** Discord's answer to one post. */
export interface Reply {
  /** HTTP status. */
  status: number;
  /** The `Retry-After` header, when sent. */
  retryAfter: string | null;
  /** The body, or empty when it was missing, too long or cut off. */
  body: string;
}

/**
 * Reads Discord's answer.
 *
 * - 2xx: delivered, with the stored message's id when it gave one.
 * - 429: `rate_limited`, with the longer of the header's and the body's wait.
 * - 408 and 5xx: `unavailable`, retried on the job's backoff.
 * - 401 and 403: `forbidden`; 404: `not_found`, because the webhook was
 *   deleted; anything else: `invalid_params`. None of these is retried.
 *
 * @param reply - The answer.
 * @returns The message's id and the channel or thread it is in, each when
 *   Discord gave it.
 * @throws {DiscordFailure} Unless the status is 2xx.
 */
export function readReply(reply: Reply): NotifySendResult {
  const { status } = reply;
  const body = jsonObject(reply.body);
  if (status >= 200 && status < 300) {
    const id = snowflake(body["id"]);
    const channel = snowflake(body["channel_id"]);
    return {
      state: "delivered",
      ...(id === undefined ? {} : { providerId: id }),
      ...(channel === undefined ? {} : { place: `discord:channel:${channel}` }),
    };
  }
  if (status === 429) {
    const waits = [headerSeconds(reply.retryAfter), body["retry_after"]].filter(
      (wait): wait is number => typeof wait === "number" && Number.isFinite(wait) && wait >= 0,
    );
    throw new DiscordFailure(
      "rate_limited",
      "Discord asked to slow down",
      waits.length === 0
        ? undefined
        : Math.min(Math.ceil(Math.max(...waits) * 1000), MAX_RETRY_AFTER_MS),
    );
  }
  if (status === 408 || (status >= 500 && status < 600)) {
    throw new DiscordFailure("unavailable", `Discord answered ${status}`);
  }
  if (status === 401 || status === 403) {
    throw new DiscordFailure(
      "forbidden",
      `Discord refused the webhook link (${status}); copy it from Discord again`,
    );
  }
  if (status === 404) {
    throw new DiscordFailure(
      "not_found",
      "the webhook or its thread no longer exists in Discord; make a new one and set its link",
    );
  }
  const code = body["code"];
  const detail = typeof code === "number" && Number.isSafeInteger(code) ? `, code ${code}` : "";
  throw new DiscordFailure("invalid_params", `Discord refused the message (${status}${detail})`);
}

/**
 * Reads one of Discord's ids.
 *
 * @param value - The field, as parsed.
 * @returns The id, or `undefined` when it is not 15 to 20 digits.
 */
function snowflake(value: unknown): string | undefined {
  return typeof value === "string" && /^[0-9]{15,20}$/.test(value) ? value : undefined;
}

/**
 * Reads a `Retry-After` header. Discord sends seconds, never a date.
 *
 * @param value - The header, when sent.
 * @returns The seconds, or `undefined` when missing or malformed.
 */
function headerSeconds(value: string | null): number | undefined {
  const text = value?.trim() ?? "";
  return /^[0-9]{1,10}(?:\.[0-9]{1,6})?$/.test(text) ? Number(text) : undefined;
}

/**
 * Reads text as a JSON object.
 *
 * @param text - The text.
 * @returns The object, or an empty one when it is not a JSON object.
 */
function jsonObject(text: string): Record<string, unknown> {
  try {
    const value: unknown = JSON.parse(text);
    return typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : {};
  } catch {
    return {};
  }
}
