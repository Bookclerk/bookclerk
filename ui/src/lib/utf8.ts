/**
 * Text cut to the byte limits the server sets.
 *
 * @module
 */

/**
 * The start of a text that takes at most so many bytes as UTF-8. It never
 * ends in half of a character, which the server would refuse.
 *
 * @param text - The text.
 * @param bytes - The most bytes it may take.
 * @returns The text, or as much of its start as fits.
 */
export function utf8Start(text: string, bytes: number): string {
  const { read } = new TextEncoder().encodeInto(text, new Uint8Array(Math.max(0, bytes)));
  return text.slice(0, read);
}

/**
 * How many bytes a text takes as UTF-8.
 *
 * @param text - The text; none takes none.
 * @returns The bytes.
 */
export function utf8Length(text: string | null | undefined): number {
  return text ? new TextEncoder().encode(text).length : 0;
}
