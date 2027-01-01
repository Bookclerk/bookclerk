// The commands for book clubs: nominate, vote and pick. They answer every
// member of a server, whether or not they linked a library, and they belong
// to the server, not to a library it is paired with.

import {
  GLOBAL_EDIT_ATTEMPT_MS,
  inTime,
  replace,
  RESPONSE,
  say,
  show,
  type Choice,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import { findBook, MAX_BOOK_TEXT, suggestBooks } from "./catalog.ts";
import { MAX_POLL, MIN_POLL, type ClubBook, type Nomination } from "./clubs.ts";
import { announceNomination, answeredMessage, editAnswer, readTally } from "./discord.ts";
import { isWorkId } from "./interactions.ts";
import type { Button, Command, Origin, ServerChannel, Suggest } from "./interactions.ts";
import {
  bookLabel,
  clearMessage,
  CLUB_TEXT,
  EPHEMERAL,
  message,
  nominatedMessage,
  nominationsMessage,
  oneLine,
  pickedMessage,
  picksMessage,
  pickMessage,
  pollAnswer,
  pollMessage,
  TEXT,
  voteMessage,
  withdrawnMessage,
  type Message,
} from "./render.ts";

/** Longest suggestion Discord shows. */
const MAX_CHOICE = 100;

/** Starts the value of a suggestion that names a nomination. */
const NOMINATION = "nomination:";

/** Time left for an immediate confirmation after a command check of up to one second. */
const IMMEDIATE_MS = 600;

/** Bound each step in milliseconds. Expired lookups cannot start a write. */
const NOMINATION_STEP_MS = 4000;

/** An interaction in a server that added the bot. */
type ServerOrigin = Origin & {
  /** The server channel. */
  readonly server: ServerChannel;
};

/** The commands of this module. */
export type ClubCommand = Extract<
  Command,
  { name: "nominate" | "nominations" | "withdraw" | "vote" | "pick" | "picks" | "clearclub" }
>;

/** The buttons and menus of this module. */
export type ClubButton = Extract<Button, { name: "nominate" | "vote" | "pick" | "clearclub" }>;

/**
 * Whether an interaction came from a server that added the bot.
 *
 * @param origin - Who and where.
 * @returns True when it did.
 */
function inServer(origin: Origin): origin is ServerOrigin {
  return origin.server?.installed === true;
}

/**
 * Whom a person may remove nominations of.
 *
 * @param origin - Who and where.
 * @returns Undefined for someone who may remove every book, or else their id.
 */
function limitedTo(origin: ServerOrigin): string | undefined {
  return origin.server.canManage ? undefined : origin.user.id;
}

/**
 * Finds the book a person means: one the catalog knows by the id they chose
 * or typed, or one they named by title and author.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks.
 * @param command - What they typed.
 * @returns The book, or the sentence that says what is missing.
 */
async function readBook(
  context: Context,
  origin: ServerOrigin,
  command: Extract<Command, { name: "nominate" }>,
): Promise<ClubBook | string> {
  const chosen = isWorkId(command.book);
  if (chosen || command.author === undefined) {
    const { guild } = origin.server;
    const found = await findBook(context.env, context.clubs, guild, command.book);
    if (typeof found === "object") return found;
    if (found === "away") return CLUB_TEXT.catalogAway;
    return chosen ? CLUB_TEXT.unknownBook : CLUB_TEXT.needsAuthor;
  }
  const title = oneLine(command.book, MAX_BOOK_TEXT);
  const authors = oneLine(command.author, MAX_BOOK_TEXT);
  return title === "" || authors === "" ? CLUB_TEXT.needsAuthor : { title, authors };
}

/**
 * Puts a book on the server's list once, whether the first answer was deferred or not.
 *
 * @param context - Bindings and database.
 * @param origin - Who nominates.
 * @param command - The book.
 * @returns A public message for an accepted book, or a private reason for refusal.
 */
async function nomination(
  context: Context,
  origin: ServerOrigin,
  command: Extract<Command, { name: "nominate" }>,
): Promise<Message | string> {
  const book = await inTime(readBook(context, origin, command), NOMINATION_STEP_MS).catch(
    () => CLUB_TEXT.catalogAway,
  );
  if (typeof book === "string") return book;
  const result = await inTime(
    context.clubs.nominate(origin.server.guild, origin.user.id, book),
    NOMINATION_STEP_MS,
  );
  return result.kind === "added"
    ? nominatedMessage(book, result.count, result.pickedAt)
    : CLUB_TEXT[result.kind];
}

/**
 * Keep immediate successful nominations public. If the catalog or database
 * is slow, defer privately because the result may be a refusal. Complete
 * the private reply before announcing any accepted book to the club.
 *
 * @param context - Bindings and database.
 * @param origin - Who nominates.
 * @param command - The book.
 * @returns The immediate result or a private acknowledgement.
 */
async function nominate(
  context: Context,
  origin: ServerOrigin,
  command: Extract<Command, { name: "nominate" }>,
): Promise<FirstAnswer> {
  const result = nomination(context, origin, command).catch(() => CLUB_TEXT.unconfirmed);
  const ready = await inTime(result, IMMEDIATE_MS).catch(() => undefined);
  if (ready !== undefined) return typeof ready === "string" ? say(ready) : show(ready);
  // A POST against a pending defer would silently edit the private original.
  // Reuse the same write and send at most one announcement after the PATCH.
  context.later(
    result.then(async (answer) => {
      const { application, token } = origin;
      const receipt = typeof answer === "string" ? answer : CLUB_TEXT.saved;
      const edited = await editAnswer(application, token, message(receipt), GLOBAL_EDIT_ATTEMPT_MS);
      if (edited === "ok" && typeof answer !== "string")
        await announceNomination(application, token, answer);
    }),
  );
  return { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
}

/**
 * Starts the vote and posts the poll.
 *
 * @param context - Bindings and database.
 * @param origin - Who started it.
 * @param days - How long the poll runs.
 * @param ids - Its books.
 * @returns The first answer.
 */
async function startPoll(
  context: Context,
  origin: ServerOrigin,
  days: number,
  ids: readonly number[],
): Promise<FirstAnswer> {
  const { guild } = origin.server;
  const started = await context.clubs.startVote(guild, ids);
  if (started === undefined) {
    const { voting } = await context.clubs.round(guild);
    return say(voting ? CLUB_TEXT.running : CLUB_TEXT.changed);
  }
  // Discord says where the answer went only when it is asked. Without that,
  // `/pick` still works, but cannot count the votes.
  context.later(
    (async () => {
      const place = await answeredMessage(origin.application, origin.token);
      if (place !== undefined) await context.clubs.setPoll(guild, started.number, place);
    })(),
  );
  return show(pollMessage(started.books, days));
}

/**
 * `/vote`: posts the poll, or asks which books go in it when there are more
 * than Discord allows.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks.
 * @param days - How long the poll runs.
 * @returns The first answer.
 */
async function vote(context: Context, origin: ServerOrigin, days: number): Promise<FirstAnswer> {
  if (!origin.server.canPoll) return say(CLUB_TEXT.cannotPoll);
  const round = await context.clubs.round(origin.server.guild);
  if (round.poll !== undefined) return say(CLUB_TEXT.running);
  // A vote whose poll never showed up starts over with the whole list.
  const nominations = [...round.nominations, ...round.waiting].toSorted((a, b) => a.id - b.id);
  if (nominations.length < MIN_POLL) return say(CLUB_TEXT.tooFew);
  if (nominations.length > MAX_POLL) return show(voteMessage(nominations, days));
  const ids = nominations.map((book) => book.id);
  return startPoll(context, origin, days, ids);
}

/**
 * `/pick`: shows a manager how the vote stands and lets them settle it.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks.
 * @returns The first answer.
 */
async function offerPick(context: Context, origin: ServerOrigin): Promise<FirstAnswer> {
  const { nominations, poll } = await context.clubs.round(origin.server.guild);
  if (nominations.length === 0) return say(CLUB_TEXT.empty);
  const botToken = context.env.DISCORD_BOT_TOKEN;
  if (poll === undefined || botToken === undefined) return show(pickMessage(nominations));
  const count = async (books: readonly Nomination[]): Promise<void> => {
    const tally = await readTally(botToken, poll.channel, poll.message, books.map(pollAnswer));
    await editAnswer(origin.application, origin.token, pickMessage(books, tally));
  };
  context.later(count(nominations));
  return { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
}

/**
 * Answers a club command.
 *
 * @param context - Bindings and database.
 * @param origin - Who asked, and where.
 * @param command - The command.
 * @returns The first answer.
 */
export async function onClubCommand(
  context: Context,
  origin: Origin,
  command: ClubCommand,
): Promise<FirstAnswer> {
  if (!inServer(origin)) return say(CLUB_TEXT.serverOnly);
  const { guild } = origin.server;
  const { clubs } = context;
  switch (command.name) {
    case "nominate":
      return nominate(context, origin, command);
    case "nominations":
      return show(nominationsMessage(await clubs.round(guild)));
    case "picks":
      return show(picksMessage(await clubs.picks(guild)));
    case "withdraw": {
      const typed = command.book;
      const user = limitedTo(origin);
      const book = (await clubs.removable(guild, user)).find((one) =>
        typed.startsWith(NOMINATION)
          ? typed === NOMINATION + String(one.id)
          : one.title.toLowerCase() === typed.toLowerCase(),
      );
      if (!book || !(await clubs.withdraw(guild, book.id, user))) return say(CLUB_TEXT.notYours);
      return show(withdrawnMessage(book));
    }
    case "vote":
    case "pick":
    case "clearclub":
      if (!origin.server.canManage) return say(TEXT.managersOnly);
      if (command.name === "vote") return vote(context, origin, command.days);
      return command.name === "pick" ? offerPick(context, origin) : show(clearMessage());
  }
}

/**
 * Answers a button or a menu of the club messages. Everyone may nominate. For
 * the rest, the permission may have changed since the command, so it counts
 * again.
 *
 * @param context - Bindings and database.
 * @param origin - Who used it, and where.
 * @param button - The button.
 * @returns The first answer.
 */
export async function onClubButton(
  context: Context,
  origin: Origin,
  button: ClubButton,
): Promise<FirstAnswer> {
  if (!inServer(origin))
    return button.name === "nominate" ? say(CLUB_TEXT.serverOnly) : replace(CLUB_TEXT.serverOnly);
  // On a message for everyone, which stays as it is.
  if (button.name === "nominate")
    return nominate(context, origin, { name: "nominate", book: button.work, author: undefined });
  if (!origin.server.canManage) return replace(TEXT.managersOnly);
  const { guild } = origin.server;
  switch (button.name) {
    case "vote":
      if (!origin.server.canPoll) return replace(CLUB_TEXT.cannotPoll);
      return startPoll(context, origin, button.days, button.books);
    case "pick": {
      const picked = await context.clubs.pick(guild, button.book);
      return picked === undefined ? replace(CLUB_TEXT.changed) : show(pickedMessage(picked));
    }
    case "clearclub":
      await context.clubs.clear(guild);
      return replace(CLUB_TEXT.cleared);
  }
}

/**
 * Suggests books as a person types.
 *
 * @param context - Bindings and database.
 * @param origin - Who types, and where.
 * @param suggest - The command and the text so far.
 * @returns The suggestions, none when there is nothing to suggest.
 */
export async function onSuggest(
  context: Context,
  origin: Origin,
  suggest: Suggest,
): Promise<FirstAnswer> {
  let choices: Choice[] = [];
  if (inServer(origin)) {
    const { env, clubs } = context;
    const { guild } = origin.server;
    if (suggest.name === "nominate") {
      const books = await suggestBooks(env, clubs, origin.user.id, guild, suggest.text);
      choices = books.map((book) => ({ name: bookLabel(book, MAX_CHOICE), value: book.work }));
    } else {
      const typed = suggest.text.toLowerCase();
      choices = (await clubs.removable(guild, limitedTo(origin)))
        .filter((book) => bookLabel(book, MAX_CHOICE).toLowerCase().includes(typed))
        .map((book) => ({
          name: bookLabel(book, MAX_CHOICE),
          value: NOMINATION + String(book.id),
        }));
    }
  }
  return { type: RESPONSE.suggestions, data: { choices } };
}
