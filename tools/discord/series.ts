// One public series at a time. Work ids go to the existing private details
// handler. The series query never asks a reader's library for information.
import { withStores } from "./store-selection.ts";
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
  workMetadata,
  type BookDetails,
  type CatalogBook,
} from "./catalog.ts";
import { editAnswer } from "./discord.ts";
import type { Origin } from "./interactions.ts";
import { relatedDeadline } from "./recommend.ts";
import { catalogMessage, TEXT, type Recommended } from "./render.ts";
import { seriesResults } from "./render-books.ts";
import {
  EPHEMERAL,
  SERIES_PAGE,
  message,
  oneLine,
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

/** Compare complete names and allow only words inside generated field phrases. */
function normalized(text: string): string {
  return (
    text
      .normalize("NFKD")
      .toLowerCase()
      .replaceAll("&", " and ")
      .replaceAll(/\p{M}|['’]/gu, "")
      .match(/[\p{L}\p{N}]+/gu) ?? []
  ).join(" ");
}

/** Ignore a leading article on titles, but preserve authors' initials. */
function words(text: string): string {
  return normalized(text).replace(/^(?:the|an?) /, "");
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
  // Favor clean labels for ambiguous titles. The display can intentionally
  // coalesce a saga and trilogy that share volume numbers, so also retain
  // the exact raw memberships for readers requesting a specific subset.
  const parts = [...(details?.display?.seriesParts ?? []), ...(details?.seriesParts ?? [])].map(
    ({ name, place }) => membership(name, place),
  );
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

/** A catalog credit can use "Surname, Given" order. A comma never creates another author. */
function credits(book: CatalogBook) {
  return (book.authorNames ?? [book.authors])
    .map((name) => normalized(name.replace(/^([^,]+),\s*([^,]+)$/u, "$2 $1")))
    .filter(Boolean);
}

/** Keep coauthored sequels but exclude other authors' identically named series. */
function sameAuthor(a: CatalogBook, b: CatalogBook) {
  if (!a.authors || !b.authors) return true;
  const authors = credits(a);
  return credits(b).some((author) => authors.includes(author));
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

/** A complete selector for private details. Never use the result rank as a position. */
function seriesMenu(books: readonly Member[]): MenuComponent {
  return {
    type: 3,
    custom_id: "suits",
    placeholder: "Choose a book for private details",
    min_values: 1,
    max_values: 1,
    options: books.map(({ book, number }) => {
      const prefix = number === undefined ? "" : "Book " + String(number) + " · ";
      return {
        value: book.work,
        label: oneLine(prefix + book.title, 100),
        ...(book.authors ? { description: oneLine(book.authors, 100) } : {}),
      };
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
function additionalBooks(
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

/**
 * An exact member title can name its parent on the work itself. Probe
 * only that work. If a subseries competes with its parent or the title
 * names the series too, the full batch must decide which books belong.
 */
async function exactMember(
  { env, clubs }: Context,
  books: readonly CatalogBook[],
  query: string,
  deadline: number,
): Promise<Recommended | undefined> {
  const book = books[0];
  if (
    !book?.authors ||
    books.length < 2 ||
    identifier(query) ||
    book.title.toLowerCase() !== query.toLowerCase() ||
    /[:"]|\b(?:AND|OR|NOT)\b/.test(query)
  )
    return undefined;
  const details = await workMetadata(env, clubs, book.work, deadline).catch(() => undefined);
  const entry = { book, details };
  const keys = new Set(memberships(entry).map((part) => part.key));
  return keys.size === 1 && !keys.has(key(query)) ? entry : undefined;
}

/** One ranked query, optionally followed by one metered, literal field query. */
async function answer(context: Context, origin: Origin, query: string): Promise<Message> {
  const { env, clubs } = context;
  const { user, server } = origin;
  const deadline = Date.now() + GLOBAL_MS;
  const result = await searchCatalog(env, clubs, user.id, server?.guild, query, deadline);
  if (typeof result === "string") return catalogMessage(result);
  const member = result.titlesOnly
    ? undefined
    : await exactMember(context, result.books, query, deadline);
  let entries = member ? [member] : await load(context, result.books, deadline);
  const choice = resolve(entries, query);
  // A reader explicitly asking for a trilogy should not get its later sequels.
  const requested = words(query);
  const subset = / (?:trilogy|tetralogy)$/.test(requested) ? requested : undefined;
  let field = subset ?? choice?.part.key ?? key(query);
  const expand = async (name: string, siblings: boolean) => {
    const until = relatedDeadline(Date.now(), deadline);
    if (!until || name.length < 2 || name.length > 120 || name.split(" ").length > 12)
      return undefined;
    return searchTheme(
      env,
      clubs,
      user.id,
      server?.guild,
      'series:"' + name + '"',
      until,
      siblings ? "siblings" : "rank",
    ).catch(() => undefined);
  };
  let related: Recommended[] = [];
  let loadedMembers = false;
  if (choice || !identifier(query)) {
    const hits = await expand(field, !!member);
    if (hits?.length) {
      if (member) {
        // Hydrate the anchor and its siblings together. Keep the anchor
        // even when a long series pushed it off the first field page.
        const siblings = hits.filter((hit) => hit.work !== member.book.work);
        const [anchor, ...rest] = await load(
          context,
          [member.book, ...siblings].slice(0, MAX_BOOKS),
          deadline,
        );
        if (anchor && memberships(anchor).length) entries = [anchor];
        related = rest;
        loadedMembers = true;
      } else {
        related = await load(context, additionalBooks(entries, hits, field), deadline);
      }
    }
  }
  if (member && !loadedMembers) {
    // Preserve the original projection when expansion is unavailable.
    const fallback = await load(context, result.books, deadline);
    if (resolve(fallback, query)) entries = fallback;
  }
  const selected = (member ? resolve(entries, query) : choice) ?? resolve(related, query);
  if (member && selected && selected.part.key !== choice?.part.key) {
    // A numbered edition can supersede an unnumbered work-level tag.
    // Never reuse field-only evidence from the other series. Allow one
    // metered correction inside the original budget, without recursion.
    const corrected = subset ?? selected.part.key;
    if (corrected !== field) {
      field = corrected;
      const hits = await expand(field, true);
      related = hits?.length
        ? await load(context, additionalBooks(entries, hits, field), deadline)
        : [];
    }
  }
  const cards = server?.canPost !== false;
  if (selected) {
    const books = collect(entries, related, selected, subset);
    if (books.length) {
      const labels = books.flatMap(memberships).filter((part) => part.key === selected.part.key);
      const label = labels.find((part) => words(part.name) === field)?.name ?? selected.part.name;
      return seriesResults(label, seriesMenu(books), 0, books.slice(0, SERIES_PAGE));
    }
  }
  if (!entries[0]) return message("I couldn’t find a matching series or book.");
  const { book, details } = entries[0];
  const fallback = publicBook(
    { book, details: await withStores(env, book, details, deadline, "public") },
    cards,
  );
  return { ...fallback, content: "I couldn’t confirm a series. Here’s the closest book." };
}

/**
 * Share one public catalog series. A selection starts the reader's own private reply.
 *
 * @param context - Catalog bindings, quotas and deferred work.
 * @param origin - The interaction to answer.
 * @param query - Series name, member title or book identifier.
 * @param hidden - Whether to keep this lookup private.
 * @returns The acknowledgement sent before any catalog reads finish.
 */
export function seriesSearch(
  context: Context,
  origin: Origin,
  query: string,
  hidden = false,
): FirstAnswer {
  context.later(
    answer(context, origin, query)
      .catch(() => message(TEXT.searchUnavailable))
      .then((data) => editAnswer(origin.application, origin.token, data, GLOBAL_EDIT_ATTEMPT_MS)),
  );
  return { type: RESPONSE.deferred, data: { flags: hidden ? EPHEMERAL : 0 } };
}
