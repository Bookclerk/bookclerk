import { useEffect, useMemo, useState } from "react";
import { useTitlePrices } from "@/components/titlePrices";
import { fetchTitleMeta, type Recommendation } from "@/lib/api";
import {
  applyTitleMeta,
  catalogTitleFromRec,
  titleNeedsShelfMeta,
  type CatalogTitle,
} from "@/lib/catalogTitle";
import { useKeyChanged } from "@/lib/hooks";
import type { TitlePrices } from "@/lib/storeSearch";

/**
 * A suggestion as a title, with what the feed left out (its length, rating
 * and description) and its prices looked up once they are wanted.
 *
 * @param rec - The suggestion.
 * @param wishlistUuid - The viewer's wish for it, or `null`.
 * @param active - Whether to look now; a shelf far off screen waits.
 * @returns The title, which carries the prices for its details, and the prices.
 */
export function useShelfTitle(
  rec: Recommendation,
  wishlistUuid: string | null,
  active: boolean,
): [CatalogTitle, TitlePrices] {
  const [title, setTitle] = useState(() => catalogTitleFromRec(rec, wishlistUuid));
  // A new recommendation or wishlist entry starts the card again while
  // rendering, so the last card is never painted under the new one.
  const recChanged = useKeyChanged(rec);
  const wishChanged = useKeyChanged(wishlistUuid);
  if (recChanged || wishChanged) setTitle(catalogTitleFromRec(rec, wishlistUuid));

  const query = useMemo(
    () => ({
      title: rec.title,
      authors: rec.authors,
      asin: rec.asin,
      isbn: rec.isbn,
      candidate_source: rec.candidate_source,
      candidate_product_id: rec.candidate_product_id,
      store_editions: rec.store_editions,
    }),
    [rec],
  );
  const prices = useTitlePrices(query, rec.purchase_hints, active);

  useEffect(() => {
    if (!active || !titleNeedsShelfMeta(catalogTitleFromRec(rec, wishlistUuid))) return;
    let cancelled = false;
    fetchTitleMeta({
      title: rec.title,
      authors: rec.authors,
      asin: rec.asin,
      isbn: rec.isbn,
      narrators: rec.narrators,
      length_minutes: rec.length_minutes,
      store_editions: rec.store_editions,
    })
      .then((meta) => {
        if (!cancelled && meta) setTitle((prev) => applyTitleMeta(prev, meta));
      })
      .catch(() => {
        // The card keeps what the feed said.
      });
    return () => {
      cancelled = true;
    };
  }, [active, rec, wishlistUuid]);

  const { hints } = prices;
  const priced = useMemo(() => ({ ...title, purchase_hints: hints }), [title, hints]);
  return [priced, prices];
}
