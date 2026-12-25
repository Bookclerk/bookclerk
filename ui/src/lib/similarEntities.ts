/**
 * Reading what is most like a series, author or narrator, beside the page
 * about it.
 *
 * @module
 */
import { useEffect, useState } from "react";
import { fetchSimilarEntities, type SimilarEntities } from "@/lib/api";
import type { EntityRoute } from "@/lib/routes";

/** How long to wait before asking again while store books are still read. */
const AGAIN_MS = 5_000;

/** How often to ask in all: the list only grows, so a short one will do. */
const MOST_READS = 4;

/**
 * Reads what a page's series or person is known for and who or what is most
 * like it, once the page itself is shown, and again while the server is
 * still reading store books for it.
 *
 * @param route - The page.
 * @param shown - Whether the page itself has been read.
 * @returns The newest answer; `null` until there is one, and when it cannot
 *   be read, as the page is whole without it.
 */
export function useSimilarEntities(route: EntityRoute, shown: boolean): SimilarEntities | null {
  const { kind, id } = route;
  const [read, setRead] = useState<{ page: string; answer: SimilarEntities } | null>(null);
  const page = `${kind}:${id}`;
  useEffect(() => {
    if (!shown) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let current = true;
    const ask = async (reads: number) => {
      try {
        const answer = await fetchSimilarEntities(kind, id);
        if (!current) return;
        setRead({ page, answer });
        if (answer.pending && reads < MOST_READS) {
          timer = setTimeout(() => void ask(reads + 1), AGAIN_MS);
        }
      } catch {
        // An extra of the page: what was read before stays.
      }
    };
    void ask(1);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [kind, id, page, shown]);
  return read?.page === page ? read.answer : null;
}
