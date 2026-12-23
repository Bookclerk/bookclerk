/** Most characters of a taste axis's name one line of a radar label holds. */
export const LABEL_LINE_CHARS = 14;

/** Most lines a radar label takes before the rest of a name is cut. */
export const LABEL_MAX_LINES = 3;

/** Fewest letters a hyphenated word leaves on either side of its break. */
const MIN_PART = 3;

/**
 * Whether `letter` is a vowel, for finding where a long word may break.
 *
 * @param letter - One character.
 * @returns True for a, e, i, o, u and y in either case.
 */
function isVowel(letter: string | undefined): boolean {
  return letter !== undefined && /[aeiouy]/i.test(letter);
}

/**
 * Where a word too long for a line is broken: after a hyphen it already
 * has, else between a vowel and the consonant after it (a syllable's end,
 * as in "Techno-thrillers"), else as late as the line allows. A word that
 * fits on two lines is broken nearest its middle, so both halves read as
 * parts of the word; a longer one fills the first line.
 *
 * @param word - A word longer than {@link LABEL_LINE_CHARS}.
 * @returns How many characters go on the first line, before the hyphen.
 */
function breakAt(word: string): number {
  // Room on a line for the part and the hyphen added after it.
  const room = LABEL_LINE_CHARS - 1;
  const last = Math.min(room, word.length - MIN_PART);
  const own = word.lastIndexOf("-", LABEL_LINE_CHARS - 1);
  if (own >= MIN_PART - 1) return own + 1;
  const breaks: number[] = [];
  for (let at = MIN_PART; at <= last; at += 1) {
    if (isVowel(word[at - 1]) && !isVowel(word[at]) && /\p{L}/u.test(word[at] ?? "")) {
      breaks.push(at);
    }
  }
  if (breaks.length === 0) return Math.max(MIN_PART, last);
  if (word.length <= 2 * room) {
    const middle = word.length / 2;
    return breaks.reduce((best, at) =>
      Math.abs(at - middle) < Math.abs(best - middle) ? at : best,
    );
  }
  return breaks[breaks.length - 1]!;
}

/**
 * A name's words with every word longer than a line split into parts
 * that fit one, each part but the last ending in a hyphen.
 *
 * @param name - The axis's name.
 * @returns The words and word parts, in order.
 */
function pieces(name: string): string[] {
  const out: string[] = [];
  for (const word of name.trim().split(/\s+/)) {
    let rest = word;
    while (rest.length > LABEL_LINE_CHARS) {
      const at = breakAt(rest);
      const head = rest.slice(0, at);
      out.push(head.endsWith("-") ? head : `${head}-`);
      rest = rest.slice(at);
    }
    if (rest) out.push(rest);
  }
  return out;
}

/**
 * An axis's name as the lines of its label: whole words on lines of at
 * most {@link LABEL_LINE_CHARS} characters, a word longer than a line
 * hyphenated across lines, and at most {@link LABEL_MAX_LINES} lines, the
 * last ending in an ellipsis when the name runs on.
 *
 * @param name - The axis's name.
 * @returns One to {@link LABEL_MAX_LINES} lines.
 */
export function labelLines(name: string): string[] {
  const lines: string[] = [];
  for (const piece of pieces(name)) {
    const current = lines[lines.length - 1];
    // A hyphenated part runs straight on to the next part of its word.
    const joined =
      current === undefined
        ? undefined
        : current.endsWith("-") && !piece.startsWith("-")
          ? null
          : `${current} ${piece}`;
    if (joined && joined.length <= LABEL_LINE_CHARS) {
      lines[lines.length - 1] = joined;
    } else {
      lines.push(piece);
    }
  }
  if (lines.length <= LABEL_MAX_LINES) return lines;
  const kept = lines.slice(0, LABEL_MAX_LINES);
  const tail = kept[LABEL_MAX_LINES - 1]!.replace(/-$/, "");
  kept[LABEL_MAX_LINES - 1] = `${tail.slice(0, LABEL_LINE_CHARS - 1).trimEnd()}…`;
  return kept;
}
