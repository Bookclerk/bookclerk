// The bot's messages. Every word a library or a person supplied passes
// through `plain`, so it can only ever show up as plain text: no links, no
// mentions, no formatting, no second line.

import type { BookDetails, SearchResult } from "./catalog.ts";
import { MAX_NOMINATIONS, MAX_PER_PERSON, MAX_POLL, MIN_POLL } from "./clubs.ts";
import type { ClubBook, Nomination, PastPick, Round } from "./clubs.ts";
import type { Tally } from "./discord.ts";
import {
  isCover,
  isOfferUrl,
  type AnswerRefusal,
  type Book,
  type BookList,
  type CodeKind,
} from "./frames.ts";
import { linkedBook, libraryResults, libraryDetail } from "./render-books.ts";
import { publicBook } from "./render-public.ts";
import {
  duration,
  EPHEMERAL,
  MAX_CONTENT,
  message,
  oneLine,
  plain,
  type Embed,
  type Message,
} from "./render-parts.ts";

export { detailMessage, themeMessage, type Recommended } from "./render-books.ts";
export { helpMessage, type HelpTopic } from "./render-help.ts";
export {
  COLOR,
  EPHEMERAL,
  MAX_CONTENT,
  SUPPRESS_EMBEDS,
  message,
  oneLine,
  plain,
  type ActionRow,
  type Embed,
  type Message,
} from "./render-parts.ts";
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

/** A library as the person sees it in a list. */
export interface ListedLibrary {
  /** Its name. */
  readonly name: string;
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
 * @param cards - Whether Discord permits embeds where the command ran.
 * @returns The message.
 */
export function booksMessage(
  kind: "search" | "recommend" | "detail",
  library: string,
  list: BookList,
  cards = true,
): Message {
  if (kind === "detail") {
    const [book] = list.books;
    return book === undefined
      ? message("This book is no longer available in your library.")
      : libraryDetail(library, book, cards);
  }
  const name = plain(library, 80);
  if (list.books.length === 0)
    return message(
      kind === "search"
        ? `Nothing in **${name}** matches.`
        : `**${name}** has no recommendations for you yet.`,
    );
  if (kind === "search") {
    const first = list.books[0]!;
    return first.held || first.access
      ? libraryDetail(library, first, cards)
      : linkedBook(first, cards, { library });
  }
  const heading = `For you, from **${name}**`;
  return libraryResults(heading, list, cards, bookText(heading, list));
}

/**
 * A search of the catalog in its own order, without club buttons.
 *
 * @param result - Books, or why they could not be fetched.
 * @param details - Optional evidence for each catalog work.
 * @param cards - Whether Discord permits embeds here.
 * @returns The replacement for the deferred message.
 */
export function catalogMessage(
  result: SearchResult,
  details: ReadonlyMap<string, BookDetails> = new Map(),
  cards = true,
): Message {
  switch (result) {
    case "limited":
      return message(TEXT.searchLimited);
    case "invalid":
      return message(TEXT.invalidSearch);
    case "unavailable":
      return message(TEXT.searchUnavailable);
    default: {
      const name = result.titlesOnly ? "Global catalog (titles only)" : "Global catalog";
      if (result.books.length === 0) return message(`Nothing in **${plain(name, 80)}** matches.`);
      const book = result.books[0]!;
      const card = publicBook({ book, details: details.get(book.work) }, cards);
      return result.titlesOnly ? { ...card, content: "Titles only · " + card.content } : card;
    }
  }
}

/** Amber accent for new additions in a paired channel. */
const ADDED_COLOR = 0xb4_53_09;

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
    color: ADDED_COLOR,
    ...(isCover(book.cover) && isOfferUrl(book.cover) ? { thumbnail: { url: book.cover } } : {}),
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
      ? `Your Discord account is linked to **${name}**. Use \`/book\` to share a result, or add \`private:true\` to keep it private. \`/unlink\` ends it.`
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
  sharedUnavailable:
    "I couldn't complete this lookup. Try again with `private:true` for more information.",
  searchUnavailable: "I couldn't complete that search right now. Try again later.",
  searchLimited: "The catalog search limit has been reached. Try again later.",
  invalidSearch: "Check the search words or book identifier and try again.",
  serverOnly: "Use this in a channel on a server that has added Bookclerk.",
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
  wishSaved: "✓ Saved to your wishlist.",
  wishExpired: "This selection expired. Check pricing again to get a new button.",
  noSeries: "I couldn’t find a matching series or book.",
  seriesFallback: "I couldn’t confirm a series. Here’s the closest book.",
  asking: "Asking the library…",
  cancelled: "Nothing was changed.",
  replaced: "Nothing was changed: a newer code was confirmed.",
  offline: "That library is offline right now. Try again later.",
  silent: "That library did not answer. Try again later.",
  busy: "That library is busy. Try again in a moment.",
  unknown: "The bot does not know that command. It may have changed; try `/help`.",
  addBot:
    "Add Bookclerk to a server you manage, or to your own account to use it anywhere on Discord.",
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

/** Announce only the book successfully removed from the club's list. */
export function withdrawnMessage(book: ClubBook): Message {
  return message(`Withdrew ${named(book)} from the nominations.`);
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
 * @param privately - Show the list only to the person who asked.
 * @returns The club's list, or a private hint if empty.
 */
export function nominationsMessage(round: Round, privately = false): Message {
  if (round.nominations.length === 0) return message(CLUB_TEXT.empty, EPHEMERAL);
  const heading = round.voting
    ? "The vote is on, between these books:"
    : `Nominated so far (${String(round.nominations.length)} of at most ${String(MAX_NOMINATIONS)}):`;
  const lines = round.nominations.map((book) => `- ${named(book)}`);
  if (round.waiting.length > 0)
    lines.push(`${String(round.waiting.length)} more wait for the next round.`);
  return message(listText(heading, lines), privately ? EPHEMERAL : 0);
}

/**
 * What a server picked before.
 *
 * @param picks - The picks, newest first.
 * @param privately - Show the picks only to the person who asked.
 * @returns The club's picks, or a private hint if empty.
 */
export function picksMessage(picks: readonly PastPick[], privately = false): Message {
  if (picks.length === 0) return message(CLUB_TEXT.noPicks, EPHEMERAL);
  const heading = picks.length > PICKS_SHOWN ? "This server's latest picks" : "This server's picks";
  const lines = picks
    .slice(0, PICKS_SHOWN)
    .map((book) => `- ${named(book)}, ${date(book.pickedAt)}`);
  return message(listText(heading, lines), privately ? EPHEMERAL : 0);
}

/**
 * Asks which books go in the poll.
 *
 * @param books - The list, more than {@link MAX_POLL}.
 * @param days - How long the poll will run.
 * @returns The private message for the person who asked.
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
 * Lets the person who used `/pick` settle the round.
 *
 * @param books - The list.
 * @param tally - Its votes, in the same order; undefined when there is no
 *   poll or it could not be read.
 * @returns The private message for the person who asked.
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

/** The fixed sentences of the club commands. */
export const CLUB_TEXT = {
  serverOnly: "Use this in a server that has added the bot.",
  needsAuthor:
    "I don't know that book. Choose one of the suggestions while you type, or give its title and its author.",
  unknownBook: "The catalog no longer has that book. Give its title and its author instead.",
  catalogAway:
    "The catalog can't be reached right now. Try again later, or give the book's title and its author.",
  unconfirmed: "I couldn't confirm that nomination. Check `/nominations` before trying again.",
  saved: "Your book is on the list. Check `/nominations` to see it.",
  voting: "The vote is on. Nominations open again once the next read is picked.",
  full: `The list is full, with ${String(MAX_NOMINATIONS)} books. Someone has to withdraw one first.`,
  limit: `You have ${String(MAX_PER_PERSON)} books on the list, which is the most for one person. \`/withdraw\` one first.`,
  again: "That book is already on the list.",
  empty: "Nothing is nominated yet. `/nominate` adds a book.",
  notYours: "No book you can take off the list matches. The books of a running vote stay.",
  running: "A poll is running already. `/pick` shows how it stands and ends the round.",
  tooFew: `A vote needs at least ${String(MIN_POLL)} books. \`/nominate\` adds one.`,
  cannotPoll: "I can't post a poll in this channel. Give me Create Polls here, then try again.",
  changed: "The list has changed since. Use the command again.",
  noTally: "I have no votes to count, so the choice is yours.",
  noTheme: "I can't recommend books right now. Try again later.",
  noDetails: "I can't look that book up right now. Try again later.",
  nothingFound: "I found no book for that. Try other words, or fewer.",
  noPicks: "This server has picked nothing yet.",
  clear: "Delete this server's nominations, its running vote and its past picks?",
  cleared: "Done. Everything the bot kept for this server's club is deleted.",
} as const;
