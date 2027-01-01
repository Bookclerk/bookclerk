// The bot's messages. Every word a library or a person supplied passes
// through `plain`, so it can only ever show up as plain text: no links, no
// mentions, no formatting, no second line.

import { MAX_DESCRIPTION, type BookDetails, type SearchResult } from "./catalog.ts";
import { MAX_NOMINATIONS, MAX_PER_PERSON, MAX_POLL, MIN_POLL } from "./clubs.ts";
import type { ClubBook, Nomination, PastPick, Round } from "./clubs.ts";
import type { Tally } from "./discord.ts";
import type { AnswerRefusal, Book, BookList, CodeKind, Price, Suits } from "./frames.ts";

/** Longest message Discord accepts, in characters. */
export const MAX_CONTENT = 2000;

/** Message flag: only the person who used the command sees it. */
export const EPHEMERAL = 64;

/** Message flag: Discord adds no link previews. */
export const SUPPRESS_EMBEDS = 4;

/** The website. */
const SITE = "https://bookclerk.app";

/**
 * A last line in small print that links to the website. The angle brackets
 * keep Discord from adding a preview, also under a message with cards.
 *
 * @param before - What it says before the link.
 * @param after - What it says after it.
 * @returns The line, with the break before it.
 */
function smallPrint(before: string, after: string): string {
  return `\n-# ${before}[Bookclerk](<${SITE}>)${after}`;
}

/** A button under a message. */
interface ButtonComponent {
  /** Component type: button. */
  readonly type: 2;
  /** 1 primary, 2 secondary, 4 destructive. */
  readonly style: 1 | 2 | 4;
  /** What it says. */
  readonly label: string;
  /** What Discord sends back when it is pressed. */
  readonly custom_id: string;
}

/** A button that opens a page. Discord tells the bot nothing about it. */
interface LinkComponent {
  /** Component type: button. */
  readonly type: 2;
  /** A link. */
  readonly style: 5;
  /** What it says. */
  readonly label: string;
  /** The page. */
  readonly url: string;
}

/** A menu under a message. */
interface MenuComponent {
  /** Component type: a menu with fixed entries. */
  readonly type: 3;
  /** What Discord sends back when something was chosen. */
  readonly custom_id: string;
  /** What it says before. */
  readonly placeholder: string;
  /** Fewest entries to choose. */
  readonly min_values: number;
  /** Most entries to choose. */
  readonly max_values: number;
  /** The entries, 1 to 25. */
  readonly options: readonly {
    /** What the entry says, at most 100 characters. */
    readonly label: string;
    /** What it stands for. */
    readonly value: string;
    /** A second line. */
    readonly description?: string;
  }[];
}

/** A poll, as it is created. */
interface Poll {
  /** What it asks. */
  readonly question: { /** At most 300 characters. */ readonly text: string };
  /** The answers, at most {@link MAX_POLL}. */
  readonly answers: readonly {
    /** What the answer shows. */
    readonly poll_media: { /** At most {@link MAX_ANSWER} characters. */ readonly text: string };
  }[];
  /** How long it runs, in hours. */
  readonly duration: number;
  /** Whether a person may choose several. */
  readonly allow_multiselect: boolean;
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
    /** The row's buttons, or its one menu. */
    readonly components: readonly (ButtonComponent | LinkComponent | MenuComponent)[];
  }[];
  /** A poll under the text. Only a new message can have one. */
  readonly poll?: Poll;
}

/** A library as the person sees it in a list. */
export interface ListedLibrary {
  /** Its name. */
  readonly name: string;
}

/**
 * Outside text in one line, for a place where Discord reads no formatting.
 *
 * @param text - Untrusted text.
 * @param max - Longest result, in UTF-16 code units.
 * @returns The text without control characters, cut between characters.
 */
export function oneLine(text: string, max: number): string {
  const line = text.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
  if (line.length <= max) return line;
  let cut = "";
  for (const char of line) {
    if (cut.length + char.length > max - 1) break;
    cut += char;
  }
  return `${cut.trimEnd()}…`;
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

/**
 * A private search of the catalog in its own order, without club buttons.
 *
 * @param result - Books, or why they could not be fetched.
 * @returns The replacement for the deferred message.
 */
export function catalogMessage(result: SearchResult): Message {
  switch (result) {
    case "limited":
      return message(TEXT.searchLimited);
    case "invalid":
      return message(TEXT.invalidSearch);
    case "unavailable":
      return message(TEXT.searchUnavailable);
    default: {
      const books = result.books.map(({ title, authors }) => ({
        title,
        authors: authors === "" ? [] : [authors],
      }));
      return booksMessage(
        "search",
        result.titlesOnly ? "Global catalog (titles only)" : "Global catalog",
        { books, more: 0 },
      );
    }
  }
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
      ? `Link your Discord account to **${name}**?\nThat library will see your Discord name and what you ask the bot there. In servers where you use the bot, your taste may help choose books, never with your name; \`/taste\` turns that off. Go on only if you got this code from Bookclerk yourself.`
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

/**
 * A button that opens Discord's page for adding the bot.
 *
 * @param application - The Discord application's id.
 * @returns The message, for the person who asked.
 */
export function addBotMessage(application: string): Message {
  const url = `https://discord.com/oauth2/authorize?client_id=${application}`;
  return {
    ...message(TEXT.addBot, EPHEMERAL),
    components: [{ type: 1, components: [{ type: 2, style: 5, label: "Add Bookclerk", url }] }],
  };
}

/** The bot's fixed sentences. */
export const TEXT = {
  noLink:
    "Your Discord account is not linked to a library. In Bookclerk, open Connected services, choose Link Discord, and type the code here with `/link`." +
    smallPrint("No library yet? ", " is one for audiobooks that you run yourself."),
  badCode:
    "That code is not valid or has run out. Codes work once, for 10 minutes. Get a new one in Bookclerk.",
  serverCode: "That code pairs a server. Use it with `/pair` in the channel for new books.",
  patronCode: "That code links a person. Use it with `/link`.",
  tooManyTries: "Too many tries. Wait a minute, then try again.",
  commandUnavailable: "I couldn't check the command limit. Try again later.",
  linkPending:
    "Your library link is still being confirmed. Try again shortly, or choose Global catalog.",
  linkChanged: "Your library link changed while I was waiting. Check `/libraries` and try again.",
  searchUnavailable: "I couldn't complete that search right now. Try again later.",
  searchLimited: "The catalog search limit has been reached. Try again later.",
  invalidSearch: "Check the search words or book identifier and try again.",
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
  tasteOn:
    "Your taste may help choose books in servers where you use the bot. Nobody is told that it did.",
  tasteOff: "Your taste no longer counts in any server.",
  forgotten: "Done. The bot has deleted everything it kept about you.",
  asking: "Asking the library…",
  cancelled: "Nothing was changed.",
  replaced: "Nothing was changed: a newer code was confirmed.",
  offline: "That library is offline right now. Try again later.",
  silent: "That library did not answer. Try again later.",
  busy: "That library is busy. Try again in a moment.",
  unknown: "The bot does not know that command. It may have changed; try `/help`.",
  addBot:
    "Add Bookclerk to a server you manage, or to your own account to use it anywhere on Discord.",
  help:
    [
      "Search for books with or without a Bookclerk library.",
      "`/link` links your account with a code from Bookclerk",
      "`/search` looks in your linked library, or the global catalog if you have none. Choose `scope:global` to search the catalog anytime",
      "`/recommend` shows books picked for you, or books for a theme such as `cozy mystery`",
      "`/libraries` and `/default` list your libraries and choose one",
      "`/taste` chooses whether your taste helps clubs choose books",
      "`/unlink` ends a link, `/forget` deletes everything the bot keeps about you",
      "`/pair` and `/unpair` choose where a server's new books are posted",
      "`/nominate`, `/nominations` and `/withdraw` fill a server's list for its next read",
      "`/vote` and `/pick` settle it, `/picks` shows earlier ones",
      "`/addbot` adds the bot to another server, or to your account",
    ].join("\n") + smallPrint("", " is a free audiobook library that you run yourself."),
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

/** Longest answer in a poll. */
export const MAX_ANSWER = 55;

/** Longest entry of a menu, and longest second line of one. */
const MAX_LABEL = 100;

/** Most books `/picks` lists, so that their lines always fit in a message. */
const PICKS_SHOWN = 15;

/**
 * A book in one line, for a place where Discord reads no formatting.
 *
 * @param book - The book.
 * @param max - Longest result.
 * @returns Its title, and its authors when they fit after it.
 */
export function bookLabel(book: Pick<ClubBook, "title" | "authors">, max: number): string {
  const title = oneLine(book.title, max);
  const room = max - title.length - " by ".length;
  // A name cut to a few letters says nothing.
  return book.authors === "" || room < Math.min(12, book.authors.length)
    ? title
    : `${title} by ${oneLine(book.authors, room)}`;
}

/**
 * A book as an answer of a poll.
 *
 * @param book - The book.
 * @returns At most {@link MAX_ANSWER} characters.
 */
export function pollAnswer(book: Nomination): string {
  return bookLabel(book, MAX_ANSWER);
}

/**
 * A book in the text of a message.
 *
 * @param book - The book.
 * @returns Safe text.
 */
function named(book: Pick<ClubBook, "title" | "authors">): string {
  const by = book.authors === "" ? "" : ` by ${plain(book.authors, 60)}`;
  return `**${plain(book.title, 100)}**${by}`;
}

/**
 * A menu of books.
 *
 * @param id - What it sends back.
 * @param placeholder - What it says before.
 * @param books - The books, 1 to 25.
 * @param choose - Fewest and most to choose.
 * @returns The rows of the message.
 */
function menu(
  id: string,
  placeholder: string,
  books: readonly Nomination[],
  choose: readonly [number, number],
): Message["components"] {
  const options = books.map((book) => {
    const authors = oneLine(book.authors, MAX_LABEL);
    return {
      label: oneLine(book.title, MAX_LABEL),
      value: String(book.id),
      ...(authors === "" ? {} : { description: authors }),
    };
  });
  const [min_values, max_values] = choose;
  const component = {
    type: 3,
    custom_id: id,
    placeholder,
    min_values,
    max_values,
    options,
  } as const;
  return [{ type: 1, components: [component] }];
}

/**
 * Says that a book was nominated, for everyone.
 *
 * @param book - The book.
 * @param count - How many are on the list now.
 * @param pickedAt - When the server picked it before, Unix milliseconds.
 * @returns The message.
 */
export function nominatedMessage(book: ClubBook, count: number, pickedAt?: number): Message {
  const list =
    count === 1 ? "It is the first on the list." : `${String(count)} books are on the list.`;
  const before = pickedAt === undefined ? "" : ` This server picked it before, ${date(pickedAt)}.`;
  return message(`Nominated ${named(book)}. ${list}${before}`);
}

/**
 * A day, which Discord shows in each reader's own language.
 *
 * @param time - Unix milliseconds.
 * @returns Discord's Markdown for it.
 */
function date(time: number): string {
  return `<t:${String(Math.floor(time / 1000))}:D>`;
}

/**
 * Lines of text, cut to what one message holds.
 *
 * @param heading - Safe text.
 * @param lines - Safe lines.
 * @param max - Most characters.
 * @returns The text, at most `max` characters.
 */
function listText(heading: string, lines: readonly string[], max = MAX_CONTENT): string {
  let text = heading;
  for (const [at, line] of lines.entries()) {
    // Leaves room for the closing line.
    if (text.length + line.length + 1 > max - 40)
      return `${text}\nand ${String(lines.length - at)} more`;
    text += `\n${line}`;
  }
  return text;
}

/**
 * The books on a server's list.
 *
 * @param round - Where the round stands.
 * @returns The message, for the person who asked.
 */
export function nominationsMessage(round: Round): Message {
  if (round.nominations.length === 0) return message(CLUB_TEXT.empty, EPHEMERAL);
  const heading = round.voting
    ? "The vote is on, between these books:"
    : `Nominated so far (${String(round.nominations.length)} of at most ${String(MAX_NOMINATIONS)}):`;
  const lines = round.nominations.map((book) => `- ${named(book)}`);
  if (round.waiting.length > 0)
    lines.push(`${String(round.waiting.length)} more wait for the next round.`);
  return message(listText(heading, lines), EPHEMERAL);
}

/**
 * What a server picked before.
 *
 * @param picks - The picks, newest first.
 * @returns The message, for the person who asked.
 */
export function picksMessage(picks: readonly PastPick[]): Message {
  if (picks.length === 0) return message(CLUB_TEXT.noPicks, EPHEMERAL);
  const heading = picks.length > PICKS_SHOWN ? "This server's latest picks" : "This server's picks";
  const lines = picks
    .slice(0, PICKS_SHOWN)
    .map((book) => `- ${named(book)}, ${date(book.pickedAt)}`);
  return message(listText(heading, lines), EPHEMERAL);
}

/**
 * Asks which books go in the poll.
 *
 * @param books - The list, more than {@link MAX_POLL}.
 * @param days - How long the poll will run.
 * @returns The message, for the manager who asked.
 */
export function voteMessage(books: readonly Nomination[], days: number): Message {
  const content = `A poll holds at most ${String(MAX_POLL)} of the ${String(books.length)} books. Choose which. The others wait for the next round.`;
  return {
    ...message(content, EPHEMERAL),
    components: menu(`vote:${String(days)}`, "Choose the books", books, [MIN_POLL, MAX_POLL]),
  };
}

/**
 * The shortlist with its poll, for everyone.
 *
 * @param books - The poll's books, {@link MIN_POLL} to {@link MAX_POLL}.
 * @param days - How long it runs.
 * @returns The message.
 */
export function pollMessage(books: readonly Nomination[], days: number): Message {
  const lines = books.map((book) => `- ${named(book)}`);
  return {
    ...message(listText("Nominations are closed. The shortlist:", lines)),
    poll: {
      question: { text: "What should we read next?" },
      answers: books.map((book) => ({ poll_media: { text: pollAnswer(book) } })),
      duration: days * 24,
      allow_multiselect: false,
    },
  };
}

/**
 * How a vote stands, in a sentence.
 *
 * @param books - The poll's books.
 * @param tally - Their votes.
 * @returns Safe text.
 */
function standing(books: readonly Nomination[], tally: Tally): string {
  const most = Math.max(...tally.votes);
  const state = tally.final ? "The poll has ended." : "The poll is still open.";
  if (most <= 0) return `${state} Nobody has voted.`;
  const first = books.filter((_, at) => tally.votes[at] === most);
  const votes = most === 1 ? "1 vote" : `${String(most)} votes`;
  const [leader, second] = first;
  if (leader !== undefined && second === undefined)
    return `${state} ${named(leader)} has the most, with ${votes}.`;
  return listText(
    `${state} ${String(first.length)} books are level, with ${votes} each:`,
    first.map((book) => `- ${named(book)}`),
    MAX_CONTENT - 100,
  );
}

/**
 * Lets a manager settle the round.
 *
 * @param books - The list.
 * @param tally - Its votes, in the same order; undefined when there is no
 *   poll or it could not be read.
 * @returns The message, for the manager who asked.
 */
export function pickMessage(books: readonly Nomination[], tally?: Tally): Message {
  const state = tally === undefined ? CLUB_TEXT.noTally : standing(books, tally);
  // The book with the most votes comes first in the menu.
  const order = books
    .map((book, at) => ({ book, votes: tally?.votes[at] ?? 0 }))
    .toSorted((a, b) => b.votes - a.votes)
    .map((entry) => entry.book);
  return {
    ...message(`${state}\nYour choice is announced here and ends the round.`, EPHEMERAL),
    components: menu("pick", "Choose the next read", order, [1, 1]),
  };
}

/**
 * Announces a server's next read, for everyone.
 *
 * @param book - The book.
 * @returns The message.
 */
export function pickedMessage(book: PastPick): Message {
  return message(`The next read is ${named(book)}. Nominations are open again.`);
}

/**
 * Asks whether to delete everything kept for a server's club.
 *
 * @returns The message, with buttons.
 */
export function clearMessage(): Message {
  return {
    ...message(CLUB_TEXT.clear, EPHEMERAL),
    components: [
      {
        type: 1,
        components: [
          { type: 2, style: 4, label: "Delete", custom_id: "clearclub" },
          { type: 2, style: 2, label: "Cancel", custom_id: "cancel" },
        ],
      },
    ],
  };
}

/** A recommended book. */
export interface Recommended {
  /** The book. */
  readonly book: ClubBook & { /** Its catalog id. */ readonly work: string };
  /** What is known about it. */
  readonly details: BookDetails | undefined;
}

/** Most genres named on a card. */
const GENRES_SHOWN = 3;

/** Longest genre worth naming; longer ones are library subject headings. */
const MAX_GENRE = 30;

/**
 * A menu to see how one of the books goes with whoever opens it.
 *
 * @param books - The books, 1 to 5.
 * @returns The row of the message.
 */
function suitsMenu(books: readonly Recommended["book"][]): Message["components"][number] {
  const component = {
    type: 3,
    custom_id: "suits",
    placeholder: "See how one suits you, only for your eyes",
    min_values: 1,
    max_values: 1,
    options: books.map(({ work, title }, at) => ({
      label: oneLine(`${String(at + 1)}. ${title}`, MAX_LABEL),
      value: work,
    })),
  } as const;
  return { type: 1, components: [component] };
}

/** Longest address of a link, so that two of them always fit in a message. */
const MAX_LINK = 600;

/**
 * A link a person can press, with the server it leads to as its text.
 *
 * @param url - An address of {@link isLink}'s shape.
 * @param label - Safe text before the server's name.
 * @returns Discord's Markdown for it.
 */
function link(url: string, label: string): string {
  const target = url.replaceAll("(", "%28").replaceAll(")", "%29");
  const text = label + plain(new URL(url).host, 60);
  return target.length > MAX_LINK ? text : `[${text}](<${target}>)`;
}

/**
 * A price in words.
 *
 * @param price - The price.
 * @returns Such as `$12.99 at www.audible.com`, with a link when known.
 */
function priceText(price: Price): string {
  const { amount, currency, url } = price;
  // Any three capitals are a currency to `Intl`; unknown ones get 2 digits.
  const format = new Intl.NumberFormat("en-US", { style: "currency", currency });
  const digits = format.resolvedOptions().maximumFractionDigits ?? 2;
  const text = amount === 0 ? "free" : plain(format.format(amount / 10 ** digits), 40);
  return url === undefined ? text : `${text} at ${link(url, "")}`;
}

/**
 * How a book goes with the person who asked.
 *
 * @param library - Their library's name.
 * @param book - The book.
 * @param suits - What the library said.
 * @returns The message, for them alone.
 */
export function suitsMessage(
  library: string,
  book: Pick<ClubBook, "title" | "authors">,
  suits: Suits,
): Message {
  const { percent, held, price, sample } = suits;
  const name = `**${plain(library, 80)}**`;
  const lines = [
    named(book),
    percent === undefined
      ? `${name} can't tell yet how it goes with your taste.`
      : `A ${String(percent)}% match with your taste, says ${name}.`,
    held ? "It is in your library." : "",
    price === undefined || held ? "" : `Lowest price: ${priceText(price)}`,
    sample === undefined ? "" : link(sample, "Hear a sample from "),
  ];
  return message(lines.filter((line) => line !== "").join("\n"));
}

/**
 * Books for a theme: a card for each, a menu to see how one suits the
 * reader, and in a server a button to nominate each.
 *
 * @param theme - What was asked for.
 * @param books - The books, 1 to 5.
 * @param show - What the message can have.
 * @param show.cards - Cards. Discord drops them without a word where the bot
 *   may not embed links, so the books are then named in the text.
 * @param show.buttons - Buttons to nominate the books.
 * @returns The message.
 */
export function themeMessage(
  theme: string,
  books: readonly Recommended[],
  show: { readonly cards: boolean; readonly buttons: boolean },
): Message {
  const cards = books.map(({ book, details }, at): Embed => {
    const genres = (details?.genres ?? [])
      .filter((genre) => genre.length <= MAX_GENRE)
      .slice(0, GENRES_SHOWN);
    const facts = [
      book.authors === "" ? "" : `by ${plain(book.authors, 60)}`,
      genres.map((genre) => plain(genre, MAX_GENRE)).join(", "),
      details?.audio === true ? "audiobook" : "",
    ].filter((part) => part !== "");
    const about = plain(details?.description ?? "", MAX_DESCRIPTION);
    const description = [facts.join(" · "), about].filter((line) => line !== "").join("\n");
    return {
      title: `${String(at + 1)}. ${plain(book.title, 90)}`,
      ...(description === "" ? {} : { description }),
      color: COLOR,
    };
  });
  const buttons = books.map(({ book }, at): ButtonComponent => ({
    type: 2,
    style: 2,
    label: `Nominate ${String(at + 1)}`,
    custom_id: `nominate:${book.work}`,
  }));
  const heading = `Books for **${plain(theme, 100)}**`;
  // Most people in a club have no library and first meet it here.
  const from = smallPrint("From ", ", the audiobook library you run yourself.");
  const lines = books.map(({ book }, at) => `${String(at + 1)}. ${named(book)}`);
  return {
    ...message((show.cards ? heading : listText(heading, lines, MAX_CONTENT - from.length)) + from),
    // As for new books: hiding link previews would hide the cards.
    ...(show.cards ? { flags: 0, embeds: cards } : {}),
    components: [
      ...(show.buttons ? [{ type: 1, components: buttons } as const] : []),
      suitsMenu(books.map((one) => one.book)),
    ],
  };
}

/** The fixed sentences of the club commands. */
export const CLUB_TEXT = {
  serverOnly: "Use this in a server that has added the bot.",
  needsAuthor:
    "I don't know that book. Choose one of the suggestions while you type, or give its title and its author.",
  unknownBook: "The catalog no longer has that book. Give its title and its author instead.",
  catalogAway:
    "The catalog can't be reached right now. Try again later, or give the book's title and its author.",
  unconfirmed: "I couldn't confirm that nomination. Check `/nominations` before trying again.",
  voting: "The vote is on. Nominations open again once the next read is picked.",
  full: `The list is full, with ${String(MAX_NOMINATIONS)} books. Someone has to withdraw one first.`,
  limit: `You have ${String(MAX_PER_PERSON)} books on the list, which is the most for one person. \`/withdraw\` one first.`,
  again: "That book is already on the list.",
  empty: "Nothing is nominated yet. `/nominate` adds a book.",
  withdrawn: "The book is off the list.",
  notYours: "No book you can take off the list matches. The books of a running vote stay.",
  running: "A poll is running already. `/pick` shows how it stands and ends the round.",
  tooFew: `A vote needs at least ${String(MIN_POLL)} books. \`/nominate\` adds one.`,
  cannotPoll: "I can't post a poll in this channel. Give me Create Polls here, then try again.",
  changed: "The list has changed since. Use the command again.",
  noTally: "I have no votes to count, so the choice is yours.",
  noTheme: "I can't look for books by theme right now. Try again later.",
  noDetails: "I can't look that book up right now. Try again later.",
  nothingFound: "I found no book for that. Try other words, or fewer.",
  noPicks: "This server has picked nothing yet.",
  clear: "Delete this server's nominations, its running vote and its past picks?",
  cleared: "Done. Everything the bot kept for this server's club is deleted.",
} as const;
