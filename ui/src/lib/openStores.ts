/**
 * Stores whose books are free and need no sign-in: which edition of a book
 * the patron can add to the library from one.
 *
 * @module
 */
import type { PortalSource, StoreEdition, WorkDetail } from "@/lib/api";

/**
 * The first edition a store with free titles lists.
 *
 * @param editions - The book's editions at the stores.
 * @param stores - The stores enabled here.
 * @returns The edition, or null when no such store lists the book.
 */
export function openEdition(
  editions: readonly StoreEdition[],
  stores: readonly PortalSource[],
): StoreEdition | null {
  const open = new Set(stores.filter((s) => s.open_titles).map((s) => s.id.toLowerCase()));
  for (const { source, product_id } of editions) {
    const store = source.trim().toLowerCase();
    const product = product_id.trim();
    if (product && open.has(store)) return { source: store, product_id: product };
  }
  return null;
}

/**
 * The edition of a held book to ask an open store for again: one whose
 * download never finished.
 *
 * @param work - The library's record.
 * @param stores - The stores enabled here.
 * @returns The edition, or null when the library has a copy, one is on its
 *   way, or no store with free titles lists the book.
 */
export function unfinishedOpenEdition(
  work: WorkDetail,
  stores: readonly PortalSource[],
): StoreEdition | null {
  const waiting = work.editions.every(
    (e) => e.acquire_status === "not_acquired" || e.acquire_status === "error",
  );
  if (!waiting) return null;
  const listed = work.editions.flatMap((e) =>
    e.listings.map((l) => ({ source: l.store ?? l.plugin_key, product_id: l.product_id })),
  );
  return openEdition(listed, stores);
}
