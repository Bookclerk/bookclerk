/** Most characters of a taste axis's name one line of a radar label holds. */
export const LABEL_LINE_CHARS = 14;

/**
 * An axis's name as the lines of its label: whole words on at most two
 * lines of {@link LABEL_LINE_CHARS} characters, the second ending in an
 * ellipsis when the name runs on.
 *
 * @param name - The axis's name.
 * @returns One or two lines.
 */
export function labelLines(name: string): string[] {
  const cut = (text: string) =>
    text.length > LABEL_LINE_CHARS ? `${text.slice(0, LABEL_LINE_CHARS - 1).trimEnd()}…` : text;
  const words = name.trim().split(/\s+/);
  let first = "";
  let used = 0;
  for (const word of words) {
    const next = first ? `${first} ${word}` : word;
    if (next.length > LABEL_LINE_CHARS) break;
    first = next;
    used += 1;
  }
  // A first word too long for a line is cut there, and the rest follows.
  if (used === 0) return [cut(name.trim())];
  const rest = words.slice(used).join(" ");
  return rest ? [first, cut(rest)] : [first];
}
