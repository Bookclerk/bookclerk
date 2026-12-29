/**
 * The addresses of book pages: `/books/<work>` for a book the library
 * knows by its work, `/books/<store>/<product>` for one recording as a
 * store sells it.
 *
 * @module
 */
import type { WorkFormat } from "@/lib/api";
import type { CatalogTitle } from "@/lib/catalogTitle";
import { parseFormat } from "@/lib/formats";
import { normalizePathname } from "@/lib/routes";

/** Which book a page shows. */
export type BookRoute =
  | {
      /** The library's id for the work. */
      work: string;
    }
  | {
      /** The storefront's id (`audible`, `libro`, ...). */
      store: string;
      /** The store's own id for the product. */
      product: string;
    };

/** What a page that opens a book already knows about it, shown while the page reads the rest. */
export interface BookSeed {
  /** The title as the page listed it. */
  title: CatalogTitle;
  /**
   * Whether the stores' prices show even for a book the library holds: set
   * where the book was opened from a list of the stores' books.
   */
  commerce?: boolean;
  /** The format its page opens in: the one of the tab it was opened from. */
  format?: WorkFormat;
}

/**
 * What a book's page passes on to a link back to it, such as the one in a
 * sample's player: what the page was opened with, else the title it read
 * itself, in the format it shows now.
 *
 * @param seed - What the page was opened with, when it was opened from a list.
 * @param read - The title the page read, once it has.
 * @param format - The format the page shows, when it is known.
 * @returns The seed, or `undefined` while nothing is known of the book.
 */
export function seedOfPage(
  seed: BookSeed | null,
  read: CatalogTitle | null,
  format: WorkFormat | null,
): BookSeed | undefined {
  const title = seed?.title ?? read;
  if (!title) return undefined;
  return { ...seed, title, format: format ?? seed?.format };
}

/** Longest part of a book address, in characters; no store's ids come near it. */
const MAX_PART = 256;

/**
 * One part of a book address, decoded.
 *
 * @param raw - The part as the address writes it.
 * @returns The id, or `null` when it is empty, too long or badly encoded.
 */
function part(raw: string): string | null {
  try {
    const text = decodeURIComponent(raw).trim();
    return text !== "" && text.length <= MAX_PART ? text : null;
  } catch {
    return null;
  }
}

/**
 * Which book a document path is the page of.
 *
 * @param pathname - Document pathname, such as `/books/audible/B002V0QK4C`.
 * @returns The book, or `null` for any other path.
 */
export function bookFromPath(pathname: string): BookRoute | null {
  const [empty, books, first, second, ...rest] = normalizePathname(pathname).split("/");
  if (empty !== "" || books !== "books" || first === undefined || rest.length > 0) return null;
  const one = part(first);
  if (one === null) return null;
  if (second === undefined) return { work: one };
  const product = part(second);
  return product === null ? null : { store: one, product };
}

/**
 * The document path of a book's page.
 *
 * @param route - The book.
 * @returns A path such as `/books/wrk_1`.
 */
export function pathForBook(route: BookRoute): string {
  return "work" in route
    ? `/books/${encodeURIComponent(route.work)}`
    : `/books/${encodeURIComponent(route.store)}/${encodeURIComponent(route.product)}`;
}

/**
 * The format a book page's address asks for.
 *
 * @param search - The address's query, such as `?from=library&format=ebook`.
 * @returns The format, or `null` when it names none.
 */
export function formatFromSearch(search: string): WorkFormat | null {
  return parseFormat(new URLSearchParams(search).get("format"));
}

/**
 * An address's query with the format a book's page shows.
 *
 * @param search - The query now.
 * @param format - The format, or nothing to leave the choice to the page.
 * @returns The new query, with its `?`, or an empty string.
 */
export function searchWithFormat(search: string, format: WorkFormat | null | undefined): string {
  const params = new URLSearchParams(search);
  if (format) params.set("format", format);
  else params.delete("format");
  const text = params.toString();
  return text ? `?${text}` : "";
}

/**
 * Where a listed title's page is: its work's page when the library holds
 * the book, else the recording a store sells, else the work a wish or a
 * card names. A recording listed beside another edition the library holds
 * keeps its own page, which has the held edition's record too.
 *
 * @param title - The title as a page lists it.
 * @returns The book, or `null` for a title nothing identifies.
 */
export function bookRouteFor(title: CatalogTitle): BookRoute | null {
  const held = title.library_work_id?.trim();
  const edition = title.store_editions.find((e) => e.source.trim() && e.product_id.trim());
  if (held && !(edition && title.in_library === "other_edition")) return { work: held };
  if (edition) {
    return { store: edition.source.trim().toLowerCase(), product: edition.product_id.trim() };
  }
  const work = title.wish_work_id?.trim() || title.catalog_work_id?.trim();
  return work ? { work } : null;
}

/**
 * Whether two routes are the same page.
 *
 * @param a - One book.
 * @param b - Another.
 * @returns True when both open the same address.
 */
export function sameBook(a: BookRoute, b: BookRoute): boolean {
  return pathForBook(a) === pathForBook(b);
}
