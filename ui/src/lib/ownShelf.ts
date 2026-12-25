/**
 * A patron's own shelf and tags of a book, as the page words them.
 *
 * @module
 */
import type { ReadingStatus } from "@/lib/api";

/** The shelves a patron picks from, with their labels. */
export const SHELVES: readonly (readonly [ReadingStatus, string])[] = [
  ["want_to_read", "Want to read"],
  ["reading", "Reading"],
  ["read", "Read"],
  ["did_not_finish", "Did not finish"],
];

/** Longest line of tags the server keeps, in UTF-8 bytes. */
const MAX_TAGS_BYTES = 1024;

/** Most tags the server keeps for one book. */
const MAX_TAGS = 32;

/** Longest tag the server keeps, in UTF-8 bytes. */
const MAX_TAG_BYTES = 64;

/**
 * A patron's tags, one by one.
 *
 * @param raw - The stored tags, separated by spaces.
 * @returns The tags, each once.
 */
export function ownTags(raw: string | null | undefined): string[] {
  return [...new Set((raw ?? "").split(/\s+/).filter(Boolean))];
}

/**
 * The tags as they are stored.
 *
 * @param tags - The tags.
 * @returns One line, or null for none.
 */
export function tagsLine(tags: readonly string[]): string | null {
  return tags.length > 0 ? tags.join(" ") : null;
}

/**
 * The length of `text` in UTF-8 bytes, the unit the server's limits use.
 *
 * @param text - The text.
 * @returns Its UTF-8 length.
 */
export function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

/**
 * Why the server would refuse a book's tags.
 *
 * @param tags - The tags.
 * @returns What to tell the patron, or null when they can be saved.
 */
export function tagsProblem(tags: readonly string[]): string | null {
  if (tags.some((tag) => utf8Bytes(tag) > MAX_TAG_BYTES)) return "That tag is too long.";
  if (tags.length > MAX_TAGS) return `A book can have at most ${MAX_TAGS} tags.`;
  return utf8Bytes(tags.join(" ")) > MAX_TAGS_BYTES ? "Those tags are too long together." : null;
}
