// Discovery messages. Lists contain display metadata and selection handles only.
// Only the private detail path accepts holdings, library links or prices.

import { priceKey } from "./price-key.ts";
import { LIST, MORE, RADAR, resultItem, type BookPage } from "./discovery-layout.ts";
import type { BookDetails, CatalogBook } from "./catalog.ts";
import {
  isCover,
  isOfferUrl,
  type Book,
  type BookList,
  type Format,
  type Suits,
} from "./frames.ts";
import { storeAccess, validIsbn, type Access } from "./render-offers.ts";
import {
  COLOR,
  SERIES_PAGE,
  duration,
  MAX_CONTENT,
  message,
  oneLine,
  plain,
  type ActionRow,
  type ButtonComponent,
  type Embed,
  type MenuComponent,
  type Message,
} from "./render-parts.ts";

/** A ranked work plus any optional facts that arrived in time. */
export interface Recommended {
  /** Catalog identity and display names. */
  readonly book: CatalogBook;
  /** Public metadata only. */
  readonly details: BookDetails | undefined;
}

/** Display names shared by result rows and work details. */
const FORMATS = { audio: "Audiobook", ebook: "Ebook", print: "Print" } as const;

/** One compact card for each of the club's nomination buttons. */
const CLUB_SIZE = 5;

/** Fields used by either list without any private pricing information. */
interface Listing {
  /** Catalog work ID or an expiring, sealed library selection handle. */
  readonly handle: string | undefined;
  /** Title in plain text. */
  readonly title: string;
  /** Author names, comma-separated. */
  readonly authors: string;
  /** Series with its position, if known. */
  readonly series: string;
  /** Short genre labels from the catalog. */
  readonly genres: string;
  /** Confirmed formats only. */
  readonly formats: readonly Format[];
  /** Narrators of the audiobook edition. */
  readonly narrators: string;
  /** Audiobook duration in minutes, if known. */
  readonly minutes: number | undefined;
  /** Publication date as supplied by the catalog. */
  readonly published: string;
  /** Synopsis before truncating for a particular view. */
  readonly description: string;
  /** A public catalog attachment or a validated library image. */
  readonly cover: string | undefined;
}

/**
 * Normalizes public metadata for a list or the expanded view.
 *
 * @param entry - The ranked book, optionally enriched.
 * @returns Display fields that are safe to include in a public message after escaping.
 */
function catalogListing({ book, details }: Recommended): Listing {
  const formats = new Set<Format>();
  if (details?.audio) formats.add("audio");
  for (const format of details?.formats ?? []) formats.add(format);
  for (const edition of details?.editions ?? []) formats.add(edition.format);
  const cover = details?.cover;
  const display = details?.display ?? details;
  return {
    handle: book.work,
    title: book.title,
    authors: book.authors,
    series: display?.series ?? "",
    genres: (display?.genres ?? [])
      .filter((g) => !/^(?:series|franchise|form):/i.test(g))
      .map((g) => g.replace(/^genre:\s*/i, ""))
      .filter(
        (g, i, all) =>
          g.length <= 36 && all.findIndex((other) => other.toLowerCase() === g.toLowerCase()) === i,
      )
      .slice(0, 4)
      .join(", "),
    formats: [...formats],
    narrators: details?.narrators?.join(", ") ?? "",
    minutes: details?.minutes,
    published: details?.unspecified?.imprint || details?.published || "",
    description: details?.description ?? "",
    // Only the delivery layer can turn a catalog cover number into an upload.
    cover:
      cover !== undefined && /^attachment:\/\/cover-[1-9][0-9]*\.jpg$/.test(cover)
        ? cover
        : undefined,
  };
}

/**
 * Normalizes one book in a private reply from a library.
 *
 * @param book - The library's answer.
 * @returns Metadata without the library link.
 */
function localListing(book: Book): Listing {
  return {
    handle: book.workId && /^[A-Za-z0-9_-]{44,91}$/.test(book.workId) ? book.workId : undefined,
    title: book.title,
    authors: book.authors.join(", "),
    series:
      book.series && book.seriesPosition
        ? `${book.series} · Book ${book.seriesPosition}`
        : (book.series ?? ""),
    genres: "",
    formats: book.formats ?? [],
    narrators: book.narrators?.join(", ") ?? "",
    minutes: book.minutes,
    published: "",
    description: book.description ?? "",
    cover: isCover(book.cover) && isOfferUrl(book.cover) ? book.cover : undefined,
  };
}

/** A public selector is derived only from the displayed title and author. */
async function sharedListing(book: Book): Promise<Listing> {
  const item = localListing(book);
  return { ...item, handle: await priceKey(item.title, item.authors) };
}

/**
 * Skip at most eight lines of opening dialogue when narration follows.
 * Fail back to the whole passage if no narrative sentence is evident.
 *
 * @param prose - Short-preview text with whitespace already collapsed.
 * @returns The passage starting at the first narrative sentence.
 */
function narrativeStart(prose: string): string {
  let rest = prose;
  for (let i = 0; i < 8; i++) {
    const quote = /^["“][^"”]{1,500}["”]/u.exec(rest);
    if (!quote) break;
    const after = rest.slice(quote[0].length);
    const attribution = /^[^"“]{0,90}? (?=["“]|\p{Lu}[^"“”]{60})/u.exec(after);
    if (!attribution) break;
    rest = after.slice(attribution[0].length);
    if (!/^["“]/u.test(rest)) return rest;
  }
  return prose;
}

/**
 * Trims a synopsis at a useful break and escapes it within a final wire budget.
 *
 * @param value - Untrusted synopsis.
 * @param limit - Maximum source length in UTF-16 code units.
 * @param budget - Maximum escaped length in UTF-16 code units.
 * @returns A bounded plain excerpt.
 */
function synopsis(value: string, limit: number, budget: number): string {
  // Open Library often appends a cross-reference list to the actual synopsis.
  const prose = value
    .split(
      /(?:also contained in|also collected in|also available in|related works)\s*:|\[\d{1,3}\]:\s*https?:/i,
      1,
    )[0]!
    .replace(/\[([^\]]{1,200})\](?:\(https?:\/\/[^\s)]{1,512}\)|\[\d{1,3}\])/gi, "$1")
    .replace(/https?:\/\/\S+/gi, "")
    .replace(/(?:^|\s)\*([^*]{1,300})\*(?=\s|$)/gu, " $1")
    .replace(/(?<!-)-{3,}\s*$/, "")
    .replace(/From the (?:Hardcover|Paperback|eBook) edition\.\s*$/i, "")
    .replace(/([a-z]{3})([.!?])(?=[A-Z][a-z])/g, "$1$2 ");
  // A leading dialogue excerpt can consume a whole phone card. Keep it in the
  // full synopsis and prefer the first narrative sentence in short previews.
  const narrative =
    limit <= 300
      ? narrativeStart(
          prose
            .replace(/\s+/gu, " ")
            .trim()
            .replace(/^["“]?With (?:shades|echoes) of [^.]{30,300}\. (?=\p{Lu}.{60})/u, "")
            .replace(/^["“]([^"“”]{40,3000})["”](?:--)?$/u, "$1"),
        )
      : prose;
  let short = oneLine(narrative, limit);
  if (limit <= 200 && short.endsWith("…")) {
    const sentence = short.match(/^.{50,}[.!?](?= )/u)?.[0];
    if (sentence) short = sentence;
  }
  if (plain(short, limit).length > budget) short = oneLine(short, Math.floor(budget / 2));
  const space = short.lastIndexOf(" ");
  if (short.endsWith("…") && space > short.length * 0.75) short = short.slice(0, space) + "…";
  return plain(short, limit);
}

/**
 * Creates one numbered card without leaking any private metadata.
 * At most ten cards fit because each uses at most 590 UTF-16 code units.
 *
 * @param item - Public or private list fields.
 * @param index - Position in the result set, starting at zero.
 * @returns A compact embed suitable for mobile.
 */
function previewCard(item: Listing, index: number): Embed {
  const title = `${String(index + 1)}. ${plain(item.title, 78)}`;
  const by = item.authors ? `by ${plain(item.authors, 48)}` : "";
  const formats = item.formats.map((f) => FORMATS[f]).join(" · ");
  const facts = [plain(item.series, 48), formats].filter(Boolean).join(" · ");
  const metadata = [by, facts].filter(Boolean).join("\n");
  const about = synopsis(item.description, 140, 580 - title.length - metadata.length);
  const description = [metadata, about].filter(Boolean).join("\n");
  return {
    title,
    color: COLOR,
    ...(description ? { description } : {}),
    ...(item.cover ? { thumbnail: { url: item.cover } } : {}),
  };
}

/**
 * Creates direct buttons for visible books, then a menu for every addressable
 * book. Numbering always follows the original result order.
 *
 * @param entries - Books, optionally with sealed handles for private selection.
 * @param local - Whether to use library-only handlers.
 * @param shown - Number of direct detail buttons.
 * @param club - Whether club members can nominate a book from this message.
 * @returns At most two direct rows and one single-select menu.
 */
function controls(
  entries: readonly Listing[],
  local: boolean | "shared",
  shown: number,
  club: boolean,
): ActionRow[] {
  const action = local === "shared" ? "price" : local ? "ld" : "suits";
  const direct: ButtonComponent[] = [];
  const nominations: ButtonComponent[] = [];
  const options: MenuComponent["options"][number][] = [];
  const seen = new Set<string>();
  for (const [index, item] of entries.entries()) {
    const id = item.handle;
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const n = String(index + 1);
    const description = oneLine([item.authors, item.series].filter(Boolean).join(" · "), 100);
    options.push({
      label: oneLine(`${n}. ${item.title}`, 100),
      value: id,
      ...(description ? { description } : {}),
    });
    if (index < shown)
      direct.push({
        type: 2,
        style: 2,
        label: `Details ${n}`,
        custom_id: (action === "suits" ? "details" : action) + ":" + id,
      });
    if (club)
      nominations.push({ type: 2, style: 2, label: `Nominate ${n}`, custom_id: "nominate:" + id });
  }
  const rows: ActionRow[] = [];
  if (direct.length) rows.push({ type: 1, components: direct });
  if (nominations.length) rows.push({ type: 1, components: nominations });
  if (options.length)
    rows.push({
      type: 1,
      components: [
        {
          type: 3,
          custom_id: action,
          placeholder:
            options.length > shown
              ? `View all ${String(options.length)} books · private details`
              : "Choose a book for private details",
          min_values: 1,
          max_values: 1,
          options,
        },
      ],
    });
  return rows;
}

/**
 * Lists ranked public works, or books in a private library. The select keeps
 * the original source order even when only the first few cards are visible.
 *
 * @param header - Safe Markdown.
 * @param entries - Up to ten books.
 * @param cards - Whether Discord permits embeds.
 * @param source - Which handlers and visible result count to use.
 * @param club - Whether to show nomination controls.
 * @returns A message for the existing response's original visibility.
 */
function results(
  header: string,
  entries: readonly Listing[],
  cards: boolean,
  source: "theme" | "personal" | "shared",
  club = false,
  heading?: string,
): Message {
  const local = source === "shared" ? "shared" : source === "personal";
  const shown = CLUB_SIZE;
  const components = controls(entries, local, shown, club);
  const selector = components.at(-1)?.components[0];
  const menu =
    selector?.type === 3 && selector.options.length === entries.length ? selector : undefined;
  // Shared recommendations can use native sections without Embed Links.
  // If a missing or duplicate credit prevents that, keep every title in text.
  if (!cards && !(source === "shared" && menu)) {
    const lines = entries.map(({ title, authors }, i) => {
      const by = authors ? ` by ${plain(authors, 30)}` : "";
      return `${String(i + 1)}. **${plain(title, 46)}**${by}`;
    });
    // Preserve every title first, then spend spare space on the leading
    // books' known formats, series and short synopses.
    let free = MAX_CONTENT - [header, ...lines].join("\n").length;
    for (const [i, item] of entries.slice(0, shown).entries()) {
      const summary = [plain(item.series, 48), ...item.formats.map((f) => FORMATS[f])]
        .filter(Boolean)
        .join(" · ");
      if (summary && free > summary.length) {
        lines[i] += "\n" + summary;
        free -= summary.length + 1;
      }
      if (item.description && free > 55) {
        const about = synopsis(item.description, 95, free - 1);
        lines[i] += "\n" + about;
        free -= about.length + 1;
      }
    }
    return { ...message([header, ...lines].join("\n")), components };
  }
  // Earlier libraries may not have supplied a selection handle for every
  // item. Keep those books visible even when there is no menu to open them.
  const visible = local && entries.some((x) => !x.handle) ? entries : entries.slice(0, shown);
  const hint =
    visible.length < entries.length
      ? `\n-# Showing ${String(visible.length)} of ${String(entries.length)} · Choose any book below.`
      : "";
  const legacy = {
    ...message(header + hint),
    flags: 0,
    embeds: visible.map(previewCard),
    components,
  };
  if (!menu || visible.length > shown) return legacy;
  return layout(legacy, visible, {
    title: heading ?? "## " + header + "\n-# Private",
    menu,
    offset: 0,
    club,
    theme: true,
  });
}

/** Attach the visible book sections to the classic rendering for delivery. */
function layout(
  message: Message,
  visible: readonly Listing[],
  page: Omit<BookPage, "rows">,
): Message {
  const rows = visible.map((item) =>
    resultItem(
      item.title,
      item.authors,
      item.series.replace(/ #([^,]+)/g, " · Book $1") || item.genres || item.published,
      item.formats.map((f) => FORMATS[f]).join(" · "),
      synopsis(item.description, page.theme ? 142 : 165, page.theme ? 232 : 320),
      (page.menu.custom_id === "suits" ? "details" : page.menu.custom_id) + ":" + item.handle!,
    ),
  );
  const result = { ...message, [LIST]: { ...page, rows } };
  return result;
}

/**
 * Present one series in reading order. Its public selector keeps the
 * catalog positions when later pages refresh each work independently.
 *
 * @param name - Series name or a private continuation heading.
 * @param menu - All volumes offered on this result.
 * @param offset - First visible menu entry, zero-based.
 * @param books - Up to five entries for this page in menu order.
 * @returns Individual cards and one menu with private details.
 */
export function seriesResults(
  name: string,
  menu: MenuComponent,
  offset: number,
  books: readonly Recommended[],
): Message {
  const count = menu.options.length;
  const label = String(count) + (count === 1 ? " book found" : " books found");
  const title = "## " + plain(name, 90) + "\n-# " + label;
  const visible = books.slice(0, SERIES_PAGE).map(catalogListing);
  const rows = visible.map((item, i) => {
    const choice = menu.options[offset + i]!;
    const number = /^Book (\d{1,5}(?:\.\d{1,3})?) · /u.exec(choice.label)?.[1];
    return resultItem(
      item.title,
      item.authors || choice.description || "",
      number ? "Book " + number : "Position not listed",
      item.formats.map((format) => FORMATS[format]).join(" · "),
      synopsis(item.description, 142, 232),
      "details:" + choice.value,
    );
  });
  const reply = {
    ...message(title),
    flags: 0,
    embeds: rows.map(({ heading, excerpt }, i) => {
      const cover = visible[i]?.cover;
      const facts = heading.split("\n").slice(1);
      return {
        title: plain(visible[i]!.title, 78),
        description: [...facts, excerpt].filter(Boolean).join("\n"),
        color: COLOR,
        ...(cover ? { thumbnail: { url: cover } } : {}),
      };
    }),
    components: [{ type: 1 as const, components: [menu] }],
    [LIST]: { title, rows, menu, offset, club: false, theme: false, series: true },
  };
  return reply;
}

/**
 * Renders private suggestions from a linked library.
 *
 * @param heading - Safe heading including the library name.
 * @param list - Books from the library.
 * @param cards - Whether Discord permits embeds.
 * @param fallback - Bounded legacy list when no enhancements are possible.
 * @returns A private response with local selection handles when supplied.
 */
export function libraryResults(
  heading: string,
  list: BookList,
  cards: boolean,
  fallback: string,
): Message {
  const entries = list.books.slice(0, CLUB_SIZE).map(localListing);
  if (!entries.some((x) => x.handle || x.cover || x.description || x.formats.length || x.series))
    return message(fallback);
  const more = list.more > 0 ? ` · ${String(list.more)} more in your library` : "";
  return results(heading + more, entries, cards, "personal");
}

/**
 * Show the linked library's confirmed series members in reading order.
 * The selector carries the remaining titles without a public catalog page request.
 *
 * @param name - The series label taken from the selected work.
 * @param books - Ordered works offered by the linked library.
 * @param cards - Whether the channel permits embeds.
 * @param library - Library name for a private response only.
 * @returns A list with private details for the person who opens each book.
 */
export async function librarySeriesResults(
  name: string,
  books: readonly Book[],
  cards: boolean,
  library?: string,
): Promise<Message> {
  const shared = library === undefined;
  const entries = shared ? await Promise.all(books.map(sharedListing)) : books.map(localListing);
  const heading = plain(name, 90);
  const byline = shared ? "Details open privately" : "From " + plain(library, 80);
  return results(
    heading,
    entries,
    cards,
    shared ? "shared" : "personal",
    false,
    "## " + heading + "\n-# " + byline,
  );
}

/**
 * Renders the ranked catalog books for a theme, including in public channels.
 *
 * @param theme - The person's requested theme.
 * @param books - Ranked catalog matches.
 * @param show - Whether Discord permits embeds and the server supports nominations.
 * @returns Result cards with direct private detail controls.
 */
export function themeMessage(
  theme: string,
  books: readonly Recommended[],
  show: { readonly cards: boolean; readonly buttons: boolean },
): Message {
  const header = `Books for **${plain(theme, 100)}**\n-# Book details open privately.`;
  return results(
    header,
    books.slice(0, CLUB_SIZE).map(catalogListing),
    show.cards,
    "theme",
    show.buttons,
    "## " +
      plain(theme, 100) +
      "\n-# " +
      (show.buttons ? "Club picks" : "Recommendations") +
      " · Private details",
  );
}

/**
 * Render one work with wrapping facts, a short introduction and any longer
 * reading behind native disclosures. Access lines and store links stay visible.
 *
 * @param item - Reader-facing metadata.
 * @param cards - Whether to build the card or its compact text alternative.
 * @param access - Private status and format-labelled links.
 * @param details - Optional public edition notes.
 * @returns A replacement for the private deferred reply.
 */
function expanded(item: Listing, cards: boolean, access: Access, details?: BookDetails): Message {
  const title = plain(item.title, 120);
  const heading = access.lines.join("\n");
  const components = [...access.rows];
  const fields: NonNullable<Embed["fields"]>[number][] = [];
  const extra = details?.unspecified;
  const editions = (details?.editions ?? []).flatMap(({ format, imprint }) =>
    imprint ? ["**" + FORMATS[format] + "** · " + plain(imprint, 160)] : [],
  );
  const byline = item.authors ? "by **" + plain(item.authors, 100) + "**" : "";
  const series = plain(item.series.replace(/ #([^,]+)/g, " · Book $1"), 100);
  if (series) fields.push({ name: "Series", value: series, inline: true });
  if (item.genres) fields.push({ name: "Genres", value: plain(item.genres, 100), inline: true });
  if (item.formats.length)
    fields.push({
      name: "Formats",
      value: item.formats.map((f) => FORMATS[f]).join(" · "),
      inline: true,
    });
  const audio = [
    item.minutes ? duration(item.minutes) : "",
    item.narrators ? "Narrated by " + plain(item.narrators, 90) : "",
  ].filter(Boolean);
  if (audio.length) fields.push({ name: "Recording", value: audio.join(" · ") });
  if (extra) {
    const ref = [
      plain(extra.imprint, 160),
      validIsbn(extra.isbn) ? "ISBN " + extra.isbn : "",
    ].filter(Boolean);
    if (ref.length) fields.push({ name: "Format not listed", value: ref.join(" · ") });
  } else if (!editions.length && item.published)
    fields.push({ name: "Published", value: plain(item.published, 64), inline: true });
  if (!components.length && !item.description && !item.formats.length && !extra) {
    components.push({
      type: 1,
      components: [{ type: 2, style: 2, label: "New search", custom_id: "form:book" }],
    });
    fields.push({
      name: "Catalog note",
      value: "No synopsis or edition information is available for this title.",
    });
  }
  if (!cards) {
    const lines = ["**" + title + "**", heading, byline].filter(Boolean);
    let free = MAX_CONTENT - lines.join("\n").length;
    for (const { name, value } of fields) {
      const line = "**" + name + "** · " + value;
      if (line.length < free) {
        lines.push(line);
        free -= line.length + 1;
      }
    }
    if (free > 32 && item.description)
      lines.push(synopsis(item.description, Math.min(300, free - 1), free - 1));
    return { ...message(lines.join("\n")), embeds: [], components };
  }
  const full = synopsis(item.description, 3000, 3600);
  const short = full.length > 340 ? synopsis(item.description, 250, 440) : full;
  if (short) fields.push({ name: "About the book", value: short });
  const more = [];
  if (short !== full) more.push({ label: "Full synopsis", body: full });
  if (editions.length) more.push({ label: "Edition details", body: editions.join("\n") });
  const reply = {
    ...message(heading),
    flags: 0,
    components,
    embeds: [
      {
        title,
        color: COLOR,
        ...(byline ? { description: byline } : {}),
        ...(fields.length ? { fields } : {}),
        ...(item.cover ? { thumbnail: { url: item.cover } } : {}),
      },
    ],
    [MORE]: more,
  };
  return reply;
}

/**
 * Show the strongest linked match. Access and prices require another,
 * always private interaction. Public views never receive a selection token.
 *
 * @param book - Library metadata.
 * @param cards - Whether the caller can display an embed.
 * @param audience - Private library label or an optional public lookup key.
 * @returns One work with a private pricing action when it can be resolved.
 */
export function linkedBook(
  book: Book,
  cards: boolean,
  audience: { library: string } | { key: string | undefined },
): Message {
  const item = localListing(book);
  const personal = "library" in audience;
  const lines = personal ? ["From **" + plain(audience.library, 80) + "**"] : [];
  const control = personal
    ? item.handle && "check:" + item.handle
    : audience.key && "check:" + audience.key;
  const rows: ActionRow[] = control
    ? [{ type: 1, components: [{ type: 2, style: 1, label: "Check pricing", custom_id: control }] }]
    : [];
  return expanded(item, cards, { lines, rows });
}

/**
 * Share bibliographic fields only. No library name, local handles,
 * account identifiers, sign-in links or personalized offers go on the wire.
 *
 * @param kind - A single match or library suggestions.
 * @param list - The authorized reply from the selected library.
 * @param cards - Whether the channel allows fallback embeds.
 * @returns Cards with public title keys for private pricing lookups.
 */
export async function sharedLibraryBooks(
  kind: "search" | "recommend",
  list: BookList,
  cards: boolean,
): Promise<Message> {
  const books = list.books.slice(0, kind === "search" ? 1 : CLUB_SIZE);
  const first = books[0];
  if (!first)
    return message(
      kind === "search" ? "No matching book found." : "No suggestions are available yet.",
    );
  const entries = await Promise.all(books.map(sharedListing));
  if (kind === "search") return linkedBook(first, true, { key: entries[0]?.handle });
  return results(
    "Book recommendations",
    entries,
    cards,
    "shared",
    false,
    "## Recommendations\n-# Details open privately",
  );
}

/** Ownership on the patron's fresh library record overrides older price information. */
export function localAccess(book: Book): Suits | undefined {
  if (!book.held) return book.access;
  return {
    held: true,
    ...(book.access?.held && book.access.percent !== undefined
      ? { percent: book.access.percent, ...(book.access.radar ? { radar: book.access.radar } : {}) }
      : {}),
    ...(book.libraryUrl ? { libraryUrl: book.libraryUrl } : {}),
  };
}

/** Pair a known match score with its optional private chart. */
function withRadar(reply: Message, suits?: Suits): Message {
  if (suits?.percent === undefined || !suits.radar?.length) return reply;
  const enriched = { ...reply, [RADAR]: suits.radar };
  return enriched;
}

/**
 * Displays a library's freshly authorized lookup to its reader alone.
 *
 * @param library - Library name.
 * @param book - The specific book returned to this patron.
 * @param cards - Whether Discord permits embeds.
 * @returns The reader's book and, if supplied, an authenticated library destination.
 */
export function libraryDetail(library: string, book: Book, cards: boolean): Message {
  const item = localListing(book);
  const suits = localAccess(book);
  const access = suits
    ? storeAccess(undefined, { library, suits })
    : { lines: [`From **${plain(library, 80)}**`], rows: [] };
  return withRadar(expanded(item, cards, access), suits);
}

/**
 * Displays a private catalog detail for the person who selected a book.
 *
 * @param entry - Public catalog metadata.
 * @param cards - Whether Discord permits embeds.
 * @param personal - Optional current reader's fresh library answer.
 * @returns An edit of the private reply, never of the original club message.
 */
export function detailMessage(
  entry: Recommended,
  cards = true,
  personal?: { readonly library: string; readonly suits?: Suits },
): Message {
  return withRadar(
    expanded(catalogListing(entry), cards, storeAccess(entry.details, personal), entry.details),
    personal?.suits,
  );
}
