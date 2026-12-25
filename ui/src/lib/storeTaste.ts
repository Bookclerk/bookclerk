/**
 * Which of the stores' books come closest to a person's taste, for the shelf
 * on the My taste page.
 *
 * @module
 */
import type { DiscoverFeed, Recommendation, TitleRequest } from "@/lib/api";
import { type CatalogTitle, catalogTitleFromRec } from "@/lib/catalogTitle";

/** A store's book with how well it matches the viewer's taste. */
export interface TasteFind {
  /** The book. */
  title: CatalogTitle;
  /** The match, 0 to 100. */
  match: number;
}

/**
 * The viewer's open wish for a book, as far as it covers any recording.
 *
 * @param rec - The book as Discover shows it.
 * @param wishes - The viewer's own wishes.
 * @returns The wish's uuid, or `null` when there is none.
 */
function wishFor(rec: Recommendation, wishes: readonly TitleRequest[]): string | null {
  const open = wishes.filter((wish) => wish.status === "open");
  const stored = open.find((wish) => wish.uuid === rec.request_uuid);
  const sameWork = (wish: TitleRequest) =>
    !wish.recording && !!wish.work_key && wish.work_key === rec.work_key;
  return (stored ?? open.find(sameWork))?.uuid ?? null;
}

/**
 * The feed's books that match the viewer's taste best, each once.
 *
 * Discover leaves out what the library holds. Books shown because someone
 * wished for them are left out here too: they are on the Wishlist.
 *
 * @param feed - The viewer's Discover shelves.
 * @param wishes - The viewer's own wishes.
 * @param most - The most books to give.
 * @returns The books, best match first; those whose match is not known are
 *   left out.
 */
export function closestToTaste(
  feed: Pick<DiscoverFeed, "shelves">,
  wishes: readonly TitleRequest[],
  most: number,
): TasteFind[] {
  const finds = new Map<string, TasteFind>();
  for (const rec of feed.shelves.flatMap((shelf) => shelf.items)) {
    if (rec.taste_match === undefined || rec.from_request) continue;
    const title = catalogTitleFromRec(rec, wishFor(rec, wishes));
    if (!finds.has(title.work_key)) {
      finds.set(title.work_key, { title, match: rec.taste_match });
    }
  }
  return [...finds.values()].sort((a, b) => b.match - a.match).slice(0, most);
}
