import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

/**
 * Merges Tailwind class names with conflict resolution via `tailwind-merge`.
 *
 * @param inputs - Class values accepted by `clsx`.
 * @returns Merged class string.
 */
export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/**
 * The width of a page's header and main: the whole window, however wide.
 *
 * No page sits between gutters. From 1440 to 3440 px everything sized in
 * `rem` grows with the window (index.css), so a wide one gets larger parts
 * and more of them rather than stretched ones.
 */
export const pageWidthClass = "w-full";

/** The bar across the top of every signed-in page, which stays while the page scrolls. */
export const pageHeaderClass =
  "sticky top-0 z-10 border-b border-ink/15 bg-bar px-3 py-2.5 sm:px-5 short:py-1";

/**
 * Title detail dialog width classes — wider than form modals for commerce + reviews.
 */
export const titleDetailDialogClass = "w-full max-w-3xl lg:max-w-4xl xl:max-w-5xl";
