// What libraries say about books someone may like (docs/adr/discord-bot.md,
// decisions 19 and 20): how a list goes with the tastes of a club's linked
// members, and how one book goes with the person who asks. The library
// compares, the bot only hears the result and keeps none of it.

import {
  before,
  GLOBAL_MS,
  GLOBAL_EDIT_ATTEMPT_MS,
  RESPONSE,
  say,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import { priceKey } from "./price-key.ts";
import {
  bookDetails,
  searchCatalog,
  lookUp,
  type BookDetails,
  type CatalogBook,
} from "./catalog.ts";
import { PANEL } from "./discovery-layout.ts";
import { editAnswer } from "./discord.ts";
import { allowed } from "./env.ts";
import { MAX_FRAME, type AskedBook, type Taste } from "./frames.ts";
import type { Source } from "./discovery-source.ts";
import type { Origin } from "./interactions.ts";
import {
  CLUB_TEXT,
  EPHEMERAL,
  message,
  oneLine,
  detailMessage,
  TEXT,
  type Message,
} from "./render.ts";
import { editionOf, pricingMessage } from "./render-offers.ts";
import { publicOffersForWork } from "./public-media.ts";

/**
 * Fewest members who must have an opinion on a book before it counts. With
 * fewer, a changed order could tell one of them something about another.
 */
export const MIN_OPINIONS = 3;

/** Most members asked for one answer. */
export const MAX_ASKED = 12;

/** Most members asked of one library, which answers few such questions a minute. */
export const MAX_PER_LIBRARY = 4;

/** How long the members' libraries may take, in milliseconds. */
const TASTE_WAIT_MS = 8000;

/**
 * Largest list of books sent, in UTF-8 bytes. It leaves room for the rest of
 * the message.
 */
const MAX_LIST_BYTES = MAX_FRAME - 512;

/** What an opinion counts. */
const COUNTS = { likely: 1, neutral: 0, unlikely: -1 } as const;

/**
 * A book as a library is asked about it.
 *
 * @param book - The book.
 * @param details - What the catalog knows about it.
 * @returns What tells the library which book it is and what it is about.
 */
export function askedBook(book: CatalogBook, details: BookDetails | undefined): AskedBook {
  const { asin, isbn } = details ?? {};
  const words = {
    authors: book.authors,
    series: details?.series ?? "",
    genres: oneLine(details?.genres.slice(0, 8).join(", ") ?? "", 200),
    description: oneLine(details?.description ?? "", 220),
  };
  return {
    title: book.title,
    ...(asin === undefined ? {} : { asin }),
    ...(isbn === undefined ? {} : { isbn }),
    ...Object.fromEntries(Object.entries(words).filter(([, text]) => text !== "")),
  };
}

/**
 * Shortens a list until it fits in one message. The books at its end lose
 * their descriptions first, then their genres and series.
 *
 * @param books - The books, the most important first.
 * @returns As many as fit, in the same order.
 */
export function fitting(books: readonly AskedBook[]): AskedBook[] {
  const kept = [...books];
  const bytes = (): number => new TextEncoder().encode(JSON.stringify(kept)).length;
  for (const field of ["description", "genres", "series"] as const)
    for (let at = kept.length - 1; at >= 0 && bytes() > MAX_LIST_BYTES; at--) {
      const { [field]: _, ...rest } = kept[at] ?? { title: "" };
      kept[at] = rest;
    }
  while (bytes() > MAX_LIST_BYTES) kept.pop();
  return kept;
}

/**
 * How far a club's opinions lift each book.
 *
 * @param opinions - One list per member, in the order of the books.
 * @param count - How many books there are.
 * @returns From -1, when nobody would like it, to 1; 0 without enough
 *   opinions.
 */
export function agreement(opinions: readonly (readonly Taste[])[], count: number): number[] {
  return Array.from({ length: count }, (_, at) => {
    const known = opinions
      .map((one) => one[at] ?? "unknown")
      .filter((taste) => taste !== "unknown")
      .map((taste): number => COUNTS[taste]);
    if (known.length < MIN_OPINIONS) return 0;
    return known.reduce((sum, one) => sum + one, 0) / known.length;
  });
}

/**
 * Asks the libraries of a club's linked members how books go with their
 * tastes. What each one answers is used here and nowhere else.
 *
 * @param context - Bindings and database.
 * @param guild - The server.
 * @param books - The books, the most important first.
 * @param deadline - Last instant for the recommendation's reads, Unix milliseconds.
 * @returns How far each book is lifted, by work id. Empty when too few
 *   members could be asked.
 */
export async function clubTaste(
  context: Context,
  guild: string,
  books: readonly { readonly work: string; readonly asked: AskedBook }[],
  deadline: number,
): Promise<ReadonlyMap<string, number>> {
  const { env, routing } = context;
  const members = await before(deadline, () => routing.tasters(guild, MAX_ASKED, MAX_PER_LIBRARY));
  if (members.length < MIN_OPINIONS || books.length === 0) return new Map();
  const list = fitting(books.map((book) => book.asked));
  const answers = await Promise.all(
    members.map(async ({ user, library }): Promise<readonly Taste[]> => {
      try {
        if (!(await before(deadline, () => allowed(env.LIMIT_TASTES, library)))) return [];
        const question = { kind: "tastes", books: list } as const;
        const wait = Math.min(TASTE_WAIT_MS, deadline - Date.now());
        const got = await before(
          deadline,
          async () => env.LIBRARIES.getByName(library).exchange(user, question, wait),
          wait,
        );
        return typeof got === "object" && got.kind === "tastes" ? got.books : [];
      } catch {
        // One library that fails must not take the answer from the club.
        return [];
      }
    }),
  );
  const lifts = agreement(answers, books.length);
  return new Map(books.map(({ work }, at) => [work, lifts[at] ?? 0]));
}

/** Look up only a matching public credit, never a handle belonging to the original reader. */
async function resolvePrice(context: Context, origin: Origin, key: string, deadline: number) {
  const { env, clubs } = context;
  const found = await searchCatalog(
    env,
    clubs,
    origin.user.id,
    origin.server?.guild,
    key.slice(17),
    deadline,
  );
  if (typeof found !== "object") return undefined;
  for (const book of found.books) {
    const credit = book.authorNames?.join(", ") ?? book.authors;
    if ((await priceKey(book.title, credit)) !== key) continue;
    const metadata = await bookDetails(env, clubs, [book.work], deadline);
    return { book, details: metadata?.get(book.work) };
  }
  return undefined;
}

/**
 * A public work is always looked up again. Only the person pressing the
 * control can receive additional information from their linked library.
 */
async function selected(
  context: Context,
  origin: Origin,
  work: string | { readonly key: string },
  deadline: number,
  compact: boolean,
): Promise<Message> {
  const { env, clubs, routing } = context;
  const user = origin.user.id;
  const [found, library] = await Promise.all([
    typeof work === "string"
      ? lookUp(env, clubs, user, work)
      : resolvePrice(context, origin, work.key, deadline),
    before(deadline, () => routing.destination(user, origin.server?.guild), 4000),
  ]);
  if (!found) return message(CLUB_TEXT.noDetails);
  return privateBook(context, origin, found, deadline, compact, library ?? null);
}

/**
 * Use the same authorized match for the complete private lookup and
 * a pricing-only click. Resolve the audience again after a store lookup.
 *
 * @param context - Worker bindings and link database.
 * @param origin - The requesting reader and server.
 * @param found - The strongest catalog match for the initial query or selection.
 * @param deadline - End of the interaction budget in Unix milliseconds.
 * @param compact - Show prices only when the reader already saw the work.
 * @param resolved - An existing routing decision, including no library.
 * @returns A private book or a short price reply.
 */
export async function privateBook(
  context: Context,
  origin: Origin,
  found: Parameters<typeof detailMessage>[0],
  deadline: number,
  compact = false,
  resolved?: Awaited<ReturnType<Context["routing"]["destination"]>> | null,
): Promise<Message> {
  const { env, routing } = context;
  const user = origin.user.id;
  const library =
    resolved === undefined
      ? await before(deadline, () => routing.destination(user, origin.server?.guild), 4000)
      : resolved;
  const { book, details } = found;
  const selectedFormat =
    details?.audio || details?.formats?.includes("audio") ? "audio" : details?.formats?.[0];
  const edition = editionOf(details, selectedFormat);
  const cards = origin.server?.canPost !== false;
  const render = (
    personal?: Parameters<typeof detailMessage>[2],
    offers?: BookDetails["offers"],
  ) => {
    const entry = { book, details: details && offers ? { ...details, offers } : details };
    if (compact) return pricingMessage(book.title, entry.details, personal);
    const reply = detailMessage(entry, true, personal);
    if (cards || !reply.embeds?.length) return reply;
    const panel = {
      ...reply,
      [PANEL]: detailMessage(entry, false, personal).content,
    };
    return panel;
  };
  if (library === "pending") return message(TEXT.linkPending);
  if (!library)
    return render(
      undefined,
      env.PUBLIC_STORE_PRICES === "off"
        ? undefined
        : await publicOffersForWork(details, env.GOOGLE_BOOKS_KEY),
    );
  const { asin: _asin, isbn: _isbn, ...common } = askedBook(book, details);
  const [asked = { title: book.title }] = fitting([
    {
      ...common,
      ...(selectedFormat ? { format: selectedFormat } : {}),
      ...(edition.asin ? { asin: edition.asin } : {}),
      ...(edition.isbn ? { isbn: edition.isbn } : {}),
    },
  ]);
  const question = { kind: "suits", book: asked } as const;
  const wait = Math.max(1, deadline - Date.now() - 2000);
  const personal = { library: library.name };
  const answer = await before(deadline, async () =>
    env.LIBRARIES.getByName(library.id).exchange(user, question, wait, library.agreement),
  ).catch(() => "offline" as const);
  if (typeof answer === "string" || answer.kind !== "suits") return render(personal);
  const offers =
    answer.held || env.PUBLIC_STORE_PRICES === "off"
      ? undefined
      : await publicOffersForWork(details, env.GOOGLE_BOOKS_KEY);
  if (
    (await before(
      deadline,
      () => routing.linkedName(user, library.id, library.agreement),
      2000,
    )) === undefined
  )
    return message(TEXT.linkChanged);
  // Older libraries may shop by title alone or ignore the requested format.
  // A quote or sample is usable only for an identified audiobook. Keep the
  // holding, match and independently verified public offers for other formats.
  const {
    offers: _quotes,
    price: _price,
    sample: _sample,
    discoverUrl: _discover,
    ...status
  } = answer;
  const suits = asked.format === "audio" && (asked.asin || asked.isbn) ? answer : status;
  return render({ ...personal, suits }, offers);
}

/** Defer a fresh private reply, even if the control was on a public club card. */
export async function onSuits(
  context: Context,
  origin: Origin,
  work: string | { readonly key: string },
  source?: Source,
  compact = false,
): Promise<FirstAnswer> {
  const deadline = Date.now() + GLOBAL_MS;
  if (
    !(await before(deadline, () => allowed(context.env.LIMIT_COMMANDS, origin.user.id), 1000).catch(
      () => false,
    ))
  )
    return say(TEXT.tooManyTries);
  const menu = source?.menu;
  // Each selection has its own private reply. A late catalog read or
  // delivery retry cannot overwrite a different choice on the same menu.
  context.later(
    before(deadline, () => selected(context, origin, work, deadline, compact))
      .catch(() => message(CLUB_TEXT.noDetails))
      .then((shown) => {
        const another =
          menu &&
          menu.options.length > 1 &&
          menu.options.some((o) => o.value === work) &&
          shown.components.length < 5 &&
          (shown.embeds?.length ||
            shown.components.length ||
            shown.content === CLUB_TEXT.noDetails);
        const response = another
          ? {
              ...shown,
              components: [...shown.components, { type: 1 as const, components: [menu] }],
            }
          : shown;
        return editAnswer(origin.application, origin.token, response, GLOBAL_EDIT_ATTEMPT_MS);
      }),
  );
  return { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
}
