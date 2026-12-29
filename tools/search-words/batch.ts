// The vectors of texts to be found, made as a library makes its own books'
// (KindPlan in crates/bookclerk-discover/src/embed.rs, text format 4), so
// the two may be compared. A text comes in pieces parted by CHUNK_MARK, with
// what kind of thing it is after KIND_MARK; a text without marks is embedded
// as it is. Each piece is embedded alone and the pieces are averaged; the
// kind is embedded alone and counts as much as the text.

/** Parts a text from its kind, such as a book's genre line. */
export const KIND_MARK = "\u{1e}";

/** Parts the pieces of a long text. */
export const CHUNK_MARK = "\u{1f}";

/** Most texts in a batch. */
export const MAX_BATCH_TEXTS = 64;

/**
 * Most UTF-16 units of a batch's texts together. The model takes about 0.33 s
 * for 1,600 of them, so a full batch takes about a minute and a half, well
 * inside the CPU time wrangler.toml allows a call. One text of the most
 * pieces, each with its title and genre line, has about 30,000.
 */
export const MAX_BATCH_CHARS = 400_000;

/** Most pieces of a text that are embedded; the rest is left out. */
export const MAX_PIECES = 16;

/** Below this length a vector says nothing (Rust's `f32::EPSILON`). */
const NO_LENGTH = 2 ** -23;

/** A vector. */
type Vector = Float32Array<ArrayBuffer>;

/**
 * Splits a text from its kind.
 *
 * @param text - The text.
 * @returns Its pieces, and its kind when it has one.
 */
export function textParts(text: string): { pieces: string[]; kind: string | undefined } {
  const at = text.indexOf(KIND_MARK);
  const kind = at < 0 ? "" : text.slice(at + 1);
  return {
    pieces: (at < 0 ? text : text.slice(0, at)).split(CHUNK_MARK).slice(0, MAX_PIECES),
    kind: kind.trim() === "" ? undefined : kind,
  };
}

/**
 * Vectors added at length one each and made length one.
 *
 * @param vectors - The vectors, all of one width. One of no length is left out.
 * @returns The sum; the first vector as it is when no other has a length.
 */
export function added(vectors: readonly [Vector, ...Vector[]]): Vector {
  const usable = vectors
    .map((vector) => ({ vector, length: Math.hypot(...vector) }))
    .filter(({ length }) => length > NO_LENGTH);
  if (usable.length < 2) return usable[0]?.vector ?? vectors[0];
  const sum = new Float64Array(vectors[0].length);
  for (const { vector, length } of usable)
    vector.forEach((n, i) => (sum[i] = (sum[i] ?? 0) + n / length));
  const length = Math.hypot(...sum);
  return Float32Array.from(sum, (n) => (length > NO_LENGTH ? n / length : n));
}

/**
 * The vectors of some texts.
 *
 * @param texts - The texts.
 * @param embed - The model: one piece's vector.
 * @returns One vector a text, in their order. A piece or kind that several
 *   texts share is embedded once.
 */
export async function embedTexts(
  texts: readonly string[],
  embed: (piece: string) => Promise<Vector>,
): Promise<Vector[]> {
  const made = new Map<string, Vector>();
  // One at a time: the model has one thread, and its reads are few once the
  // common tokens' rows are in memory.
  const vectorOf = async (piece: string): Promise<Vector> => {
    const vector = made.get(piece) ?? (await embed(piece));
    made.set(piece, vector);
    return vector;
  };
  const out: Vector[] = [];
  for (const text of texts) {
    const { pieces, kind } = textParts(text);
    const [first = "", ...rest] = pieces;
    const vectors: [Vector, ...Vector[]] = [await vectorOf(first)];
    for (const piece of rest) vectors.push(await vectorOf(piece));
    const whole = added(vectors);
    out.push(kind === undefined ? whole : added([whole, await vectorOf(kind)]));
  }
  return out;
}
