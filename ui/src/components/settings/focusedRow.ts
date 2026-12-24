import { createContext } from "react";

/** The row a search result asked for. */
export interface FocusedRow {
  /** The row's `id`; `null` when no row was asked for. */
  row: string | null;
  /** Counts the requests, so asking for the same row again opens it again. */
  request: number;
}

/** The row the page should open, scroll to and focus. */
export const FocusedRowContext = createContext<FocusedRow>({ row: null, request: 0 });
