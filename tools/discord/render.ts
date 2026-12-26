// The bot's messages. Every word a library or a person supplied passes
// through `plain`, so it can only ever show up as plain text: no links, no
// mentions, no formatting, no second line.

import type { AnswerRefusal, Book, BookList, CodeKind } from "./frames.ts";

/** Longest message Discord accepts, in characters. */
export const MAX_CONTENT = 2000;

/** Message flag: only the person who used the command sees it. */
export const EPHEMERAL = 64;

/** Message flag: Discord adds no link previews. */
export const SUPPRESS_EMBEDS = 4;

/** A button under a message. */
interface ButtonComponent {
  /** Component type: button. */
  readonly type: 2;
  /** 1 primary, 2 secondary. */
  readonly style: 1 | 2;
  /** What it says. */
  readonly label: string;
  /** What Discord sends back when it is pressed. */
  readonly custom_id: string;
}

/** One book of a post, as a card beside the text. */
export interface Embed {
  /** Its title, in Discord's Markdown. */
  readonly title: string;
  /** Who wrote and reads it, its series and length. */
  readonly description?: string;
  /** Colour of the card's edge. */
  readonly color: number;
  /** Its cover. */
  readonly thumbnail?: { /** Address of the picture. */ readonly url: string };
}

/** A message in Discord's shape. */
export interface Message {
  /** The text, in Discord's Markdown. */
  readonly content: string;
  /** Flag bits. */
  readonly flags: number;
  /** Nobody is ever mentioned. */
  readonly allowed_mentions: { /** Kinds of mention that notify. */ readonly parse: readonly [] };
  /** Cards under the text. */
  readonly embeds?: readonly Embed[];
  /** Buttons, in rows. Empty removes the buttons of an edited message. */
  readonly components: readonly {
    /** Component type: a row. */
    readonly type: 1;
    /** The row's buttons. */
    readonly components: readonly ButtonComponent[];
  }[];
}

/** A library as the person sees it in a list. */
export interface ListedLibrary {
  /** Its name. */
  readonly name: string;
}

/**
 * Makes outside text safe to put in a message: one line, cut to a length,
 * and with every ASCII punctuation character escaped, so Discord reads none
 * of it as a link, a mention or formatting.
 *
 * @param text - Untrusted text.
 * @param max - Most characters kept, before escaping.
 * @returns Text for a message's content.
 */
export function plain(text: string, max: number): string {
  const line = text.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
  const chars = [...line];
  const cut = chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : line;
  return cut.replaceAll(/[!-/:-@[-`{-~]/g, String.raw`\$&`);
}

/**
 * A message with fixed text.
 *
 * @param content - Text that is already safe.
 * @param flags - Extra flags.
 * @returns The message.
 */
export function message(content: string, flags = 0): Message {
  return {
    content,
    flags: flags | SUPPRESS_EMBEDS,
    allowed_mentions: { parse: [] },
    components: [],
  };
}

/**
 * One book as a list line.
 *
 * @param book - The book.
 * @returns The line, at most about 500 characters.
 */
function bookLine(book: Book): string {
  const by = book.authors.length === 0 ? "" : ` by ${plain(book.authors.join(", "), 80)}`;
  return `- **${plain(book.title, 120)}**${by}`;
}

/**
 * A heading and a list of books, cut to what one message holds.
 *
 * @param heading - Safe text.
 * @param list - The books.
 * @returns The text, at most {@link MAX_CONTENT} characters.
 */
function bookText(heading: string, list: BookList): string {
  const lines = [heading];
  let length = heading.length;
  let shown = 0;
  for (const book of list.books) {
    const line = bookLine(book);
    // Leaves room for the closing "and N more" line.
    if (length + line.length + 1 > MAX_CONTENT - 40) break;
    lines.push(line);
    length += line.length + 1;
    shown += 1;
  }
  const more = list.more + list.books.length - shown;
  if (more > 0) lines.push(`and ${String(more)} more`);
  return lines.join("\n");
}

/**
 * The answer to a search or a request for recommendations.
 *
 * @param kind - Which one.
 * @param library - The library's name.
 * @param list - The books.
 * @returns The message.
 */
export function booksMessage(
  kind: "search" | "recommend",
  library: string,
  list: BookList,
): Message {
  const name = plain(library, 80);
  if (list.books.length === 0)
    return message(
      kind === "search"
        ? `Nothing in **${name}** matches.`
        : `**${name}** has no recommendations for you yet.`,
    );
  return message(
    bookText(kind === "search" ? `Found in **${name}**` : `For you, from **${name}**`, list),
  );
}

/** Colour of the bot's cards. */
const COLOR = 0xb4_53_09;

/**
 * A running time in words.
 *
 * @param minutes - Whole minutes, at least one.
 * @returns Such as `11 h 22 min`.
 */
function duration(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return [hours > 0 ? `${String(hours)} h` : "", rest > 0 ? `${String(rest)} min` : ""]
    .filter((part) => part !== "")
    .join(" ");
}

/**
 * One book as a card. Its texts are bounded so that ten cards always fit in
 * the 6,000 characters Discord allows all cards of a message together, even
 * when every character had to be escaped.
 *
 * @param book - The book.
 * @returns The card.
 */
function bookCard(book: Book): Embed {
  const people = [
    book.authors.length === 0 ? "" : `by ${plain(book.authors.join(", "), 60)}`,
    book.narrators === undefined ? "" : `read by ${plain(book.narrators.join(", "), 60)}`,
  ];
  const facts = [
    book.series === undefined ? "" : plain(book.series, 50),
    book.minutes === undefined ? "" : duration(book.minutes),
  ];
  const description = [people, facts]
    .map((parts) => parts.filter((part) => part !== "").join(" · "))
    .filter((line) => line !== "")
    .join("\n");
  return {
    title: plain(book.title, 90),
    ...(description === "" ? {} : { description }),
    color: COLOR,
    ...(book.cover === undefined ? {} : { thumbnail: { url: book.cover } }),
  };
}

/**
 * The post about recently added books: a card for each.
 *
 * @param library - The library's name.
 * @param list - The books, at least one.
 * @returns The message.
 */
export function addedMessage(library: string, list: BookList): Message {
  const heading = `New in **${plain(library, 80)}**`;
  const more = list.more === 0 ? "" : `, and ${String(list.more)} more`;
  return {
    ...message(heading + more),
    // Hiding link previews would hide the cards too, and the text holds no
    // link that could have one.
    flags: 0,
    embeds: list.books.map(bookCard),
  };
}

/**
 * Asks a person to confirm a code before anything is linked.
 *
 * @param kind - What the code links.
 * @param library - The library's name.
 * @param codeHash - SHA-256 of the code.
 * @returns The message, with buttons.
 */
export function confirmMessage(kind: CodeKind, library: string, codeHash: string): Message {
  const name = plain(library, 80);
  const content =
    kind === "patron"
      ? `Link your Discord account to **${name}**?\nThat library will see your Discord name and what you ask the bot there. Go on only if you got this code from Bookclerk yourself.`
      : `Pair this server with **${name}**?\nIts new books will be posted in this channel.`;
  const button = kind === "patron" ? "link" : "pair";
  return {
    ...message(content, EPHEMERAL),
    components: [
      {
        type: 1,
        components: [
          {
            type: 2,
            style: 1,
            label: kind === "patron" ? "Link" : "Pair",
            custom_id: `${button}:${codeHash}`,
          },
          { type: 2, style: 2, label: "Cancel", custom_id: "cancel" },
        ],
      },
    ],
  };
}

/**
 * What a person sees once their code was accepted.
 *
 * @param kind - What the code linked.
 * @param library - The library's name.
 * @returns The message.
 */
export function linkedMessage(kind: CodeKind, library: string): Message {
  const name = plain(library, 80);
  return message(
    kind === "patron"
      ? `Your Discord account is linked to **${name}**. Try \`/search\`. \`/unlink\` ends it.`
      : `This server is paired with **${name}**. \`/unpair\` ends it.`,
  );
}

/**
 * The libraries a person linked, numbered.
 *
 * @param libraries - The libraries, the default first.
 * @returns The message.
 */
export function librariesMessage(libraries: readonly ListedLibrary[]): Message {
  if (libraries.length === 0) return message(TEXT.noLink, EPHEMERAL);
  const lines = libraries.map(
    (library, at) => `${String(at + 1)}. ${plain(library.name, 80)}${at === 0 ? " (default)" : ""}`,
  );
  return message(`Your linked libraries\n${lines.join("\n")}`, EPHEMERAL);
}

/** The bot's fixed sentences. */
export const TEXT = {
  noLink:
    "Your Discord account is not linked to a library. In Bookclerk, open Connected services, choose Link Discord, and type the code here with `/link`.",
  badCode:
    "That code is not valid or has run out. Codes work once, for 10 minutes. Get a new one in Bookclerk.",
  serverCode: "That code pairs a server. Use it with `/pair` in the channel for new books.",
  patronCode: "That code links a person. Use it with `/link`.",
  tooManyTries: "Too many tries. Wait a minute, then try again.",
  serverOnly: "Use this in the server channel where new books should be posted.",
  managersOnly: "Only someone with the Manage Server permission can do that.",
  cannotPost:
    "I can't post new books in this channel. Give me View Channel, Send Messages and Embed Links here, then try again.",
  tooManyServers:
    "That library already posts in as many servers as the bot allows. Disconnect one first.",
  alreadyPaired: "This server is already paired with a library. Use `/unpair` first.",
  notPaired: "This server is not paired with a library.",
  unpaired: "This server is no longer paired. Nothing more will be posted here.",
  tooManyLibraries: "You have linked as many libraries as the bot allows. `/unlink` one first.",
  whichLibrary: "No linked library has that name or number. `/libraries` lists yours.",
  forgotten: "Done. The bot has deleted everything it kept about you.",
  asking: "Asking the library…",
  cancelled: "Nothing was changed.",
  replaced: "Nothing was changed: a newer code was confirmed.",
  offline: "That library is offline right now. Try again later.",
  silent: "That library did not answer. Try again later.",
  busy: "That library is busy. Try again in a moment.",
  unknown: "The bot does not know that command. It may have changed; try `/help`.",
  help: [
    "Bookclerk brings your audiobook library to Discord.",
    "`/link` links your account with a code from Bookclerk",
    "`/search` finds books in your library",
    "`/recommend` shows books picked for you",
    "`/libraries` and `/default` list your libraries and choose one",
    "`/unlink` ends a link, `/forget` deletes everything the bot keeps about you",
    "`/pair` and `/unpair` choose where a server's new books are posted",
  ].join("\n"),
} as const;

/**
 * What a person sees when their library said no.
 *
 * @param reason - The library's reason.
 * @returns The message.
 */
export function refusedMessage(reason: AnswerRefusal): Message {
  switch (reason) {
    case "not_linked":
      return message(TEXT.noLink);
    case "not_allowed":
      return message("Your account in that library may not do this.");
    case "expired":
      return message(TEXT.badCode);
    case "failed":
      return message("Something went wrong in that library. Try again later.");
  }
}
