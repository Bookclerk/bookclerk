// Parser for what Discord posts when someone uses a command or a button.
// Sans-IO: the signed body in, a typed interaction out. Unknown fields are
// ignored, because Discord adds them; every field that is used is checked.
//
// Discord's reference:
// https://docs.discord.com/developers/interactions/receiving-and-responding

import { isBase64Url, isObject } from "./library-key.ts";

/** Largest interaction body accepted, in bytes. */
export const MAX_INTERACTION = 64 * 1024;

/** Longest search text passed on, in UTF-16 code units. */
export const MAX_QUERY = 100;

/** Characters of a linking code, in Crockford's base 32. */
export const CODE_LENGTH = 8;

/** Permission bits that let a member pair a server: Administrator, Manage Server. */
const MANAGE = 0x8n | 0x20n;

/** Permission bit of an administrator, who may do everything. */
const ADMINISTRATOR = 0x8n;

/** What the bot needs in a channel: View Channel, Send Messages, Embed Links. */
export const POSTING = 0x400n | 0x800n | 0x4000n;

/** A Discord id: a 64-bit number as decimal text. */
const SNOWFLAKE = /^[1-9][0-9]{14,19}$/;

/** Who used the command. */
export interface DiscordUser {
  /** Their Discord id. */
  readonly id: string;
  /** Their display name, or their user name. Untrusted text, at most 64 units. */
  readonly name: string;
}

/** The server channel a command was used in. */
export interface ServerChannel {
  /** The server's id. */
  readonly guild: string;
  /** The channel's id. */
  readonly channel: string;
  /** Whether the member may manage the server, as Discord reports it. */
  readonly canManage: boolean;
  /**
   * Whether the bot may post cards in the channel. Discord leaves cards out
   * of a message without saying so when it may not.
   */
  readonly canPost: boolean;
}

/** A command a person typed. */
export type Command =
  | {
      /** Link a patron, or pair a server, with a code from Bookclerk. */
      readonly name: "link" | "pair";
      /** The code, normalized by {@link normalizeCode}. Undefined when unreadable. */
      readonly code: string | undefined;
    }
  | {
      /** Remove a link, or choose the default library. */
      readonly name: "unlink" | "default";
      /** Which library: its name or its number in `/libraries`. */
      readonly library: string | undefined;
    }
  | {
      /** Search the library. */
      readonly name: "search";
      /** What to look for. */
      readonly query: string;
    }
  | {
      /** Commands without options. */
      readonly name: "libraries" | "recommend" | "unpair" | "forget" | "help";
    };

/** A button a person pressed on one of the bot's own messages. */
export type Button =
  | {
      /** Confirm a link or a pairing. */
      readonly name: "link" | "pair";
      /** SHA-256 of the code being confirmed, base64url. */
      readonly codeHash: string;
    }
  | {
      /** Change nothing. */
      readonly name: "cancel";
    };

/** What every command and button carries. */
export interface Origin {
  /** The application it was sent to. */
  readonly application: string;
  /** The token that answers this interaction for 15 minutes. A credential. */
  readonly token: string;
  /** Who did it. */
  readonly user: DiscordUser;
  /** The server channel, absent in a direct message. */
  readonly server?: ServerChannel;
}

/** A parsed interaction. */
export type Interaction =
  | {
      /** Discord checking the endpoint. */
      readonly kind: "ping";
    }
  | {
      /** A command. */
      readonly kind: "command";
      /** Who and where. */
      readonly origin: Origin;
      /** Which command. */
      readonly command: Command;
    }
  | {
      /** A button. */
      readonly kind: "button";
      /** Who and where. */
      readonly origin: Origin;
      /** Which button. */
      readonly button: Button;
    };

/**
 * Normalizes a typed code: capitals, no spaces or hyphens, and the letters
 * Crockford's base 32 reads as digits (O as 0, I and L as 1).
 *
 * @param text - What the person typed.
 * @returns The {@link CODE_LENGTH} characters, or undefined.
 */
export function normalizeCode(text: string): string | undefined {
  if (text.length > 64) return undefined;
  const code = text
    .replaceAll(/[\s-]/g, "")
    .toUpperCase()
    .replaceAll("O", "0")
    .replaceAll(/[IL]/g, "1");
  return code.length === CODE_LENGTH && /^[0-9A-HJKMNP-TV-Z]*$/.test(code) ? code : undefined;
}

/**
 * Whether a value is a Discord id.
 *
 * @param value - Candidate.
 * @returns True for one.
 */
export function isSnowflake(value: unknown): value is string {
  return typeof value === "string" && SNOWFLAKE.test(value);
}

/**
 * Reads the user of an interaction.
 *
 * @param value - The `user` object.
 * @returns The user, or undefined.
 */
function parseUser(value: unknown): DiscordUser | undefined {
  if (!isObject(value) || !isSnowflake(value["id"])) return undefined;
  const name = [value["global_name"], value["username"]].find(
    (text): text is string => typeof text === "string" && text !== "",
  );
  return name === undefined ? undefined : { id: value["id"], name: name.slice(0, 64) };
}

/**
 * Reads a set of permissions.
 *
 * @param value - A decimal number as text.
 * @returns The bits, or undefined.
 */
function parsePermissions(value: unknown): bigint | undefined {
  return typeof value === "string" && /^[0-9]{1,30}$/.test(value) ? BigInt(value) : undefined;
}

/**
 * Reads who sent an interaction and from where.
 *
 * @param json - The interaction.
 * @returns The origin, or undefined.
 */
function parseOrigin(json: Record<string, unknown>): Origin | undefined {
  const { application_id: application, token, guild_id: guild, member } = json;
  if (!isSnowflake(application)) return undefined;
  if (typeof token !== "string" || !/^[A-Za-z0-9._=-]{1,1024}$/.test(token)) return undefined;
  if (guild === undefined || guild === null) {
    const user = parseUser(json["user"]);
    return user === undefined ? undefined : { application, token, user };
  }
  const channel = json["channel_id"];
  if (!isSnowflake(guild) || !isSnowflake(channel) || !isObject(member)) return undefined;
  const user = parseUser(member["user"]);
  const theirs = parsePermissions(member["permissions"]);
  const ours = parsePermissions(json["app_permissions"]);
  if (user === undefined || theirs === undefined) return undefined;
  const canManage = (theirs & MANAGE) !== 0n;
  const canPost =
    ours !== undefined && ((ours & ADMINISTRATOR) !== 0n || (ours & POSTING) === POSTING);
  return { application, token, user, server: { guild, channel, canManage, canPost } };
}

/**
 * The text of one string option of a command.
 *
 * @param data - The command's data.
 * @param name - Option name.
 * @returns Its trimmed text, or undefined when absent or empty.
 */
function option(data: Record<string, unknown>, name: string): string | undefined {
  const options: unknown = data["options"];
  if (!Array.isArray(options)) return undefined;
  for (const entry of options as unknown[]) {
    if (!isObject(entry) || entry["name"] !== name) continue;
    const text = typeof entry["value"] === "string" ? entry["value"].trim() : "";
    return text === "" ? undefined : text;
  }
  return undefined;
}

/**
 * Reads a command.
 *
 * @param data - The interaction's data.
 * @returns The command, or undefined for one this Worker does not know.
 */
function parseCommand(data: Record<string, unknown>): Command | undefined {
  const name = data["name"];
  switch (name) {
    case "link":
    case "pair": {
      const typed = option(data, "code");
      return { name, code: typed === undefined ? undefined : normalizeCode(typed) };
    }
    case "unlink":
    case "default":
      return { name, library: option(data, "library")?.slice(0, 100) };
    case "search": {
      const query = option(data, "query");
      return query === undefined ? undefined : { name, query: query.slice(0, MAX_QUERY) };
    }
    case "libraries":
    case "recommend":
    case "unpair":
    case "forget":
    case "help":
      return { name };
    default:
      return undefined;
  }
}

/**
 * Reads a button.
 *
 * @param data - The interaction's data.
 * @returns The button, or undefined for one this Worker does not know.
 */
function parseButton(data: Record<string, unknown>): Button | undefined {
  const id = data["custom_id"];
  if (typeof id !== "string") return undefined;
  if (id === "cancel") return { name: "cancel" };
  const [name, codeHash, rest] = id.split(":");
  if ((name !== "link" && name !== "pair") || codeHash === undefined || rest !== undefined)
    return undefined;
  return isBase64Url(codeHash, 32) ? { name, codeHash } : undefined;
}

/**
 * Parses an interaction body whose signature has been checked.
 *
 * @param body - The JSON text.
 * @returns The interaction, or undefined when it is malformed or unknown.
 */
export function parseInteraction(body: string): Interaction | undefined {
  let json: unknown;
  try {
    json = JSON.parse(body);
  } catch {
    return undefined;
  }
  if (!isObject(json)) return undefined;
  if (json["type"] === 1) return { kind: "ping" };
  const origin = parseOrigin(json);
  const data = json["data"];
  if (origin === undefined || !isObject(data)) return undefined;
  if (json["type"] === 2) {
    const command = parseCommand(data);
    return command === undefined ? undefined : { kind: "command", origin, command };
  }
  if (json["type"] === 3) {
    const button = parseButton(data);
    return button === undefined ? undefined : { kind: "button", origin, button };
  }
  return undefined;
}
