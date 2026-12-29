/**
 * The plugin's settings, read from the `CONFIG` binding.
 */

/** Longest library name the bot accepts, in UTF-16 code units. */
export const MAX_NAME = 80;

/** The name of a library that chose none it can use. */
export const DEFAULT_NAME = "Bookclerk library";

/** What the operator configured. */
export interface Settings {
  /** What people on Discord see the library called: one printable line. */
  readonly libraryName: string;
  /** Whether new books are posted in connected servers. */
  readonly postNewBooks: boolean;
}

/**
 * Makes text one printable line of a bounded length, as the bot asks for.
 *
 * @param text - Any text.
 * @param max - Most UTF-16 code units kept.
 * @returns The line, possibly empty.
 */
export function oneLine(text: string, max: number): string {
  const line = text.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
  // A cut can split a character in two, and leave half of it or a space.
  return line.length <= max ? line : line.slice(0, max).replace(/[\ud800-\udbff ]+$/, "");
}

/**
 * Reads the settings.
 *
 * @param config - The `CONFIG` binding.
 * @returns The settings; a missing or unusable value takes its default.
 */
export function readSettings(config: unknown): Settings {
  const values = (typeof config === "object" && config !== null ? config : {}) as Record<
    string,
    unknown
  >;
  const { library_name: name, post_new_books: post } = values;
  const line = typeof name === "string" ? oneLine(name, MAX_NAME) : "";
  return { libraryName: line === "" ? DEFAULT_NAME : line, postNewBooks: post === true };
}
