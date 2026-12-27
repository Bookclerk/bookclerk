import { useEffect, useRef, useState, type RefObject } from "react";
import { fetchPurchaseHints, type PurchaseHint, type PurchaseHintsQuery } from "@/lib/api";
import { formatShelfBestPrice } from "@/lib/catalogTitle";
import { watchNearScreen } from "@/lib/nearScreen";
import { mergePrices, type TitlePrices } from "@/lib/storeSearch";

/** Times a title asks again for prices the server had not finished. */
const PRICING_RETRIES = 2;
/** Wait before asking again for unfinished prices, in milliseconds. */
const PRICING_RETRY_MS = 15_000;

/** The prices of one lookup, kept with what they were asked for. */
type Lookup = TitlePrices & {
  /** The query and the hints that came with the title, as JSON. */
  key: string;
  /** How often it was asked again. */
  attempt: number;
};

/**
 * Looks up what the stores ask for a title, once it is wanted. Titles that
 * ask at the same moment share a request, and one the server could not
 * finish is asked again a little later.
 *
 * @param query - The title; null for one whose price is of no use (the
 *   library holds it).
 * @param seeds - Hints that came with the title, shown until the answer.
 * @param active - Whether to look now; a title far off screen waits.
 * @returns The prices known so far.
 */
export function useTitlePrices(
  query: PurchaseHintsQuery | null,
  seeds: readonly PurchaseHint[],
  active: boolean,
): TitlePrices {
  const asked = query ? JSON.stringify(query) : "";
  // Fresh hints for the same title, as after a refresh, are looked up anew.
  const key = asked && `${asked}\n${JSON.stringify(seeds)}`;
  const fresh = (): Lookup => ({
    key,
    attempt: 0,
    hints: [...seeds],
    best: seeds.find((hint) => formatShelfBestPrice(hint)) ?? seeds[0] ?? null,
    loading: key !== "",
  });
  const [state, setState] = useState(fresh);
  // Another title starts over from its own hints.
  const current = state.key === key ? state : fresh();
  if (current !== state) setState(current);

  const attempt = current.attempt;
  useEffect(() => {
    if (!active || !key) return;
    let cancelled = false;
    let retry: ReturnType<typeof setTimeout> | null = null;
    const update = (change: (prev: Lookup) => Partial<Lookup>) => {
      if (!cancelled) setState((prev) => (prev.key === key ? { ...prev, ...change(prev) } : prev));
    };
    fetchPurchaseHints(JSON.parse(asked) as PurchaseHintsQuery)
      .then((answer) => {
        const incomplete = answer.incomplete === true;
        const again = incomplete && attempt < PRICING_RETRIES;
        update((prev) => ({ ...mergePrices(prev, answer, incomplete), loading: again }));
        if (again && !cancelled) {
          retry = setTimeout(() => update(() => ({ attempt: attempt + 1 })), PRICING_RETRY_MS);
        }
      })
      // The hints that came with the title stand.
      .catch(() => update(() => ({ loading: false })));
    return () => {
      cancelled = true;
      if (retry) clearTimeout(retry);
    };
  }, [active, asked, key, attempt]);

  return current;
}

/**
 * Whether an element has come within a screen of the visible part of its
 * page. It stays true from then on.
 *
 * @returns A ref for the element, and the answer.
 */
export function useReached<E extends Element>(): [RefObject<E | null>, boolean] {
  const ref = useRef<E>(null);
  const [reached, setReached] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || reached) return;
    return watchNearScreen(el, 1, (near) => {
      if (near) setReached(true);
    });
  }, [reached]);
  return [ref, reached];
}
