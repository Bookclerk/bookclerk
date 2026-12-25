/**
 * Matching the viewer's wishes to Discover cards and store search results.
 *
 * @module
 */
import type { CatalogSearchHit, Recommendation, StoreEdition, TitleRequest } from "@/lib/api";
import { myWishFor } from "@/lib/myWish";

/**
 * An ISBN with only its digits and check letter, so spellings compare.
 *
 * @param raw - The ISBN as a store writes it.
 * @returns The bare ISBN.
 */
function normalizeIsbn(raw: string): string {
  return raw.replace(/[^0-9Xx]/g, "").toUpperCase();
}

/**
 * Whether two lists of store editions share a listing: the same store and
 * product id (ids compared without case).
 *
 * @param a - One list.
 * @param b - The other.
 * @returns Whether one listing is in both.
 */
function shareStoreEdition(a: StoreEdition[] | undefined, b: StoreEdition[] | undefined): boolean {
  if (!a?.length || !b?.length) return false;
  return a.some((x) =>
    b.some(
      (y) =>
        x.source === y.source &&
        x.product_id.trim().toUpperCase() === y.product_id.trim().toUpperCase(),
    ),
  );
}

/**
 * Whether a wish names the very edition of a card: same ASIN or ISBN, or a
 * store listing both carry. Such a wish is for the card's recording
 * whatever kind of recording that is.
 *
 * @param req - One of the viewer's wishes.
 * @param card - The card's identifiers.
 * @returns Whether the wish is for this edition.
 */
function sameEdition(
  req: TitleRequest,
  card: {
    asin: string | null;
    isbn: string | null;
    work_key?: string;
    store_editions?: StoreEdition[];
  },
): boolean {
  if (card.asin && req.asin && card.asin.toUpperCase() === req.asin.toUpperCase()) return true;
  if (card.isbn && req.isbn && normalizeIsbn(card.isbn) === normalizeIsbn(req.isbn)) return true;
  if (shareStoreEdition(req.store_editions, card.store_editions)) return true;
  if (!req.work_key) return false;
  if (card.asin && req.work_key === `asin:${card.asin.toUpperCase()}`) return true;
  return !!card.isbn && req.work_key === `isbn:${normalizeIsbn(card.isbn)}`;
}

/**
 * The last names in a list of authors, in small letters without marks, so
 * `J.R.R. Tolkien` and `J. R. R. Tolkien` compare.
 *
 * @param authors - The authors, as a store lists them.
 * @returns The names; none when no author is known.
 */
function lastNames(authors: string | null | undefined): string[] {
  return (authors ?? "")
    .split(/[,;&]/)
    .map((name) => name.trim().split(/\s+/).at(-1) ?? "")
    .map((name) =>
      name
        .normalize("NFD")
        .replace(/[^\p{L}]/gu, "")
        .toLowerCase(),
    )
    .filter((name) => name !== "");
}

/**
 * Whether a wish and a card have the same title, and no authors that say
 * they are different books: two books may share a title, and pressing the
 * heart of one must not take the other off the wishlist.
 *
 * @param req - One of the viewer's wishes.
 * @param card - The card's title and authors.
 * @returns Whether they may be one book.
 */
function sameTitle(req: TitleRequest, card: { title: string; authors: string | null }): boolean {
  if (req.title.trim().toLowerCase() !== card.title.trim().toLowerCase()) return false;
  const [wished, shown] = [lastNames(req.authors), lastNames(card.authors)];
  return !wished.length || !shown.length || wished.some((name) => shown.includes(name));
}

/**
 * Whether the viewer's wish is behind a Discover card. A card from a
 * request-queue entry matches as the entry does ({@link myWishFor}): a wish
 * for another recording of the work is not behind it. A store card matches
 * a wish for its own edition, and otherwise only a wish for any recording of
 * its work, since the card does not say which recording it is.
 *
 * @param req - One of the viewer's wishes.
 * @param rec - The card.
 * @returns Whether the wish is behind the card.
 */
export function wishMatchesRec(req: TitleRequest, rec: Recommendation): boolean {
  if (req.status !== "open") return false;
  if (rec.from_request && rec.work_id) {
    const entry = {
      work_id: rec.work_id,
      work_key: rec.work_key ?? "",
      recording: rec.recording,
      own_track_only: rec.own_track_only,
    };
    return myWishFor([req], entry) !== undefined;
  }
  if (sameEdition(req, rec)) return true;
  if (req.recording) return false;
  if (req.work_id && rec.work_id && req.work_id === rec.work_id) return true;
  if (req.work_key && rec.work_key && req.work_key === rec.work_key) return true;
  return sameTitle(req, rec);
}

/**
 * Whether the viewer's wish is behind a catalog search row. Rows are one per
 * recording, so a wish for a named recording matches only its own edition;
 * a wish for any recording also matches by key or title.
 *
 * @param req - One of the viewer's wishes.
 * @param hit - The search row.
 * @returns Whether the wish is behind the row.
 */
export function wishMatchesHit(req: TitleRequest, hit: CatalogSearchHit): boolean {
  if (req.status !== "open") return false;
  if (sameEdition(req, hit)) return true;
  if (req.recording) return false;
  if (req.work_key && hit.work_key && req.work_key === hit.work_key) return true;
  return sameTitle(req, hit);
}

/**
 * The viewer's wish for a catalog search row.
 *
 * @param wishlist - The wishlist as last read.
 * @param hit - The search row.
 * @returns The wish's uuid, or `null` when the row is not wished for.
 */
export function wishlistUuidForHit(wishlist: TitleRequest[], hit: CatalogSearchHit): string | null {
  return wishlist.find((r) => wishMatchesHit(r, hit))?.uuid ?? null;
}

/**
 * The viewer's wish for a card, from the wishlist as last read. The card's
 * own `request_uuid` comes first while that wish is still open on the list
 * and still covers the card's recording (shelves stay on screen across wish
 * changes); otherwise the first wish that matches the card and its
 * recording.
 *
 * @param wishlist - The wishlist as last read.
 * @param rec - The card.
 * @returns The wish's uuid, or `null` when the card is not wished for.
 */
export function wishlistUuidForRec(wishlist: TitleRequest[], rec: Recommendation): string | null {
  const stored = rec.request_uuid;
  const own = stored ? wishlist.find((r) => r.uuid === stored) : undefined;
  if (own && wishMatchesRec(own, rec)) return own.uuid;
  return wishlist.find((r) => wishMatchesRec(r, rec))?.uuid ?? null;
}
