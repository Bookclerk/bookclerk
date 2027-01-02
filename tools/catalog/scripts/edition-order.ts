/** Build work-specific read priorities without copying prices or provider identifiers. */
import { createHash } from "node:crypto";
import { normalizeIsbn } from "../identifiers.ts";
import { formatId, parseId } from "../ids.ts";
import { fieldLanguage, comparedLanguage, languageOfTag } from "../languages.ts";
import type { RecordAnswer } from "../records.ts";
import {
  PRIORITY_CAP,
  PRIORITY_HEADER,
  PRIORITY_PAGE,
  PRIORITY_PAYLOAD,
  PRIORITY_ROW,
  PRIORITY_VERSION,
  WORK_SAMPLE,
  priorityPrefix,
} from "../work-editions.ts";

/** Titles must agree in full, including any volume qualifier. */
const titleKey = (s: string) => s.normalize("NFKC").trim().replace(/\s+/gu, " ").toLowerCase();

/**
 * Visit all confirmed editions of a busy work, taking one per format per
 * round. Exclude translations, unrelated records and invalid identifiers.
 * The production reader checks every candidate again against the live work.
 */
export function priorities(work: RecordAnswer, editions: readonly RecordAnswer[]): string[] {
  if (
    work.type !== "work" ||
    !work.data ||
    !("subjects" in work.data) ||
    !work.data.title ||
    (work.editions?.length ?? 0) <= WORK_SAMPLE
  )
    return [];
  const linked = new Set(work.editions);
  const title = titleKey(work.data.title);
  const original = new Set(
    work.wikidata && "languages" in work.wikidata
      ? work.wikidata.languages.flatMap((l) => fieldLanguage(l.label ?? "") ?? [])
      : [],
  );
  const grouped = {
    ebook: new Map<string, string>(),
    print: new Map<string, string>(),
    audio: new Map<string, string>(),
  };
  const candidates = editions.flatMap((entry) => {
    const ed = entry.data;
    if (
      !linked.has(entry.id) ||
      entry.type !== "edition" ||
      !ed ||
      !("inSeries" in ed) ||
      ed.work !== work.id ||
      ed.translatedFrom?.length ||
      ed.translators?.length ||
      titleKey(entry.resolved?.title?.value ?? ed.title) !== title
    )
      return [];
    const format = entry.resolved?.media?.value ?? ed.media;
    if (!format) return [];
    const lang = (entry.resolved?.language?.value ?? ed.languages[0])?.split("-")[0]?.toLowerCase();
    const code =
      lang && /^[a-z]{2,3}$/.test(lang)
        ? (languageOfTag(lang) ?? comparedLanguage(lang))
        : undefined;
    if (original.size && code && !original.has(code)) return [];
    const binding = ed.binding === "paperback" ? 2 : ed.binding === "library" ? 0 : 1;
    // Prefer a known original and, when unspecified, the US store's language.
    const priority = (code === "eng" ? 6 : code ? 3 : 0) + (format === "print" ? binding : 0);
    return [{ entry, format, priority, identifiers: ed.identifiers }];
  });
  for (const { entry, format, identifiers } of candidates.sort((a, b) => b.priority - a.priority)) {
    for (const [key, value] of identifiers) {
      const isbn = key === "isbn" || key === "isbn13" ? normalizeIsbn(value) : undefined;
      if (isbn && !grouped[format].has(isbn)) grouped[format].set(isbn, entry.id);
    }
  }
  const lists = Object.values(grouped).map((m) => [...new Set(m.values())]);
  const result = new Set<string>();
  for (let i = 0; i < WORK_SAMPLE - 1; i++) {
    for (const list of lists) {
      if (list[i]) result.add(list[i]!);
      if (result.size === WORK_SAMPLE - 1) return [...result];
    }
  }
  return [...result];
}

/** Encode one page. Reject duplicates, overflow, foreign prefixes and invalid IDs. */
export function priorityPage(page: number, rows: ReadonlyMap<string, readonly string[]>) {
  if (rows.size > PRIORITY_CAP) throw Error("Too many works on page " + page);
  const bytes = Buffer.alloc(PRIORITY_PAGE);
  bytes.writeUInt32BE(PRIORITY_VERSION, 0);
  bytes.writeUInt16BE(page, 4);
  bytes.writeUInt16BE(rows.size, 6);
  let offset = PRIORITY_HEADER;
  for (const [work, editions] of rows) {
    const id = parseId(work);
    if (
      id?.kind !== "work" ||
      formatId(id) !== work ||
      priorityPrefix(id.bytes) !== page ||
      !editions.length ||
      editions.length >= WORK_SAMPLE ||
      new Set(editions).size !== editions.length
    )
      throw Error("Invalid work priorities");
    bytes.set(id.bytes, offset);
    bytes[offset + 16] = editions.length;
    for (const [i, key] of editions.entries()) {
      const edition = parseId(key);
      if (edition?.kind !== "edition" || formatId(edition) !== key)
        throw Error("Invalid edition priority");
      bytes.set(edition.bytes, offset + 17 + i * 16);
    }
    offset += PRIORITY_ROW;
  }
  bytes.set(
    createHash("sha256").update(bytes.subarray(0, PRIORITY_PAYLOAD)).digest(),
    PRIORITY_PAYLOAD,
  );
  return bytes;
}
