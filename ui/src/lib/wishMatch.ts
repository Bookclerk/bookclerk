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

/** What tells an author's name apart in the spellings stores use. */
interface AuthorName {
  /** The last name, in small letters without marks. */
  last: string;
  /** The first letters of the other names; empty when none is given. */
  initials: string[];
}

/**
 * The names in a list of authors, so that `J.R.R. Tolkien`, `J. R. R.
 * Tolkien` and `Tolkien` compare.
 *
 * @param authors - The authors, as a store lists them.
 * @returns The names; none when no author is known.
 */
function authorNames(authors: string | null | undefined): AuthorName[] {
  return (authors ?? "").split(/[,;&]/).flatMap((name) => {
    const words = name
      .normalize("NFD")
      .toLowerCase()
      .split(/[\s.]+/)
      .map((word) => word.replace(/[^\p{L}]/gu, ""))
      .filter((word) => word !== "");
    const last = words.pop();
    return last ? [{ last, initials: words.map((word) => word.charAt(0)) }] : [];
  });
}

/**
 * Whether a wish and a card may be by the same author: one name of each has
 * the same last name and, where both give more than that, an initial in
 * common.
 *
 * @param req - One of the viewer's wishes.
 * @param card - The card's authors.
 * @returns `false` only when both name authors and none can be the same.
 */
function mayShareAuthor(req: TitleRequest, card: { authors: string | null }): boolean {
  const [wished, shown] = [authorNames(req.authors), authorNames(card.authors)];
  if (!wished.length || !shown.length) return true;
  return wished.some((a) =>
    shown.some(
      (b) =>
        a.last === b.last &&
        (!a.initials.length ||
          !b.initials.length ||
          a.initials.some((initial) => b.initials.includes(initial))),
    ),
  );
}

/**
 * Whether a wish and a card have the same key or title, and no authors that
 * say they are different books: two books may share a title, and pressing
 * the heart of one must not take the other off the wishlist. A `soft:` key
 * is made from the title, so it says no more than the title does.
 *
 * @param req - One of the viewer's wishes.
 * @param card - The card's key, title and authors.
 * @returns Whether they may be one book.
 */
function sameKeyOrTitle(
  req: TitleRequest,
  card: { work_key?: string; title: string; authors: string | null },
): boolean {
  const sameKey = !!req.work_key && req.work_key === card.work_key;
  if (sameKey && !req.work_key.startsWith("soft:")) return true;
  const named = sameKey || req.title.trim().toLowerCase() === card.title.trim().toLowerCase();
  return named && mayShareAuthor(req, card);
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
  return sameKeyOrTitle(req, rec);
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
  return sameKeyOrTitle(req, hit);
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
