// The bot's slash commands, as Discord's "bulk overwrite global commands"
// call takes them. Every deploy registers them (scripts/setup.ts); nothing
// here calls Discord.

import { DEFAULT_POLL_DAYS, MAX_POLL_DAYS, MAX_QUERY, queryLimit } from "./interactions.ts";

/**
 * Where a command may be used. 0: servers, 1: direct messages with the bot,
 * 2: other direct messages, for someone who added the bot to their account.
 */
const ANYWHERE: readonly number[] = [0, 1, 2];

/** How the bot can be added. 0: to a server, 1: to a person's own account. */
const ANY_INSTALL: readonly number[] = [0, 1];

/** Only as a member of the server: these commands need the bot in its channel. */
const SERVER_INSTALL: readonly number[] = [0];

/** Servers only. */
const SERVERS: readonly number[] = [0];

/** The Manage Server permission, which Discord asks for by default. */
const MANAGE_SERVER = "32";

/** One option of a command. */
interface CommandOption {
  /** Option type: a string, whole number or boolean. */
  readonly type: 3 | 4 | 5;
  /** Its name. */
  readonly name: string;
  /** What it is, shown while typing. */
  readonly description: string;
  /** Whether it must be given. */
  readonly required: boolean;
  /** Longest text Discord lets a person type. */
  readonly max_length?: number;
  /** Smallest number. */
  readonly min_value?: number;
  /** Largest number. */
  readonly max_value?: number;
  /** Whether Discord asks the bot for suggestions while it is typed. */
  readonly autocomplete?: boolean;
  /** The only texts Discord lets a person choose. */
  readonly choices?: readonly {
    /** What the person sees. */
    readonly name: string;
    /** What the command gets. */
    readonly value: string;
  }[];
}

/** One slash command. */
export interface CommandDefinition {
  /** Command type: a slash command. */
  readonly type: 1;
  /** Its name. */
  readonly name: string;
  /** What it does, shown while typing. */
  readonly description: string;
  /** Its options. */
  readonly options?: readonly CommandOption[];
  /** Where it can be used. */
  readonly contexts: readonly number[];
  /** How the bot has to be added for it. */
  readonly integration_types: readonly number[];
  /** Who sees it in a server by default. */
  readonly default_member_permissions?: string;
}

/**
 * A string option.
 *
 * @param name - Its name.
 * @param description - What it is.
 * @param required - Whether it must be given.
 * @param maxLength - Longest accepted input, in UTF-16 code units.
 * @returns The option.
 */
function text(
  name: string,
  description: string,
  required: boolean,
  maxLength = MAX_QUERY,
): CommandOption {
  return { type: 3, name, description, required, max_length: maxLength };
}

/**
 * A string option with suggestions.
 *
 * @param name - Its name.
 * @param description - What it is.
 * @returns The option, which must be given.
 */
function suggested(name: string, description: string): CommandOption {
  return { ...text(name, description, true), autocomplete: true };
}

/**
 * A slash command.
 *
 * @param name - Its name.
 * @param description - What it does.
 * @param options - Its options.
 * @returns The command, usable anywhere.
 */
function command(
  name: string,
  description: string,
  ...options: CommandOption[]
): CommandDefinition {
  return {
    type: 1,
    name,
    description,
    options,
    contexts: ANYWHERE,
    integration_types: ANY_INSTALL,
  };
}

/**
 * Limits a command to servers the bot is a member of.
 *
 * @param definition - The command.
 * @returns The limited command.
 */
function server(definition: CommandDefinition): CommandDefinition {
  return { ...definition, contexts: SERVERS, integration_types: SERVER_INSTALL };
}

/**
 * Give sensitive commands a Discord permission default that each server can override.
 *
 * @param definition - The command.
 * @returns The limited command.
 */
function serverDefault(definition: CommandDefinition): CommandDefinition {
  return { ...server(definition), default_member_permissions: MANAGE_SERVER };
}

/** Discord fixes visibility on the first interaction response. */
const PRIVATE: CommandOption = {
  type: 5,
  name: "private",
  description: "Only you see this lookup. By default everyone here sees the result.",
  required: false,
};

/** Choose a source independently of who sees the response. */
function scope(description: string): CommandOption {
  return {
    type: 3,
    name: "scope",
    description,
    required: false,
    choices: [
      { name: "Global catalog", value: "global" },
      { name: "My library only", value: "library" },
    ],
  };
}

/** Every command. */
export const COMMANDS: readonly CommandDefinition[] = [
  command(
    "link",
    "Link your Discord account to your Bookclerk library",
    text("code", "The code Bookclerk shows under Connected services", true),
  ),
  command(
    "unlink",
    "End the link to a library",
    text("library", "Its name or number, if you linked more than one", false),
  ),
  command("libraries", "List the libraries you linked"),
  command(
    "default",
    "Choose the library your commands go to",
    text("library", "Its name, or its number in /libraries", true),
  ),
  command(
    "book",
    "Share one book from your linked library or the global catalog. Set private to show only you.",
    text("query", "Title, author, ISBN, ASIN or a plot you remember", true, queryLimit("book")),
    scope("Search your selected library if linked, otherwise the global catalog"),
    PRIVATE,
  ),
  command(
    "series",
    "Show one series and its books in reading order. Shared by default.",
    text("query", "Series name or a book in the series", true),
    scope("Search the global catalog by default, or only your linked library"),
    PRIVATE,
  ),
  command(
    "podcasts",
    "Share shows or episodes. Details open privately.",
    text("query", "A show, host or episode topic", true),
    {
      type: 3,
      name: "kind",
      description: "Look for shows or individual episodes",
      required: false,
      choices: [
        { name: "Shows", value: "show" },
        { name: "Episodes", value: "episode" },
      ],
    },
    PRIVATE,
  ),
  command(
    "recommend",
    "Share up to five books. Leave the query blank to share picks from your linked library.",
    text(
      "query",
      "Title, author, identifier, filters or plot description. Shared by default.",
      false,
      queryLimit("recommend"),
    ),
    scope(
      "Queries search the global catalog by default. Choose My library only for linked matches.",
    ),
    PRIVATE,
  ),
  command("taste", "Choose whether your library's knowledge of your taste helps clubs choose", {
    type: 3,
    name: "clubs",
    description: "Whether it counts, without your name, in servers where you use the bot",
    required: true,
    choices: [
      { name: "On", value: "on" },
      { name: "Off", value: "off" },
    ],
  }),
  command("forget", "Delete everything the bot keeps about you"),
  command("addbot", "Share the invite to add Bookclerk to a server or account"),
  command("help", "Show everyone how to get started. Help topics open privately"),
  serverDefault(
    command(
      "pair",
      "Post a library's new books in this channel",
      text("code", "The code from the Discord plugin's page in Bookclerk", true),
    ),
  ),
  serverDefault(command("unpair", "Stop posting a library's new books in this server")),
  server(
    command(
      "nominate",
      "Share a nomination for this server’s next read",
      suggested("book", "Type a title and choose the book. An ISBN or ASIN works too"),
      text("author", "Only for a book that is not suggested", false),
    ),
  ),
  server(command("nominations", "Show this server’s shortlist. Shared by default.", PRIVATE)),
  server(
    command(
      "withdraw",
      "Take back your nomination and announce its removal here",
      suggested("book", "The book to take off the list"),
    ),
  ),
  server(command("picks", "Show this server’s past picks. Shared by default.", PRIVATE)),
  serverDefault(
    command("vote", "Close nominations and start a poll", {
      type: 4,
      name: "days",
      description: `How many days it runs; ${String(DEFAULT_POLL_DAYS)} if you leave it out`,
      required: false,
      min_value: 1,
      max_value: MAX_POLL_DAYS,
    }),
  ),
  serverDefault(command("pick", "Choose this server's next read and end the round")),
  serverDefault(command("clearclub", "Delete this server's nominations and past picks")),
];
