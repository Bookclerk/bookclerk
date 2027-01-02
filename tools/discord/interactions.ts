// Parser for what Discord posts when someone uses or types a command, or uses
// a button or a menu.
// Sans-IO: the signed body in, a typed interaction out. Unknown fields are
// ignored, because Discord adds them; every field that is used is checked.
//
// Discord's reference:
// https://docs.discord.com/developers/interactions/receiving-and-responding

import { sourceOf, type Source } from "./discovery-source.ts";
import { isBase64Url, isObject } from "./library-key.ts";

/** Largest interaction body accepted, in bytes. */
export const MAX_INTERACTION = 64 * 1024;

/** Limit for short searches, suggestions and nomination fields in UTF-16 code units. */
export const MAX_QUERY = 100;

/** Allow a plot description in book lookups and recommendations only. */
export function queryLimit(name: string): number {
  return name === "book" || name === "recommend" ? 500 : MAX_QUERY;
}

/** Characters of a linking code, in Crockford's base 32. */
export const CODE_LENGTH = 8;

/**
 * Discord's name for a direct message with the bot, as opposed to one between
 * people in which someone uses it.
 */
const BOT_DM = 1;

/** Permission bit of an administrator, who may do everything. */
const ADMINISTRATOR = 0x8n;

/** What the bot needs in a channel: View Channel, Send Messages, Embed Links. */
const POSTING = 0x400n | 0x800n | 0x4000n;

/** Attach Files lets the bot upload public catalog covers. Pairing works without it. */
const ATTACH_FILES = 0x8000n;

/** Permission bit for posting a poll. */
const POLLS = 1n << 49n;

/** What reading a poll's votes needs: Read Message History. */
const HISTORY = 0x1_0000n;

/** What adding the bot to a server asks for: all that its commands use there. */
export const SERVER_PERMISSIONS = POSTING | ATTACH_FILES | POLLS | HISTORY;

/** Most days Discord keeps a poll open. */
export const MAX_POLL_DAYS = 32;

/** How long a poll runs when nobody says. */
export const DEFAULT_POLL_DAYS = 3;

/** Most books one menu may choose. */
const MAX_CHOSEN = 10;

/** Discord's key for the server the bot was added to, among those who did. */
const SERVER_INSTALLED = "0";

/** A Discord id: a 64-bit number as decimal text. */
const SNOWFLAKE = /^[1-9][0-9]{14,19}$/;

/**
 * Whether a value is a work id of the global catalog.
 *
 * @param value - Candidate.
 * @returns True for `W` and 26 characters of Crockford's base 32.
 */
export function isWorkId(value: unknown): value is string {
  return typeof value === "string" && /^W[0-9A-HJKMNP-TV-Z]{26}$/.test(value);
}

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
  /**
   * Whether the bot may post cards in the channel. Discord leaves cards out
   * of a message without saying so when it may not.
   */
  readonly canPost: boolean;
  /** Whether the bot may post a poll in the channel. */
  readonly canPoll: boolean;
  /**
   * Whether the bot was added to the server. Someone who added it to their
   * own account can use some commands in a server without it.
   */
  readonly installed: boolean;
}

/** Commands without options. */
const BARE = ["libraries", "unpair", "forget", "addbot", "help"] as const;

/** Commands for a server's book club without options. */
const BARE_CLUB = ["pick", "clearclub"] as const;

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
      /** Show the best book and choose a source independently of visibility. */
      readonly name: "book";
      /** Search the person's selected library by default if linked. */
      readonly scope?: "library" | "global";
      /** The original request. */
      readonly query: string;
      /** True only for a deliberate private request. */
      readonly private?: boolean;
    }
  | {
      /** Match one series by name or book. */
      readonly name: "series";
      /** Search the global catalog unless the reader chooses the linked library. */
      readonly scope?: "library" | "global";
      /** The original request. */
      readonly query: string;
      /** True only for a deliberate private request. */
      readonly private?: boolean;
    }
  | {
      /** Ask the public podcast catalog. */
      readonly name: "podcasts";
      /** Search for a show or an episode. */
      readonly kind: "show" | "episode";
      /** What to look for. */
      readonly query: string;
      /** True only for a deliberate private request. */
      readonly private?: boolean;
    }
  | {
      /** Leave the query blank for the reader's linked library picks. */
      readonly name: "recommend";
      /** A query defaults to global search. A blank request needs the library. */
      readonly scope?: "library" | "global";
      /** A unified search query. */
      readonly query?: string;
      /** True only for a deliberate private request. */
      readonly private?: boolean;
    }
  | {
      /** Read a club's shortlist or history. */
      readonly name: "nominations" | "picks";
      /** True only for a deliberate private request. */
      readonly private?: boolean;
    }
  | {
      /** Put a book on the server's list. */
      readonly name: "nominate";
      /** A catalog id, an ISBN, an ASIN or a title. */
      readonly book: string;
      /** Who wrote it, for a book the catalog does not have. */
      readonly author: string | undefined;
    }
  | {
      /** Choose whether one's taste counts in clubs. */
      readonly name: "taste";
      /** Whether it does. */
      readonly clubs: boolean;
    }
  | {
      /** Take a book off the server's list. */
      readonly name: "withdraw";
      /** A suggestion's value, or its title. */
      readonly book: string;
    }
  | {
      /** Close the list and post a poll. */
      readonly name: "vote";
      /** How long it runs, 1 to {@link MAX_POLL_DAYS}. */
      readonly days: number;
    }
  | {
      /** Commands without options. */
      readonly name: (typeof BARE)[number];
    }
  | {
      /** Commands for a server's book club without options. */
      readonly name: (typeof BARE_CLUB)[number];
    };

/** Text a person is typing into a command, before they send it. */
export interface Suggest {
  /** The command. */
  readonly name: "nominate" | "withdraw";
  /** Its book so far, perhaps empty. */
  readonly text: string;
}

/** A button or a menu a person used on one of the bot's own messages. */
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
    }
  | {
      /** Delete everything kept for the server's club. */
      readonly name: "clearclub";
    }
  | {
      /** Post a poll with these books. */
      readonly name: "vote";
      /** How long it runs, 1 to {@link MAX_POLL_DAYS}. */
      readonly days: number;
      /** The nominations chosen, each once. */
      readonly books: readonly number[];
    }
  | {
      /** Open a private page from a series menu. */
      readonly name: "volumes";
      /** Start of a five-book window in the original signed menu. */
      readonly offset: number;
    }
  | {
      /** Ask only the clicker's linked library for private suggestions. */
      readonly name: "personal";
    }
  | {
      /** Confirm the book to put on a club shortlist. */
      readonly name: "propose";
    }
  | {
      /** Open a new command prompt. */
      readonly name: "form";
      readonly form: "book" | "series" | "recommend" | "podcasts";
    }
  | {
      /** A private help page. */
      readonly name: "help";
      readonly topic: "books" | "podcasts" | "account" | "club" | "server";
    }
  | {
      /** Explicit action on a patron's own private card. */
      readonly name: "wish";
      readonly wishlistId: string;
    }
  | {
      /** A short-lived handle only the patron's library can open. */
      readonly name: "detail";
      /** Answer an existing card with its price or ownership only. */
      readonly pricing?: true;
      readonly workId: string;
    }
  | {
      /** A public show, episode or episode page. */
      readonly name: "podcast";
      readonly show: number;
      readonly episode?: string;
      readonly after?: string;
    }
  | {
      /** A pricing-only request from a complete single book card. */
      readonly name: "check";
      /** A public work or the shared credit of a linked library result. */
      readonly work: string | { readonly key: string };
    }
  | {
      /** Resolve a shared title for the person who pressed the control. */
      readonly name: "price";
      /** A short normalized title and a digest of the full title and author. */
      readonly key: string;
    }
  | {
      /** See how a recommended book goes with oneself. */
      readonly name: "suits";
      /** Its work id in the global catalog. */
      readonly work: string;
    }
  | {
      /** Nominate a recommended book. */
      readonly name: "nominate";
      /** Its work id in the global catalog. */
      readonly work: string;
    }
  | {
      /** Pick a book. */
      readonly name: "pick";
      /** The nomination. */
      readonly book: number;
    };

/** What every command and button carries. */
export interface Origin {
  /** The application it was sent to. */
  readonly application: string;
  /** The token that answers this interaction for 15 minutes. A credential. */
  readonly token: string;
  /** Who did it. */
  readonly user: DiscordUser;
  /** Whether it was sent in this person's own direct messages with the bot. */
  readonly direct: boolean;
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
      /** A bounded projection of the original signed message. */
      readonly source?: Source;
    }
  | {
      /** Someone is typing. */
      readonly kind: "suggest";
      /** Who and where. */
      readonly origin: Origin;
      /** What they typed so far. */
      readonly suggest: Suggest;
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
    return user === undefined
      ? undefined
      : { application, token, user, direct: json["context"] === BOT_DM };
  }
  const channel = json["channel_id"];
  if (!isSnowflake(guild) || !isSnowflake(channel) || !isObject(member)) return undefined;
  const user = parseUser(member["user"]);
  if (user === undefined) return undefined;
  // Discord enforces the server's command permissions. Check only the bot's
  // own channel capabilities when deciding what it can send.
  const ours = parsePermissions(json["app_permissions"]);
  const may = (bits: bigint): boolean =>
    ours !== undefined && ((ours & ADMINISTRATOR) !== 0n || (ours & bits) === bits);
  const canPost = may(POSTING);
  const canPoll = may(POLLS);
  const owners = json["authorizing_integration_owners"];
  const installed = isObject(owners) && owners[SERVER_INSTALLED] === guild;
  const server = { guild, channel, canPost, canPoll, installed };
  return { application, token, user, direct: false, server };
}

/**
 * One option of a command.
 *
 * @param data - The command's data.
 * @param name - Option name.
 * @returns The first option with that name, or undefined.
 */
function find(data: Record<string, unknown>, name: string): Record<string, unknown> | undefined {
  const options: unknown = data["options"];
  if (!Array.isArray(options)) return undefined;
  return (options as unknown[]).filter(isObject).find((entry) => entry["name"] === name);
}

/**
 * The text of one string option of a command.
 *
 * @param data - The command's data.
 * @param name - Option name.
 * @returns Its trimmed text, or undefined when absent or empty.
 */
function option(data: Record<string, unknown>, name: string): string | undefined {
  const value = find(data, name)?.["value"];
  const text = typeof value === "string" ? value.trim() : "";
  return text === "" ? undefined : text;
}

/**
 * Whether a value is a number of days a poll may run.
 *
 * @param value - Candidate.
 * @returns True for a whole number from 1 to {@link MAX_POLL_DAYS}.
 */
function isDays(value: unknown): value is number {
  return Number.isInteger(value) && Number(value) >= 1 && Number(value) <= MAX_POLL_DAYS;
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
    case "book":
    case "series":
    case "recommend":
    case "podcasts":
    case "nominations":
    case "picks": {
      // Reject unknown, repeated or malformed options before picking a source
      // or audience. In particular, never downgrade a malformed private flag.
      const options = data["options"] === undefined ? [] : data["options"];
      if (!Array.isArray(options)) return undefined;
      let query: string | undefined;
      let scope: "library" | "global" | undefined;
      let kind: "show" | "episode" | undefined;
      let hidden: boolean | undefined;
      for (const field of options as unknown[]) {
        if (!isObject(field)) return undefined;
        const value = field["value"];
        if (
          field["name"] === "private" &&
          hidden === undefined &&
          field["type"] === 5 &&
          typeof value === "boolean"
        )
          hidden = value;
        else if (
          field["name"] === "query" &&
          name !== "nominations" &&
          name !== "picks" &&
          query === undefined &&
          typeof value === "string" &&
          value.trim()
        )
          query = value.trim().slice(0, queryLimit(name));
        else if (
          field["name"] === "scope" &&
          field["type"] === 3 &&
          (name === "book" || name === "series" || name === "recommend") &&
          !scope &&
          (value === "global" || value === "library")
        )
          scope = value;
        else if (
          field["name"] === "kind" &&
          name === "podcasts" &&
          !kind &&
          (value === "show" || value === "episode")
        )
          kind = value;
        else return undefined;
      }
      const audience = hidden ? { private: true } : {};
      if (name === "picks" || name === "nominations") return { name, ...audience };
      const source = scope ? { scope } : {};
      if (name === "recommend")
        return { name, ...(query ? { query } : {}), ...source, ...audience };
      if (!query) return undefined;
      if (name === "book" || name === "series") return { name, query, ...source, ...audience };
      return { name, query, kind: kind ?? "show", ...audience };
    }
    case "taste": {
      const clubs = option(data, "clubs");
      return clubs === "on" || clubs === "off" ? { name, clubs: clubs === "on" } : undefined;
    }
    case "nominate":
    case "withdraw": {
      const book = option(data, "book")?.slice(0, MAX_QUERY);
      if (book === undefined) return undefined;
      if (name === "withdraw") return { name, book };
      return { name, book, author: option(data, "author")?.slice(0, MAX_QUERY) };
    }
    case "vote": {
      const days = find(data, "days")?.["value"] ?? DEFAULT_POLL_DAYS;
      return isDays(days) ? { name, days } : undefined;
    }
    default: {
      const bare = BARE.find((one) => one === name);
      if (bare !== undefined) return { name: bare };
      const club = BARE_CLUB.find((one) => one === name);
      return club === undefined ? undefined : { name: club };
    }
  }
}

/**
 * Reads the option a person is typing.
 *
 * @param data - The interaction's data.
 * @returns The command and the text, or undefined when nothing is suggested
 *   for it.
 */
function parseSuggest(data: Record<string, unknown>): Suggest | undefined {
  const name = data["name"];
  if (name !== "nominate" && name !== "withdraw") return undefined;
  const typing = find(data, "book");
  if (typing?.["focused"] !== true || typeof typing["value"] !== "string") return undefined;
  return { name, text: typing["value"].trim().slice(0, MAX_QUERY) };
}

/**
 * Reads which nominations were chosen in a menu.
 *
 * @param data - The interaction's data.
 * @returns Their numbers, each once, or undefined when there are none, too
 *   many, or something else among them.
 */
function parseChosen(data: Record<string, unknown>): number[] | undefined {
  const values: unknown = data["values"];
  if (!Array.isArray(values) || values.length === 0 || values.length > MAX_CHOSEN) return undefined;
  const chosen: number[] = [];
  for (const value of values as unknown[]) {
    if (typeof value !== "string" || !/^[1-9][0-9]{0,14}$/.test(value)) return undefined;
    chosen.push(Number(value));
  }
  return new Set(chosen).size === chosen.length ? chosen : undefined;
}

/** Shape shared by the library's short-lived, purpose-bound selections. */
export function isSelection(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9_-]{44,91}$/.test(value);
}

/**
 * Reads a button or a menu.
 *
 * @param data - The interaction's data.
 * @returns The button, or undefined for one this Worker does not know.
 */
function parseButton(data: Record<string, unknown>): Button | undefined {
  const id = data["custom_id"];
  if (typeof id !== "string" || id.length > 100) return undefined;
  const values = data["values"];
  const chosen =
    Array.isArray(values) && values.length === 1 && typeof values[0] === "string"
      ? String(values[0])
      : "";
  if (id === "personal") return { name: "personal" };
  if (id === "propose") return { name: "propose" };
  if (/^volumes:(?:0|5|10|15|20)$/.test(id))
    return { name: "volumes", offset: Number(id.slice("volumes:".length)) };
  if (id === "help") {
    switch (chosen) {
      case "books":
      case "podcasts":
      case "account":
      case "club":
      case "server":
        return { name: "help", topic: chosen };
      default:
        return undefined;
    }
  }
  if (id.startsWith("form:")) {
    const form = id.slice(5);
    return form === "book" || form === "series" || form === "podcasts" || form === "recommend"
      ? { name: "form", form }
      : undefined;
  }
  if (id.startsWith("wish:")) {
    const wishlistId = id.slice(5);
    return data["component_type"] === 2 && values === undefined && isSelection(wishlistId)
      ? { name: "wish", wishlistId }
      : undefined;
  }
  if (id === "ld" || id.startsWith("ld:")) {
    const workId = id === "ld" ? chosen : id.slice(3);
    return isSelection(workId) ? { name: "detail", workId } : undefined;
  }
  if (id.startsWith("check:")) {
    const value = id.slice(6);
    if (isWorkId(value)) return { name: "check", work: value };
    if (isSelection(value)) return { name: "detail", workId: value, pricing: true };
  }
  if (id === "price" || id.startsWith("price:") || id.startsWith("check:")) {
    const key = id === "price" ? chosen : id.slice(6);
    return key.length <= 94 && /^[a-zA-Z0-9_-]{16}:[\p{L}\p{M}\p{N} ]{1,77}$/u.test(key)
      ? id.startsWith("check:")
        ? { name: "check", work: { key } }
        : { name: "price", key }
      : undefined;
  }
  if (id.startsWith("details:")) {
    const work = id.slice(8);
    return isWorkId(work) ? { name: "suits", work } : undefined;
  }
  if (
    id === "podcast" ||
    id.startsWith("show:") ||
    id.startsWith("episode:") ||
    id.startsWith("episodes:")
  ) {
    const [action, raw, key, extra] = (id === "podcast" ? chosen : id).split(":");
    const show = Number(raw);
    if (!raw || !/^[1-9][0-9]{0,14}$/.test(raw) || extra !== undefined) return undefined;
    if (action === "show" && key === undefined) return { name: "podcast", show };
    if (id === "podcast" && action === "episode" && key && /^a-[1-9][0-9]{0,14}$/.test(key))
      return { name: "podcast", show, episode: key };
    if (!key || !/^[0-9a-f]{16}$/.test(key)) return undefined;
    if (action === "episode") return { name: "podcast", show, episode: key };
    if (action === "episodes" && id !== "podcast") return { name: "podcast", show, after: key };
    return undefined;
  }
  if (id === "cancel" || id === "clearclub") return { name: id };
  if (id === "pick") {
    const [book, more] = parseChosen(data) ?? [];
    return book === undefined || more !== undefined ? undefined : { name: "pick", book };
  }
  if (id === "suits") {
    return isWorkId(chosen) ? { name: id, work: chosen } : undefined;
  }
  const [name, rest, extra] = id.split(":");
  if (rest === undefined || extra !== undefined) return undefined;
  if (name === "nominate") return isWorkId(rest) ? { name, work: rest } : undefined;
  if (name === "vote") {
    const days = /^[1-9][0-9]?$/.test(rest) ? Number(rest) : 0;
    const books = parseChosen(data);
    return isDays(days) && books !== undefined ? { name, days, books } : undefined;
  }
  if (name !== "link" && name !== "pair") return undefined;
  return isBase64Url(rest, 32) ? { name, codeHash: rest } : undefined;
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
    const source = sourceOf(json["message"], origin.application);
    return button === undefined
      ? undefined
      : { kind: "button", origin, button, ...(source ? { source } : {}) };
  }
  if (json["type"] === 4) {
    const suggest = parseSuggest(data);
    return suggest === undefined ? undefined : { kind: "suggest", origin, suggest };
  }
  if (json["type"] === 5) {
    const fields = data["components"];
    if (!Array.isArray(fields) || fields.length < 1 || fields.length > 2) return undefined;
    const row: unknown = fields[0];
    if (!isObject(row) || row["type"] !== 18) return undefined;
    const input = row["component"];
    if (!isObject(input)) return undefined;
    const prompt = data["custom_id"];
    const selection = (entry: unknown, id: string) => {
      if (!isObject(entry) || entry["type"] !== 18) return undefined;
      const box = entry["component"];
      if (!isObject(box) || box["type"] !== 3 || box["custom_id"] !== id) return undefined;
      const values = box["values"];
      return Array.isArray(values) && values.length === 1 && typeof values[0] === "string"
        ? String(values[0])
        : undefined;
    };
    if (prompt === "confirm:nominate" && fields.length === 1) {
      const work = selection(row, "work");
      if (!isWorkId(work)) return undefined;
      return {
        kind: "command",
        origin,
        command: { name: "nominate", book: work, author: undefined },
      };
    }
    if (input["type"] !== 4 || input["custom_id"] !== "query") return undefined;
    const option = selection(fields[1], "kind");
    if (fields.length === 2 && option === undefined) return undefined;
    const value = input["value"];
    if (typeof prompt !== "string" || !prompt.startsWith("prompt:")) return undefined;
    const name = prompt.slice("prompt:".length);
    if (typeof value !== "string" || !value.trim() || value.length > queryLimit(name))
      return undefined;
    const query = value.trim();
    switch (name) {
      case "series":
      case "recommend":
      case "book":
        if (
          option !== undefined &&
          !(name === "book" && option === "default") &&
          option !== "global" &&
          option !== "library"
        )
          return undefined;
        return {
          kind: "command",
          origin,
          command: {
            name,
            query,
            ...(option && option !== "default" ? { scope: option } : {}),
          },
        };
      case "podcasts":
        if (option !== undefined && option !== "episode" && option !== "show") return undefined;
        return {
          kind: "command",
          origin,
          command: { name: "podcasts", kind: option ?? "show", query },
        };
    }
  }
  return undefined;
}
