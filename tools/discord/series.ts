// One public series at a time. Work ids go to the existing private details
// handler. The series query never asks a reader's library for information.
import {
  GLOBAL_EDIT_ATTEMPT_MS,
  GLOBAL_MS,
  RESPONSE,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import {
  MAX_BOOKS,
  bookDetails,
  catalogIdentifier,
  searchCatalog,
  searchTheme,
  type BookDetails,
  type CatalogBook,
} from "./catalog.ts";
import { editAnswer } from "./discord.ts";
import { PANEL } from "./discovery-layout.ts";
import type { Origin } from "./interactions.ts";
import { relatedDeadline } from "./recommend.ts";
import { catalogMessage, TEXT, type Recommended } from "./render.ts";
import {
  COLOR,
  message,
  oneLine,
  plain,
  type MenuComponent,
  type Message,
} from "./render-parts.ts";
import { publicBook } from "./render-public.ts";

/** A catalog membership, with no inferred position when the evidence is missing. */
interface Membership {
  /** The public label. */
  readonly name: string;
  /** Name without article and conventional series suffixes. */
  readonly key: string;
  /** Decimal position when explicitly recorded. */
  readonly number: number | undefined;
}

/** Normalize comparisons and allow only words inside the generated field phrase. */
function words(text: string): string {
  return (
    text
      .normalize("NFKD")
      .toLowerCase()
      .replaceAll("&", " and ")
      .replaceAll(/\p{M}|['’]/gu, "")
      .match(/[\p{L}\p{N}]+/gu) ?? []
  )
    .join(" ")
    .replace(/^(?:the|an?) /, "");
}

/** Editions may call the first three a trilogy and the whole series a saga. */
function key(name: string): string {
  return words(name).replace(/ (?:series|saga|trilogy|tetralogy)$/, "");
}

/** Roman numerals occur in older publisher statements. */
const ROMAN = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];

/** Some older editions carry an explicit book marker in the name instead of place. */
function membership(name: string, place?: string): Membership {
  const marker = /[ ,–—-]+\[?(?:book |bk\.? |#)(\d{1,5}(?:\.\d{1,3})?|[ivx]{1,4})\]?$/iu.exec(name);
  if (marker && !place) {
    name = name.slice(0, marker.index).trim();
    place = marker[1];
  }
  const index = ROMAN.indexOf(place?.toUpperCase() ?? "");
  const number =
    index >= 0
      ? index + 1
      : place && /^\d{1,5}(?:\.\d{1,3})?$/.test(place)
        ? Number(place)
        : undefined;
  return { name, key: key(name), number };
}

/** Typed catalog tags can confirm membership even when an edition was not sampled. */
function memberships({ details }: Recommended): Membership[] {
  const parts = (details?.seriesParts ?? []).map(({ name, place }) => membership(name, place));
  for (const genre of details?.genres ?? []) {
    if (/^series:/iu.test(genre))
      parts.push(membership(genre.slice(7).replaceAll("_", " ").trim()));
  }
  return parts.filter((part) => part.key);
}

/** A plain ten-letter title also passes the ASIN shape check. */
function identifier(query: string) {
  const id = catalogIdentifier(query);
  return id !== undefined && (id !== "asin" || /\d/.test(query));
}

/** A numbered membership outweighs a subject tag naming an overlapping subseries. */
function resolve(entries: readonly Recommended[], query: string) {
  const wanted = key(query);
  const choices = entries.flatMap((entry) => memberships(entry).map((part) => ({ entry, part })));
  const matches = choices.filter(({ part }) => part.key === wanted);
  const numbered = matches.find(({ part }) => part.number !== undefined);
  if (numbered) return numbered;
  const title = words(query);
  const exact = identifier(query)
    ? entries[0]
    : entries.find(
        (entry) =>
          words(entry.book.title) === title ||
          memberships(entry).some((part) => words(workTitle(entry.book.title, part.key)) === title),
      );
  if (matches[0] && matches[0].entry !== exact) return matches[0];
  const member = choices.filter(({ entry }) => entry === exact);
  return member.find(({ part }) => part.number !== undefined) ?? matches[0] ?? member[0];
}

/** Keep coauthored sequels but exclude other authors' identically named series. */
function sameAuthor(a: CatalogBook, b: CatalogBook) {
  const authors = a.authors.split(", ").map(words);
  return (
    !a.authors ||
    !b.authors ||
    b.authors.split(", ").some((author) => authors.includes(words(author)))
  );
}

/** One selectable work. Unnumbered books follow the books with known places. */
type Member = Recommended & Pick<Membership, "number">;

/** Omit split recordings and collected editions. Drop a redundant series subtitle. */
function workTitle(title: string, series: string): string {
  if (
    /\b(?:omnibus|box(?:ed)? ?set|companion|colou?ring book|artist edition|part (?:one|two|\d+))\b|\d+\s*(?:\/|of |[-–])\s*\d+[)\]]?$/iu.test(
      title,
    )
  )
    return "";
  const subtitle = /\s+\(([^()]+)\)$/u.exec(title);
  if (subtitle && membership(subtitle[1]!).key === series) return title.slice(0, subtitle.index);
  return title;
}

/** Combine direct and field matches without repeating a work or a split edition. */
function collect(
  initial: readonly Recommended[],
  related: readonly Recommended[],
  choice: NonNullable<ReturnType<typeof resolve>>,
  subset: string | undefined,
) {
  const books = new Map<string, Member>();
  for (const entry of [...initial, ...related]) {
    const { book } = entry;
    const title = workTitle(book.title, choice.part.key);
    if (!title || !sameAuthor(choice.entry.book, book)) continue;
    const parts = memberships(entry);
    const matches = parts.filter((part) =>
      subset ? words(part.name) === subset : part.key === choice.part.key,
    );
    // A field hit alone supports membership only with matching authors
    // and no conflicting catalog metadata.
    if (
      !matches.length &&
      (parts.length || !related.includes(entry) || !book.authors || !choice.entry.book.authors)
    )
      continue;
    const number = matches.find((part) => part.number !== undefined)?.number;
    const normalized = words(title);
    const previous = books.get(normalized);
    if (!previous || (number !== undefined && previous.number === undefined))
      books.set(normalized, { ...entry, book: { ...book, title }, number });
  }
  // Keep the highest ranked edition of each position across translations.
  const seen = new Set<string | number>();
  return [...books.values()]
    .filter(({ book, number }) => {
      if (seen.has(book.work) || (number !== undefined && seen.has(number))) return false;
      seen.add(book.work);
      if (number !== undefined) seen.add(number);
      return true;
    })
    .sort((a, b) => (a.number ?? Infinity) - (b.number ?? Infinity))
    .slice(0, MAX_BOOKS);
}

/** A single card and a selector with the same labels and order, even without embeds. */
function card(name: string, books: readonly Member[], cards: boolean): Message {
  const title = plain(name, 90);
  const by = books[0]?.book.authors;
  const count = String(books.length) + (books.length === 1 ? " book found" : " books found");
  const heading = [by ? plain(by, 75) : "", count].filter(Boolean).join(" · ");
  const options: MenuComponent["options"][number][] = [];
  const lines = [heading, ""];
  let unknown = false;
  for (const { book, number } of books) {
    if (number === undefined && !unknown) {
      lines.push("**Position not listed**");
      unknown = true;
    }
    const prefix = number === undefined ? "" : String(number);
    lines.push((prefix ? "**" + prefix + "** · " : "• ") + plain(book.title, 60));
    options.push({
      value: book.work,
      label: oneLine((prefix ? "Book " + prefix + " · " : "") + book.title, 100),
      ...(book.authors ? { description: oneLine(book.authors, 100) } : {}),
    });
  }
  const cover = books[0]?.details?.cover;
  const description = lines.join("\n");
  const menu: MenuComponent = {
    type: 3,
    custom_id: "suits",
    placeholder: "Choose a book for private details",
    min_values: 1,
    max_values: 1,
    options,
  };
  return {
    ...message(""),
    flags: 0,
    embeds: [{ title, description, color: COLOR, ...(cover ? { thumbnail: { url: cover } } : {}) }],
    components: [{ type: 1, components: [menu] }],
    ...(cards
      ? {}
      : {
          [PANEL]: "**" + title + "**\n" + heading + "\nChoose a book below for private details.",
        }),
  };
}

/** Keep ranked titles usable through a temporary failure of the metadata service. */
async function load(
  { env, clubs }: Context,
  books: readonly CatalogBook[],
  deadline: number,
): Promise<Recommended[]> {
  const details = await bookDetails(
    env,
    clubs,
    books.map((book) => book.work),
    deadline,
  ).catch(() => new Map<string, BookDetails>());
  return books.map((book) => ({ book, details: details.get(book.work) }));
}

/**
 * Reserve the catalog's shared edition sample for new members and missing positions.
 *
 * @param entries - First search results with the details already fetched.
 * @param hits - Ranked hits for the series field.
 * @param field - Normalized series name inside the quoted field expression.
 * @returns Unresolved works in catalog order for the second metadata batch.
 */
export function additionalBooks(
  entries: readonly Recommended[],
  hits: readonly CatalogBook[],
  field: string,
): readonly CatalogBook[] {
  const numbered = new Set(
    entries
      .filter((entry) =>
        memberships(entry).some(
          (part) => part.number !== undefined && (part.key === field || words(part.name) === field),
        ),
      )
      .map(({ book }) => book.work),
  );
  return hits.filter((book) => !numbered.has(book.work));
}

/** One ranked query, optionally followed by one metered, literal field query. */
async function answer(context: Context, origin: Origin, query: string): Promise<Message> {
  const { env, clubs } = context;
  const { user, server } = origin;
  const deadline = Date.now() + GLOBAL_MS;
  const result = await searchCatalog(env, clubs, user.id, server?.guild, query, deadline);
  if (typeof result === "string") return catalogMessage(result);
  const entries = await load(context, result.books, deadline);
  const choice = resolve(entries, query);
  // A reader explicitly asking for a trilogy should not get its later sequels.
  const requested = words(query);
  const subset = / (?:trilogy|tetralogy)$/.test(requested) ? requested : undefined;
  const field = subset ?? choice?.part.key ?? key(query);
  const until = relatedDeadline(Date.now(), deadline);
  let related: Recommended[] = [];
  if (
    until &&
    field.length >= 2 &&
    field.length <= 120 &&
    field.split(" ").length <= 12 &&
    (choice || !identifier(query))
  ) {
    const hits = await searchTheme(
      env,
      clubs,
      user.id,
      server?.guild,
      'series:"' + field + '"',
      until,
      false,
    ).catch(() => undefined);
    if (hits?.length)
      related = await load(context, additionalBooks(entries, hits, field), deadline);
  }
  const selected = choice ?? resolve(related, query);
  const cards = server?.canPost !== false;
  if (selected) {
    const books = collect(entries, related, selected, subset);
    if (books.length) {
      const labels = books.flatMap(memberships).filter((part) => part.key === selected.part.key);
      const label = labels.find((part) => words(part.name) === field)?.name ?? selected.part.name;
      return card(label, books, cards);
    }
  }
  if (!entries[0]) return message("I couldn’t find a matching series or book.");
  const fallback = publicBook(entries[0], cards);
  return { ...fallback, content: "I couldn’t confirm a series. Here’s the closest book." };
}

/**
 * Share one public catalog series. A selection starts the reader's own private reply.
 *
 * @param context - Catalog bindings, quotas and deferred work.
 * @param origin - The interaction to answer.
 * @param query - Series name, member title or book identifier.
 * @returns The public acknowledgement sent before any catalog reads finish.
 */
export function seriesSearch(context: Context, origin: Origin, query: string): FirstAnswer {
  context.later(
    answer(context, origin, query)
      .catch(() => message(TEXT.searchUnavailable))
      .then((data) => editAnswer(origin.application, origin.token, data, GLOBAL_EDIT_ATTEMPT_MS)),
  );
  return { type: RESPONSE.deferred, data: { flags: 0 } };
}
