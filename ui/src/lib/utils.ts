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
 * Shared content column for SPA headers and mains.
 *
 * Grows past `max-w-6xl` on large / ultrawide viewports so shelves and tables
 * are not trapped in a narrow center gutter.
 */
export const pageWidthClass =
  "mx-auto w-full max-w-6xl lg:max-w-7xl xl:max-w-[85rem] 2xl:max-w-[96rem]";

/** The bar across the top of every signed-in page, which stays while the page scrolls. */
export const pageHeaderClass =
  "sticky top-0 z-10 border-b border-ink/15 bg-bar px-3 py-2.5 sm:px-5";

/** Text from a store or a site, as `prepareDescriptionHtml` makes it: its paragraphs, lists and bold. */
export const proseClass =
  "[&_b]:font-semibold [&_strong]:font-semibold [&_p]:mb-2 [&_p:last-child]:mb-0 [&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-5 [&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-5";
