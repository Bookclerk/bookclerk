/** Keep plot vectors separate from the shared work vectors used by libraries. */
import { parseSearchLine } from "../search-build.ts";
import { plainDescription, descriptionChunks, CHUNK_MARK } from "../work-texts.ts";

/** Same public work credit as search, but embed only the synopsis in the document space. */
export function plotDocument(line: string) {
  const { key: id, title, authors, description } = parseSearchLine(line);
  if (!title.trim() || !authors[0]?.trim()) return;
  const body = plainDescription(description);
  if (body.length < 50) return;
  return { id, title, authors, text: descriptionChunks(body).join(CHUNK_MARK) };
}

/**
 * Offline aggregate export only. No patrons, review text, dates or star values.
 * Keep the capped log of activity, not an average rating or a claim of sales.
 */
export function plotReach(counts: readonly number[]) {
  if (counts.length !== 4 || !counts.every((n) => Number.isSafeInteger(n) && n >= 0))
    throw Error("Invalid aggregate");
  const total = counts.reduce((a, b) => a + b, 0);
  return Math.round((255 * Math.log1p(Math.min(total, 2500))) / Math.log1p(2500));
}
