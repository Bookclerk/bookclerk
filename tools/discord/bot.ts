// What each command and button does. An interaction gets its first answer
// at once: either the whole answer, when the routing database has it, or a
// note that the bot is working, which the library's object later replaces.

import {
  before,
  GLOBAL_EDIT_ATTEMPT_MS,
  GLOBAL_MS,
  inTime,
  replace,
  RESPONSE,
  say,
  show,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import type { Source } from "./discovery-source.ts";
import { nextBooks, seriesResults } from "./render-books.ts";
import { bookDetails, bookPage, searchCatalog } from "./catalog.ts";
import { SERIES_PAGE } from "./render-parts.ts";
import { podcastDetail, podcastSearch } from "./podcasts.ts";
import { seriesSearch } from "./series.ts";
import { publicBook } from "./render-public.ts";
import { publicOffersForWork } from "./public-media.ts";
import { onClubButton, onClubCommand } from "./club.ts";
import { editAnswer } from "./discord.ts";
import { recommendTheme } from "./recommend.ts";
import { onSuits } from "./tastes.ts";
import { allowed, type Env } from "./env.ts";
import type { CodeKind } from "./frames.ts";
import { MAX_QUERY, type Button, type Command, type Origin } from "./interactions.ts";
import { sha256 } from "./library-key.ts";
import type { Asked, LibrarySocket } from "./library.ts";
import {
  addBotMessage,
  catalogMessage,
  confirmMessage,
  EPHEMERAL,
  helpMessage,
  librariesMessage,
  message,
  type Message,
  TEXT,
} from "./render.ts";
import { MAX_SERVERS, type LibraryRow } from "./routing.ts";

/** Time to choose a library or hand a question to its object, in milliseconds. */
const ROUTE_MS = 4000;

/** The command limit is the only service call before acknowledging a search. */
const COMMAND_LIMIT_MS = 1000;

/**
 * The object of a library.
 *
 * @param env - Bindings.
 * @param id - Library id.
 * @returns Its stub.
 */
function objectOf(env: Env, id: string): DurableObjectStub<LibrarySocket> {
  return env.LIBRARIES.getByName(id);
}

/**
 * Sends a question to a library and, when it cannot be asked, says so in
 * place of the note.
 *
 * @param context - Bindings and database.
 * @param origin - Who asked.
 * @param library - Library id.
 * @param question - The question.
 * @param link - The agreement selected during routing or the request being confirmed.
 */
async function ask(
  context: Context,
  origin: Origin,
  library: string,
  question: Asked["question"],
  link: Pick<Asked, "request" | "agreement">,
): Promise<void> {
  const { application, token, user } = origin;
  const result = await inTime(
    objectOf(context.env, library).ask(
      {
        application,
        token,
        user: user.id,
        ...(origin.server?.canPost === false ? { cards: false } : {}),
        question,
        ...link,
      },
      Date.now() + ROUTE_MS,
    ),
    ROUTE_MS,
  ).catch(() => "offline");
  if (result === "sent") return;
  await editAnswer(
    application,
    token,
    message(result === "changed" ? TEXT.linkChanged : result === "busy" ? TEXT.busy : TEXT.offline),
  );
}

/** Route an opaque result handle through its patron's current agreement. */
async function libraryDetail(context: Context, origin: Origin, workId: string): Promise<void> {
  const linked = await inTime(
    context.routing.destination(origin.user.id, origin.server?.guild),
    ROUTE_MS,
  );
  if (!linked || linked === "pending") {
    await editAnswer(
      origin.application,
      origin.token,
      message(linked === "pending" ? TEXT.linkPending : TEXT.noLink),
    );
    return;
  }
  await ask(
    context,
    origin,
    linked.id,
    { kind: "detail", workId },
    { agreement: linked.agreement },
  );
}

/** Only static instructions and the generic invite can be shared this way. */
function guide(origin: Origin, page: Message): FirstAnswer {
  return {
    type: RESPONSE.message,
    data: origin.server ? { ...page, flags: page.flags & ~EPHEMERAL } : page,
  };
}

/** Shared messages stay intact. Only the reader's own panels can change in place. */
function canNavigate(origin: Origin, source?: Source): boolean {
  return origin.direct || source?.ephemeral === true;
}

/** Fresh modal input uses the same routes and visibility as a slash command. */
function prompt(form: Extract<Button, { name: "form" }>["form"]): FirstAnswer {
  const options =
    form !== "search" && form !== "podcasts"
      ? []
      : form === "podcasts"
        ? [
            { label: "Shows", value: "show", default: true },
            { label: "Episodes", value: "episode" },
          ]
        : [
            { label: "My library if linked, otherwise global", value: "default", default: true },
            { label: "Global catalog (private)", value: "global" },
            { label: "My library only", value: "library" },
          ];
  const [title, label] = (
    {
      book: ["Share a book", "Title, author or identifier (public)"],
      series: ["Share a series", "Series name or book (public)"],
      search: ["Private search", "Title, author, series, ISBN or ASIN"],
      podcasts: ["Find a podcast", "Show or topic (shared in servers)"],
      recommend: ["Recommend books", "Catalog query (public in a server)"],
    } as const
  )[form];
  return {
    type: RESPONSE.modal,
    data: {
      custom_id: "prompt:" + form,
      title,
      components: [
        {
          type: 18,
          label,
          component: {
            type: 4,
            custom_id: "query",
            style: 1,
            min_length: 1,
            max_length: MAX_QUERY,
            required: true,
          },
        },
        ...(options.length
          ? [
              {
                type: 18,
                label: form === "podcasts" ? "Look for" : "Search in",
                component: {
                  type: 3,
                  custom_id: "kind",
                  options,
                  required: true,
                  min_values: 1,
                  max_values: 1,
                },
              },
            ]
          : []),
      ],
    },
  };
}

/**
 * Routes a deferred, private search or a personal recommendation.
 * Only a confirmed absence of links can send a private search to the catalog.
 * Once a library is chosen, its object owns the answer, even on a miss,
 * refusal or timeout.
 *
 * @param context - Bindings and database.
 * @param origin - Who asks, and where.
 * @param command - The query and optional scope, or a personal recommendation.
 */
async function privateAnswer(
  context: Context,
  origin: Origin,
  command: Extract<Command, { name: "search" | "recommend" }>,
): Promise<void> {
  const { user, server, application, token } = origin;
  const deadline = Date.now() + GLOBAL_MS;
  const linked = await inTime(context.routing.destination(user.id, server?.guild), ROUTE_MS);
  if (linked === "pending") {
    await editAnswer(application, token, message(TEXT.linkPending));
    return;
  }
  if (linked !== undefined)
    return ask(
      context,
      origin,
      linked.id,
      command.name === "recommend"
        ? { kind: "recommend" }
        : { kind: "search", query: command.query },
      { agreement: linked.agreement },
    );
  if (command.name === "recommend" || command.scope === "library") {
    await editAnswer(application, token, message(TEXT.noLink));
    return;
  }
  return globalAnswer(context, origin, command.query, deadline);
}

/**
 * Only the best public catalog result goes to the channel. Do not consult
 * a library until a reader explicitly opens their own private action.
 */
async function strongestBook(context: Context, origin: Origin, query: string): Promise<Message> {
  const { env, clubs } = context;
  const deadline = Date.now() + GLOBAL_MS;
  const result = await searchCatalog(
    env,
    clubs,
    origin.user.id,
    origin.server?.guild,
    query,
    deadline,
  );
  if (typeof result !== "object" || !result.books.length) return catalogMessage(result);
  const book = result.books[0]!;
  const facts = await bookDetails(env, clubs, [book.work], deadline).catch(() => undefined);
  const details = facts?.get(book.work);
  const offers =
    details && env.PUBLIC_STORE_PRICES !== "off"
      ? await before(
          deadline,
          () => publicOffersForWork(details, env.GOOGLE_BOOKS_KEY),
          2000,
        ).catch(() => undefined)
      : undefined;
  return publicBook(
    { book, details: details && offers?.length ? { ...details, offers } : details },
    origin.server?.canPost !== false,
  );
}

/** The private search form can also browse the catalog without a linked account. */
async function globalAnswer(
  { env, clubs }: Context,
  { user, server, application, token }: Origin,
  query: string,
  deadline: number,
): Promise<void> {
  const result = await searchCatalog(env, clubs, user.id, server?.guild, query, deadline);
  const details =
    typeof result === "object"
      ? await bookDetails(
          env,
          clubs,
          result.books.map((b) => b.work),
          deadline,
        ).catch(() => undefined)
      : undefined;
  await editAnswer(
    application,
    token,
    catalogMessage(result, details, true, query),
    GLOBAL_EDIT_ATTEMPT_MS,
  );
}

/**
 * Finds a linked library by what a person typed.
 *
 * @param libraries - Their libraries, in the order `/libraries` shows.
 * @param typed - A number from that list, or a name in any case.
 * @returns The library, or undefined when nothing or more than one matches.
 */
export function pickLibrary(
  libraries: readonly LibraryRow[],
  typed: string,
): LibraryRow | undefined {
  const named = libraries.filter((one) => one.name.toLowerCase() === typed.toLowerCase());
  if (named.length === 1) return named[0];
  return /^[0-9]{1,2}$/.test(typed) ? libraries[Number(typed) - 1] : undefined;
}

/**
 * Why a person may not pair or unpair here, if so.
 *
 * @param origin - Who asked, and where.
 * @returns The sentence to show, or undefined when they may.
 */
function pairingRefusal(origin: Origin): string | undefined {
  if (origin.server === undefined) return TEXT.serverOnly;
  return origin.server.canManage ? undefined : TEXT.managersOnly;
}

/**
 * `/link` and `/pair`: shows whose code it is and asks to confirm.
 *
 * @param context - Bindings and database.
 * @param origin - Who asked.
 * @param kind - What the command links.
 * @param code - The normalized code.
 * @returns The first answer.
 */
async function preview(
  context: Context,
  origin: Origin,
  kind: CodeKind,
  code: string | undefined,
): Promise<FirstAnswer> {
  const refusal = kind === "server" ? pairingRefusal(origin) : undefined;
  if (refusal !== undefined) return say(refusal);
  if (kind === "server" && origin.server?.canPost === false) return say(TEXT.cannotPost);
  if (!(await allowed(context.env.LIMIT_CODES, origin.user.id))) return say(TEXT.tooManyTries);
  if (code === undefined) return say(TEXT.badCode);
  const hash = await sha256(code);
  const found = await context.routing.peekCode(hash);
  if (found === undefined) return say(TEXT.badCode);
  if (found.kind !== kind) return say(kind === "patron" ? TEXT.serverCode : TEXT.patronCode);
  return { type: RESPONSE.message, data: confirmMessage(kind, found.name, hash) };
}

/**
 * Confirms a link or a pairing: uses the code up and asks the library.
 *
 * @param context - Bindings and database.
 * @param origin - Who pressed the button.
 * @param button - The button.
 * @returns The first answer.
 */
async function confirm(
  context: Context,
  origin: Origin,
  button: Extract<Button, { codeHash: string }>,
): Promise<FirstAnswer> {
  const { routing } = context;
  if (!(await allowed(context.env.LIMIT_CODES, origin.user.id))) return replace(TEXT.tooManyTries);
  const { codeHash } = button;
  const kind: CodeKind = button.name === "link" ? "patron" : "server";
  // The permission may have changed since the command, so it counts again.
  const refusal = kind === "server" ? pairingRefusal(origin) : undefined;
  if (refusal !== undefined) return replace(refusal);
  if (kind === "server" && origin.server?.canPost === false) return replace(TEXT.cannotPost);
  const code = await routing.peekCode(codeHash);
  if (code?.kind !== kind) return replace(TEXT.badCode);
  let question: Asked["question"];
  if (kind === "server" && origin.server !== undefined) {
    const { guild } = origin.server;
    const current = (await routing.pairing(guild))?.library;
    if (current !== undefined && current !== code.library) return replace(TEXT.alreadyPaired);
    if (current === undefined && (await routing.serversOf(code.library)) >= MAX_SERVERS)
      return replace(TEXT.tooManyServers);
    question = { kind: "pair", code: codeHash, guild };
  } else {
    question = { kind: "link", code: codeHash, name: origin.user.name };
  }
  // An offline library could not answer, so its code is not used up.
  if (!(await objectOf(context.env, code.library).connected())) return replace(TEXT.offline);
  // The place is held now, so the library's answer cannot pass the limit or
  // undo a `/forget` that comes first.
  if (kind === "patron" && !(await routing.reserveLink(origin.user.id, code.library)))
    return replace(TEXT.tooManyLibraries);
  const library = await routing.takeCode(codeHash, kind);
  if (library === undefined) return replace(TEXT.badCode);
  const request =
    origin.server !== undefined && question.kind === "pair"
      ? await routing.requestPair(question.guild, library, origin.server.channel)
      : await routing.requestLink(origin.user.id, library);
  // Other servers took the last places since they were counted.
  if (request === undefined) return replace(TEXT.tooManyServers);
  context.later(ask(context, origin, library, question, { request }));
  // Without the buttons: "Cancel" could not call the question back.
  return replace(TEXT.asking);
}

/**
 * `/unlink`: ends a link here, and tells the library.
 *
 * @param context - Bindings and database.
 * @param user - Discord user id.
 * @param typed - Which library, or undefined.
 * @returns The first answer.
 */
async function unlink(
  context: Context,
  user: string,
  typed: string | undefined,
): Promise<FirstAnswer> {
  const libraries = await context.routing.librariesOf(user);
  if (libraries.length === 0) return say(TEXT.noLink);
  if (typed === undefined && libraries.length > 1)
    return { type: RESPONSE.message, data: librariesMessage(libraries) };
  const library = typed === undefined ? libraries[0] : pickLibrary(libraries, typed);
  if (library === undefined) return say(TEXT.whichLibrary);
  await context.routing.unlink(user, library.id);
  context.later(objectOf(context.env, library.id).tell(library.id, { type: "unlinked", user }));
  return { type: RESPONSE.message, data: librariesMessage(libraries.filter((l) => l !== library)) };
}

/**
 * Check the same bounded allowance for commands and nomination buttons.
 *
 * @param env - Bindings.
 * @param user - Discord user id.
 * @param shared - Whether to share even a generic rate-limit message.
 * @returns A refusal, or undefined to continue.
 */
async function commandRefusal(
  env: Env,
  user: string,
  shared = false,
): Promise<FirstAnswer | undefined> {
  const permitted = await inTime(allowed(env.LIMIT_COMMANDS, user), COMMAND_LIMIT_MS).catch(
    () => undefined,
  );
  if (permitted) return undefined;
  const text = permitted === undefined ? TEXT.commandUnavailable : TEXT.tooManyTries;
  return shared ? show(message(text)) : say(text);
}

/**
 * Answers a command.
 *
 * @param context - Bindings and database.
 * @param origin - Who asked.
 * @param command - The command.
 * @returns The first answer.
 */
export async function onCommand(
  context: Context,
  origin: Origin,
  command: Command,
): Promise<FirstAnswer> {
  const { env, routing } = context;
  const user = origin.user.id;
  const denied = await commandRefusal(
    env,
    user,
    command.name === "book" || command.name === "series",
  );
  if (denied) return denied;
  // Discord tells the bot of no other way who belongs to a club.
  if (origin.server?.installed === true && command.name !== "forget" && command.name !== "taste")
    context.later(routing.seeMember(origin.server.guild, user));
  switch (command.name) {
    case "help":
      return guide(origin, helpMessage("books", origin.server?.canPost !== false));
    case "book":
      context.later(
        strongestBook(context, origin, command.query)
          .catch(() => message(TEXT.searchUnavailable))
          .then((reply) =>
            editAnswer(origin.application, origin.token, reply, GLOBAL_EDIT_ATTEMPT_MS),
          ),
      );
      return { type: RESPONSE.deferred, data: { flags: 0 } };
    case "series":
      return seriesSearch(context, origin, command.query);
    case "podcasts":
      return podcastSearch(context, origin, command.kind, command.query);
    case "addbot":
      return guide(origin, addBotMessage(origin.application));
    case "link":
      return preview(context, origin, "patron", command.code);
    case "pair":
      return preview(context, origin, "server", command.code);
    case "libraries":
      return { type: RESPONSE.message, data: librariesMessage(await routing.librariesOf(user)) };
    case "default": {
      const library = pickLibrary(await routing.librariesOf(user), command.library ?? "");
      if (library === undefined) return say(TEXT.whichLibrary);
      await routing.choose(user, library.id);
      return { type: RESPONSE.message, data: librariesMessage(await routing.librariesOf(user)) };
    }
    case "unlink":
      return unlink(context, user, command.library);
    case "taste":
      if (!(await routing.setTaste(user, command.clubs))) return say(TEXT.noLink);
      return say(command.clubs ? TEXT.tasteOn : TEXT.tasteOff);
    case "forget":
      await context.clubs.forget(user);
      for (const id of await routing.forget(user))
        context.later(objectOf(env, id).tell(id, { type: "unlinked", user }));
      return say(TEXT.forgotten);
    case "unpair": {
      const refusal = pairingRefusal(origin);
      if (refusal !== undefined || origin.server === undefined)
        return say(refusal ?? TEXT.serverOnly);
      const { guild } = origin.server;
      // Also one that still waits for its library.
      const waited = await routing.endPairRequest(guild);
      const library = (await routing.pairing(guild))?.library;
      if (library === undefined || !(await routing.unpair(guild, library)))
        return say(waited ? TEXT.unpaired : TEXT.notPaired);
      context.later(objectOf(env, library).tell(library, { type: "unpaired", guild }));
      return say(TEXT.unpaired);
    }
    case "nominate":
    case "nominations":
    case "withdraw":
    case "vote":
    case "pick":
    case "picks":
    case "clearclub":
      return onClubCommand(context, origin, command);
    case "search":
    case "recommend": {
      if (command.name === "recommend") {
        if (command.theme !== undefined) return recommendTheme(context, origin, command.theme);
        // Never publish the patron's library picks by defaulting a channel command to their shelf.
        if (origin.server) return prompt("recommend");
      }
      return deferBooks(context, origin, command);
    }
  }
}

/** The private search form, legacy commands and personal recommendations stay private. */
function deferBooks(
  context: Context,
  origin: Origin,
  command: Extract<Command, { name: "search" | "recommend" }>,
): FirstAnswer {
  const global = command.name === "search" && command.scope === "global";
  const flags = EPHEMERAL;
  const answer = global
    ? globalAnswer(context, origin, command.query, Date.now() + GLOBAL_MS)
    : privateAnswer(context, origin, command);
  context.later(
    answer.catch(() =>
      editAnswer(
        origin.application,
        origin.token,
        message(TEXT.searchUnavailable),
        GLOBAL_EDIT_ATTEMPT_MS,
      ),
    ),
  );
  return { type: RESPONSE.deferred, data: { flags } };
}

/**
 * Answers a button.
 *
 * @param context - Bindings and database.
 * @param origin - Who pressed it.
 * @param button - The button.
 * @returns The first answer.
 */
export async function onButton(
  context: Context,
  origin: Origin,
  button: Button,
  source?: Source,
): Promise<FirstAnswer> {
  switch (button.name) {
    case "propose": {
      if (!origin.server?.installed || !source?.club || !source.menu) return say(TEXT.unknown);
      return {
        type: RESPONSE.modal,
        data: {
          title: "Nominate a book",
          custom_id: "confirm:nominate",
          components: [
            {
              type: 18,
              label: "Choose a book for the club",
              description: "Submitting puts your nomination on this server’s shortlist.",
              component: {
                ...source.menu,
                custom_id: "work",
                placeholder: "Select one book",
                required: true,
              },
            },
          ],
        },
      };
    }
    case "volumes":
    case "page": {
      const menu = source?.menu;
      if (!menu || button.offset >= menu.options.length) return say(TEXT.unknown);
      const denied = await commandRefusal(context.env, origin.user.id);
      if (denied) return denied;
      const series = button.name === "volumes";
      const entries = menu.options.slice(button.offset, button.offset + (series ? SERIES_PAGE : 3));
      const shared = !series && !!origin.server?.installed && source.club && button.theme;
      const page = bookPage(
        context.env,
        context.clubs,
        origin.user.id,
        entries.map((x) => x.value),
      )
        .then((books) => {
          if (!books) return message(TEXT.searchLimited);
          const results = entries.map(
            ({ value, label }) =>
              books.get(value) ?? {
                book: {
                  work: value,
                  title: series
                    ? label.replace(/^Book \d+(?:\.\d+)? · /, "")
                    : label.replace(/^\d+\. /, ""),
                  authors: "",
                },
                details: undefined,
              },
          );
          if (series) return seriesResults("Books in this series", menu, button.offset, results);
          return nextBooks(menu, button.offset, results, button.theme, shared);
        })
        .catch(() => message(TEXT.searchUnavailable));
      context.later(
        page.then((result) =>
          editAnswer(origin.application, origin.token, result, GLOBAL_EDIT_ATTEMPT_MS),
        ),
      );
      return { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
    }
    case "cancel":
      return replace(TEXT.cancelled);
    case "link":
    case "pair":
      return confirm(context, origin, button);
    case "suits":
      return onSuits(context, origin, button.work, button.format, source);
    case "podcast": {
      const denied = await commandRefusal(context.env, origin.user.id);
      return (
        denied ??
        podcastDetail(
          context,
          origin,
          button.show,
          button.episode,
          button.after,
          source?.layout === true || !canNavigate(origin, source),
        )
      );
    }
    case "personal":
      return (
        (await commandRefusal(context.env, origin.user.id)) ??
        deferBooks(context, origin, { name: "recommend", theme: undefined })
      );
    case "form":
      return prompt(button.form);
    case "help": {
      const page = helpMessage(button.topic, origin.server?.canPost !== false);
      if (!canNavigate(origin, source)) return { type: RESPONSE.message, data: page };
      return { type: RESPONSE.update, data: { ...page, flags: page.flags & ~EPHEMERAL } };
    }
    case "detail": {
      const denied = await commandRefusal(context.env, origin.user.id);
      if (denied) return denied;
      context.later(
        libraryDetail(context, origin, button.workId).catch(() =>
          editAnswer(origin.application, origin.token, message(TEXT.offline)),
        ),
      );
      return { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
    }
    case "nominate": {
      const denied = await commandRefusal(context.env, origin.user.id);
      return denied ?? onClubButton(context, origin, button);
    }
    case "vote":
    case "pick":
    case "clearclub":
      return onClubButton(context, origin, button);
  }
}
