// The text each work is embedded from (docs/adr/global-catalog.md#vectors).
//
// scripts/export-texts.ts reads the record files and writes one line per
// work, in id order, for an embedding job outside Cloudflare; that job
// writes vectors in the same order, which scripts/pack-vectors.ts packs
// into vector files (vector-pack.ts).
//
// A work's text is built the way a library builds the text of its own
// works (crates/bookclerk-discover/src/embed.rs, embed_text, text format
// EMBED_TEXT_FORMAT), so a catalog vector and a library's vector of the
// same book sit in the same place and a library can use the catalog's
// instead of computing its own: the title, the genre line and the
// description in pieces, with the genre line again after KIND_MARK.
// Authors and series are in the text only when the work has neither
// genres nor a description. embedText must stay equal to embed_text; the
// tests replay that function's own cases. Works with no title have no
// text. Sans-IO.

import type { PersonData, RecordAnswer } from "./records.ts";

/** Most authors named in a work's text. */
export const TEXT_AUTHORS = 4;

/**
 * A person's name as texts use it.
 *
 * @param person - The person's record.
 * @returns The name, or undefined when empty.
 */
export function personName(person: PersonData): string | undefined {
  const name = person.name.trim();
  return name === "" ? undefined : name;
}

/** The library text format embedText follows (embed.rs, EMBED_TEXT_FORMAT). */
export const EMBED_TEXT_FORMAT = 4;

/** Parts a book's text from its kind, the genre line embedded alone. */
export const KIND_MARK = "\u{1e}";

/** Parts the pieces of a text whose description is longer than one piece. */
export const CHUNK_MARK = "\u{1f}";

/** Most characters of description in one piece. */
export const EMBED_CHUNK_CHARS = 1600;

/** Most pieces of one description. */
export const EMBED_MAX_CHUNKS = 16;

/** What is known of a book when its text is embedded. */
export interface EmbedFields {
  /** Display title. */
  readonly title: string;
  /** Authors, as one comma-separated line. */
  readonly authors?: string;
  /** Series names, as one comma-separated line. */
  readonly series?: string;
  /** Genres or subjects, as one comma-separated line. */
  readonly genres?: string;
  /** Synopsis; may contain HTML. */
  readonly description?: string;
}

/**
 * A text without the white space at its ends, as Rust's `str::trim`.
 *
 * @param text - The text.
 * @returns The text trimmed of Unicode white space.
 */
function trim(text: string): string {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
}

/**
 * A description as the model reads it: markup dropped (everything between
 * `<` and `>`), the common entities decoded, and runs of white space and
 * control characters made one space.
 *
 * @param description - The description as a source sent it.
 * @returns The plain text.
 */
export function plainDescription(description: string): string {
  let text = "";
  let inTag = false;
  for (const c of description) {
    if (c === "<") inTag = true;
    else if (c === ">" && inTag) {
      inTag = false;
      text += " ";
    } else if (!inTag) text += /\p{Cc}/u.test(c) ? " " : c;
  }
  text = text
    .replaceAll("&nbsp;", " ")
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&quot;", '"')
    .replaceAll("&#39;", "'")
    .replaceAll("&apos;", "'")
    .replaceAll("&amp;", "&");
  return text
    .split(/\p{White_Space}+/u)
    .filter((word) => word !== "")
    .join(" ");
}

/**
 * The sentences of a plain description: each ends at `.`, `!` or `?`
 * followed by a space.
 *
 * @param text - The text, white space already single spaces.
 * @returns The sentences, trimmed, empty ones left out.
 */
function sentences(text: string): string[] {
  const out: string[] = [];
  let start = 0;
  for (let at = 0; at <= text.length; at++) {
    const end =
      at === text.length ||
      ((text[at - 1] === "." || text[at - 1] === "!" || text[at - 1] === "?") && text[at] === " ");
    if (!end || at < start) continue;
    const sentence = trim(text.slice(start, at));
    start = at;
    if (sentence !== "") out.push(sentence);
  }
  return out;
}

/**
 * A description in pieces of at most EMBED_CHUNK_CHARS characters, at
 * most EMBED_MAX_CHUNKS of them. Sentences are kept together while they
 * fit; a sentence longer than a piece is cut at a space in the piece's
 * second half where it has one, else at the length. Whatever follows the
 * last piece is left out.
 *
 * @param description - A plain description.
 * @returns The pieces.
 */
export function descriptionChunks(description: string): string[] {
  const chunks: string[] = [];
  let current = "";
  let currentChars = 0;
  for (const sentence of sentences(description)) {
    let rest = [...sentence];
    for (;;) {
      const joined = current === "" ? rest.length : currentChars + 1 + rest.length;
      if (joined <= EMBED_CHUNK_CHARS) {
        current = current === "" ? rest.join("") : `${current} ${rest.join("")}`;
        currentChars = joined;
        break;
      }
      if (current !== "") {
        chunks.push(current);
        current = "";
        currentChars = 0;
        continue;
      }
      const end = Math.min(EMBED_CHUNK_CHARS, rest.length);
      const space = rest.lastIndexOf(" ", end - 1);
      const cut = space >= EMBED_CHUNK_CHARS / 2 ? space : end;
      chunks.push(
        rest
          .slice(0, cut)
          .join("")
          .replace(/\p{White_Space}+$/u, ""),
      );
      rest = [
        ...rest
          .slice(cut)
          .join("")
          .replace(/^\p{White_Space}+/u, ""),
      ];
      if (rest.length === 0 || chunks.length >= EMBED_MAX_CHUNKS) break;
    }
    if (chunks.length >= EMBED_MAX_CHUNKS) break;
  }
  if (current !== "" && chunks.length < EMBED_MAX_CHUNKS) chunks.push(current);
  return chunks.slice(0, EMBED_MAX_CHUNKS);
}

/**
 * The text embedded for a book, equal to the library's `embed_text` for
 * the same fields.
 *
 * @param fields - What is known of the book.
 * @returns Title, then authors and series when the book has neither
 *   genres nor a description, then the genre line, then each piece of the
 *   description after that head, pieces parted by CHUNK_MARK; the genre
 *   line follows KIND_MARK when there is one.
 */
export function embedText(fields: EmbedFields): string {
  const unmarked = (field: string): string =>
    trim(field.replaceAll(KIND_MARK, " ").replaceAll(CHUNK_MARK, " "));
  const present = (field: string | undefined): string | undefined => {
    const text = field === undefined ? "" : unmarked(field);
    return text === "" ? undefined : text;
  };
  const plain = fields.description === undefined ? "" : plainDescription(fields.description);
  const description = plain === "" ? undefined : plain;
  const genres = present(fields.genres);
  const parts = [unmarked(fields.title)];
  if (genres === undefined && description === undefined)
    for (const field of [present(fields.authors), present(fields.series)])
      if (field !== undefined) parts.push(field);
  if (genres !== undefined) parts.push(genres);
  const head = parts.join("\n");
  const text =
    description === undefined
      ? head
      : descriptionChunks(description)
          .map((chunk) => `${head}\n${chunk}`)
          .join(CHUNK_MARK);
  return genres === undefined ? text : `${text}${KIND_MARK}${genres}`;
}

/** Most genres and subjects in a work's genre line. */
export const TEXT_GENRES = 8;

/** What a work's texts are built from. */
export interface WorkFields {
  /** Its title: Open Library's, else Wikidata's label; never empty. */
  readonly title: string;
  /** Its first TEXT_AUTHORS authors with a known name. */
  readonly authors: readonly string[];
  /** Its series. */
  readonly series: readonly string[];
  /** Its first TEXT_GENRES genres. */
  readonly genres: readonly string[];
  /** Its description, or the Wikipedia plot when it has none; may be empty. */
  readonly description: string;
}

/**
 * A work's fields from its record as the records route answers it, every
 * source joined and folded (records.ts, recordAnswers).
 *
 * @param record - The work's answer.
 * @param names - Person names by catalog id; authors missing from it are left out.
 * @returns The fields, or undefined for a record that is not a work or has
 *   no title.
 */
export function workFields(
  record: RecordAnswer,
  names: ReadonlyMap<string, string>,
): WorkFields | undefined {
  if (record.type !== "work") return undefined;
  const work = record.data !== undefined && "subjects" in record.data ? record.data : undefined;
  const own = work?.title.trim() ?? "";
  const title = own === "" ? (record.wikidata?.label ?? "").trim() : own;
  if (title === "") return undefined;
  return {
    title,
    authors: (work?.authors ?? [])
      .map((id) => names.get(id)?.trim() ?? "")
      .filter((name) => name !== "")
      .slice(0, TEXT_AUTHORS),
    series: (record.resolved?.series ?? []).map((s) => s.value.name),
    genres: (record.resolved?.genres ?? []).slice(0, TEXT_GENRES).map((g) => g.value),
    description: record.description?.text ?? record.plot?.text ?? "",
  };
}

/**
 * A work's embedding text.
 *
 * @param fields - The work's fields.
 * @returns The library-format text (embedText).
 */
export function workText(fields: WorkFields): string {
  return embedText({
    title: fields.title,
    authors: fields.authors.join(", "),
    series: fields.series.join(", "),
    genres: fields.genres.join(", "),
    description: fields.description,
  });
}

/**
 * A work's embedding text from its record.
 *
 * @param record - The work's answer.
 * @param names - Person names by catalog id.
 * @returns The text, or undefined for a record without workFields.
 */
export function recordText(
  record: RecordAnswer,
  names: ReadonlyMap<string, string>,
): string | undefined {
  const fields = workFields(record, names);
  return fields === undefined ? undefined : workText(fields);
}
