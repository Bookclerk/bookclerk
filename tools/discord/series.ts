// One series at a time. Keep catalog and linked library selections separate.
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
import { MAX_BOOKS as MAX_LINKED, type Book } from "./frames.ts";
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
function credits(book: Pick<CatalogBook, "authors" | "authorNames">) {
  return (book.authorNames ?? [book.authors])
    .map((name) => normalized(name.replace(/^([^,]+),\s*([^,]+)$/u, "$2 $1")))
    .filter(Boolean);
}

/** Keep coauthored sequels but exclude other authors' identically named series. */
function sameAuthor(
  a: Pick<CatalogBook, "authors" | "authorNames">,
  b: Pick<CatalogBook, "authors" | "authorNames">,
) {
  if (!a.authors || !b.authors) return true;
  const authors = credits(a);
  return credits(b).some((author) => authors.includes(author));
}

/**
 * Resolve a linked library series from a series name or the strongest book.
 * The caller can search that same library once more by the confirmed name.
 *
 * @param query - Original series request.
 * @param books - Search hits visible to this patron.
 * @returns The series and a collector for its volumes, or undefined for a book fallback.
 */
export function librarySeries(query: string, books: readonly Book[]) {
  const part = (book: Book) => membership(book.series ?? "", book.seriesPosition);
  const credit = (book: Book) => ({ authors: book.authors.join(", "), authorNames: book.authors });
  const wanted = key(query);
  const requested = words(query);
  const first =
    books.find((book) => requested && words(part(book).name) === requested) ??
    books.find((book) => wanted && part(book).key === wanted) ??
    books[0];
  if (!first?.series) return undefined;
  const series = part(first);
  if (!series.key) return undefined;
  const subset = / (?:trilogy|tetralogy)$/.test(requested) ? requested : undefined;
  return {
    name: series.name,
    expand: requested !== words(series.name),
    members(other: readonly Book[]) {
      // A library's ordinary search can return neighbors. A series match
      // requires an actual membership and compatible credits on every row.
      const titles = new Set<string>();
      const positions = new Set<number>();
      return [...books, ...other]
        .flatMap((book) => {
          const { name, key: label, number } = part(book);
          if (label !== series.key || (subset && words(name) !== subset)) return [];
          if (!sameAuthor(credit(first), credit(book))) return [];
          const title = words(workTitle(book.title, label));
          if (!title || titles.has(title) || (number !== undefined && positions.has(number)))
            return [];
          titles.add(title);
          if (number !== undefined) positions.add(number);
          return [{ book, number }];
        })
        .sort((a, b) => (a.number ?? Infinity) - (b.number ?? Infinity))
        .slice(0, MAX_LINKED)
        .map(({ book }) => book);
    },
  };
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

/**
 * Some publishers shorten a series name to its first words. Accept that
 * alias only when the series field returns a first volume bearing the
 * full title and a second numbered work with the same short label and credit.
 */
function shortLabel(
  related: readonly Recommended[],
  choice: NonNullable<ReturnType<typeof resolve>>,
) {
  const main = choice.part.key;
  if (!choice.entry.book.authors) return undefined;
  const hits = related.filter(({ book }) => book.authors && sameAuthor(choice.entry.book, book));
  const anchor = hits.find(({ book }) => words(book.title) === main);
  if (!anchor) return undefined;
  const labels = memberships(anchor).filter(
    (part) => part.number === 1 && main.startsWith(part.key + " "),
  );
  if (new Set(labels.map((part) => part.key)).size !== 1) return undefined;
  const alias = labels[0]!.key;
  return hits.some(
    (hit) =>
      words(hit.book.title) !== main &&
      memberships(hit).some(
        (part) => part.key === alias && part.number !== undefined && part.number > 1,
      ),
  )
    ? alias
    : undefined;
}

/** Combine direct and field matches without repeating a work or a split edition. */
function collect(
  initial: readonly Recommended[],
  related: readonly Recommended[],
  choice: NonNullable<ReturnType<typeof resolve>>,
  subset: string | undefined,
) {
  const books = new Map<string, Member>();
  const alias = subset ? undefined : shortLabel(related, choice);
  const alternate: Member[] = [];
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
    if (!matches.length) {
      if (!related.includes(entry) || !book.authors || !choice.entry.book.authors) continue;
      if (parts.length) {
        const place = parts.find((part) => part.key === alias && part.number !== undefined);
        if (place) alternate.push({ ...entry, book: { ...book, title }, number: place.number });
        continue;
      }
    }
    // An exact subset tag may omit the place printed on the same
    // work's unqualified series label. Never borrow another subset's place.
    const number =
      matches.find((part) => part.number !== undefined)?.number ??
      (subset && matches.length
        ? parts.find((part) => words(part.name) === key(subset) && part.number !== undefined)
            ?.number
        : undefined);
    const normalized = words(title);
    const previous = books.get(normalized);
    if (!previous || (number !== undefined && previous.number === undefined))
      books.set(normalized, { ...entry, book: { ...book, title }, number });
  }
  for (const entry of alternate) {
    const title = words(entry.book.title);
    if (!books.has(title)) books.set(title, entry);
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
  purpose?: "series",
): Promise<Recommended[]> {
  const details = await bookDetails(
    env,
    clubs,
    books.map((book) => book.work),
    deadline,
    purpose,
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
 * A first volume can share its title with the entire series. When
 * the strongest work confirms just one series, use that series before
 * spending the caller's time on unrelated titles from the first page.
 */
async function exactMember(
  { env, clubs }: Context,
  books: readonly CatalogBook[],
  query: string,
  deadline: number,
): Promise<Recommended | undefined> {
  const book = books[0];
  const requested = words(query);
  const exact = book?.title.toLowerCase() === query.toLowerCase();
  if (
    !book?.authors ||
    books.length < 2 ||
    identifier(query) ||
    (!exact && words(book.title) !== requested.replace(/ (?:series|saga)$/, "")) ||
    /[:"]|\b(?:AND|OR|NOT)\b/.test(query)
  )
    return undefined;
  const details = await workMetadata(env, clubs, book.work, deadline).catch(() => undefined);
  const entry = { book, details };
  const keys = new Set(memberships(entry).map((part) => part.key));
  // A suffix supplied by the reader must agree with the work. A literal
  // title may instead identify a volume with a differently named parent.
  if (keys.size !== 1) return undefined;
  if (keys.has(key(query))) return entry;
  // A shorter label may be a competing series prefix. Let the other
  // ranked titles establish whether the full name is itself a series.
  const [parent] = keys;
  return exact && !requested.startsWith(parent + " ") ? entry : undefined;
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
    const now = Date.now();
    const remaining = deadline - now;
    // A confirmed series can use the bounded posting lookup even after a
    // cold first search. Keep at least two thirds of a short window for
    // details. Don't spend the final three seconds on another query.
    const regular = relatedDeadline(now, deadline);
    const until =
      regular ?? (choice && remaining >= 3000 ? now + Math.floor(remaining / 3) : undefined);
    if (!until || name.length < 2 || name.length > 120 || name.split(" ").length > 12)
      return undefined;
    // A confirmed member needs the literal series lookup to find its siblings.
    // Let a cold lookup use spare time beyond the related-title cap, leaving
    // five seconds for the detail batch. Keep the existing short-window rule.
    const fieldDeadline = siblings && regular !== undefined ? deadline - 5000 : until;
    return searchTheme(
      env,
      clubs,
      user.id,
      server?.guild,
      'series:"' + name + '"',
      fieldDeadline,
      siblings || !regular ? "siblings" : "rank",
    ).catch(() => undefined);
  };
  let related: Recommended[] = [];
  if (choice || !identifier(query)) {
    // A namesake from another author shouldn't displace the original
    // candidates or spend the remaining edition budget.
    const hits = (await expand(field, !!member))?.filter(
      (hit) => !member || (hit.work !== member.book.work && sameAuthor(member.book, hit)),
    );
    if (hits?.length) {
      if (member) {
        // Hydrate the anchor and its siblings together. Keep the anchor
        // even when a long series pushed it off the first field page.
        const [anchor, ...rest] = await load(
          context,
          [member.book, ...hits].slice(0, MAX_BOOKS),
          deadline,
          "series",
        );
        if (anchor && memberships(anchor).length) entries = [anchor];
        related = rest;
      } else {
        related = await load(context, additionalBooks(entries, hits, field), deadline);
      }
    }
  }
  if (member && !related.length) {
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
    let books = collect(entries, related, selected, subset);
    // Field hits can still turn out to be another series by the same
    // author, or duplicate editions. Check untried ranked candidates
    // only if no sibling survived the full membership checks.
    if (member && related.length && books.length < 2 && Date.now() < deadline) {
      const seen = new Set([...entries, ...related].map(({ book }) => book.work));
      const missing = result.books.filter(
        (book) => !seen.has(book.work) && sameAuthor(selected.entry.book, book),
      );
      if (missing.length) {
        const extra = await load(context, missing, deadline);
        books = collect([...entries, ...extra], related, selected, subset);
      }
    }
    if (books.length) {
      const labels = books.flatMap(memberships).filter((part) => part.key === selected.part.key);
      const label =
        labels.find((part) => words(part.name) === requested)?.name ??
        labels.find((part) => words(part.name) === field)?.name ??
        selected.part.name;
      return seriesResults(label, seriesMenu(books), 0, books.slice(0, SERIES_PAGE));
    }
  }
  if (!entries[0]) return message(TEXT.noSeries);
  const { book, details } = entries[0];
  const fallback = publicBook(
    { book, details: await withStores(env, book, details, deadline, "public") },
    cards,
  );
  return { ...fallback, content: TEXT.seriesFallback };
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
