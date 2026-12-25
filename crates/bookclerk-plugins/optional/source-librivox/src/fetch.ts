/**
 * Downloads of a LibriVox book: one MP3 per section, streamed from the
 * Internet Archive when the host reads them, with the sections as chapters.
 */

import {
  PluginError,
  resumableBody,
  type FetchTitleParams,
  type FetchedFile,
  type StreamedFetch,
} from "@bookclerk/plugin-sdk/workerd";

import { downloadUrl, type ArchiveMp3 } from "./archive.ts";
import { bookId, type Book, type Section } from "./books.ts";
import { archiveMp3s, findBook } from "./client.ts";

/** Which MP3s to download: the readers' own, or the archive's smaller ones. */
export type Quality = "128" | "64";

/**
 * Most files a reply holds: the ABI's `maxFetchedFiles`, which the SDK's
 * isolate module does not export.
 */
const MAX_FILES = 512;

/** One chapter of the reply. */
type ChapterMarker = StreamedFetch["chapters"][number];

/** Most archive items the sections of one book may come from. */
const MAX_ITEMS = 8;

/**
 * The quality the instance's settings ask for.
 *
 * @param config - The settings.
 * @returns The `quality` setting; the standard one when it is anything else.
 */
export function qualityOf(config: unknown): Quality {
  const raw =
    config !== null && typeof config === "object"
      ? (config as Record<string, unknown>)["quality"]
      : undefined;
  return raw === "64" ? "64" : "128";
}

/** One file to download, as the archive describes it. */
export interface Part {
  /** The archive item it is in. */
  item: string;
  /** The file. */
  mp3: ArchiveMp3;
}

/**
 * The file to download for a section. LibriVox links the archive's 64 kbps
 * copy, whose entry names the file it was made from: the reader's own, about
 * 128 kbps.
 *
 * @param section - The section.
 * @param mp3s - The MP3s of the archive item the section links.
 * @param quality - Which copy is wanted.
 * @returns The wanted copy, or the linked one when the item has only that;
 *   `undefined` when the section links no file.
 */
export function sectionPart(
  section: Section,
  mp3s: ReadonlyMap<string, ArchiveMp3>,
  quality: Quality,
): Part | undefined {
  const { file } = section;
  if (file === undefined) return undefined;
  const linked = mp3s.get(file.name);
  let mp3 = linked;
  if (quality === "128") {
    const name = linked?.original ?? file.name.replace(/_64kb\.mp3$/i, ".mp3");
    mp3 = mp3s.get(name) ?? linked;
  }
  return { item: file.item, mp3: mp3 ?? { name: file.name } };
}

/**
 * The chapters of a book: each section at the end of the ones before it.
 *
 * @param sections - The sections.
 * @param parts - Their files, in the same order.
 * @returns A marker per section, or none when a length is unknown (every
 *   later chapter would be off).
 */
export function chapterMarkers(
  sections: readonly Section[],
  parts: readonly Part[],
): ChapterMarker[] {
  const markers: ChapterMarker[] = [];
  let startMs = 0;
  for (const [at, section] of sections.entries()) {
    markers.push({ title: section.title ?? `Section ${at + 1}`, startMs });
    const lengthMs =
      parts[at]?.mp3.durationMs ?? (section.seconds === undefined ? 0 : section.seconds * 1000);
    if (lengthMs === 0 && at + 1 < sections.length) return [];
    startMs += lengthMs;
  }
  return markers;
}

/**
 * The archive's answer to a request for the rest of a file, named by the MD5
 * the reply gives the file. The SDK refuses a resumed answer whose own
 * validator is another one, and the archive's ETag always is.
 *
 * @param mp3 - The file, as the archive listed it moments ago.
 * @param answer - The archive's answer.
 * @returns The answer with the MD5 as its validator; unchanged, so the SDK
 *   refuses it, when it is about a file of another size.
 */
function restOf(mp3: ArchiveMp3, answer: Response): Response {
  if (mp3.md5 === undefined) return answer;
  const total = /\/([0-9]{1,15})$/.exec(answer.headers.get("content-range") ?? "")?.[1];
  if (total !== undefined && mp3.size !== undefined && Number(total) !== mp3.size) return answer;
  const headers = new Headers(answer.headers);
  headers.set("etag", mp3.md5);
  return new Response(answer.body, { status: answer.status, headers });
}

/**
 * One file of the reply.
 *
 * @param params - The host's fetch request, which says what it holds.
 * @param key - The file's key.
 * @param part - The file at the archive.
 * @param section - The section it holds.
 * @returns The file, resumed only when the archive still has the version the
 *   host holds part of.
 */
function partFile(
  params: FetchTitleParams,
  key: string,
  part: Part,
  section: Section,
): FetchedFile {
  const { name, md5, size, durationMs } = part.mp3;
  const url = downloadUrl({ item: part.item, name });
  const held = resumableBody(params, key, url, {}, md5);
  const startOffset = held.startOffset ?? 0;
  const file: FetchedFile = {
    key,
    role: "part",
    contentType: "audio/mpeg",
    ...held,
    // The archive's ETag is not the MD5 it lists, so an `If-Range` with that
    // would always start the file over; the MD5 was compared already.
    body: async () =>
      startOffset > 0
        ? restOf(part.mp3, await fetch(url, { headers: { range: `bytes=${startOffset}-` } }))
        : fetch(url),
  };
  if (section.title !== undefined) file.title = section.title;
  if (durationMs !== undefined) file.durationMs = durationMs;
  if (size !== undefined) file.size = size;
  return file;
}

/**
 * The files each section is downloaded from.
 *
 * @param book - The book.
 * @param quality - Which copies are wanted.
 * @returns One file per section, in reading order.
 * @throws `not_found` for a book with no sections or a section with no
 *   recording, `unsupported` for one with more files than a reply holds, and
 *   `rate_limited` or `unavailable` when the archive does not answer.
 */
async function bookParts(book: Book, quality: Quality): Promise<Part[]> {
  const { sections } = book;
  if (sections.length === 0) {
    throw PluginError.fromWire("not_found", `LibriVox book ${book.id} has no sections`);
  }
  // One place is the cover's.
  if (sections.length >= MAX_FILES) {
    throw PluginError.fromWire(
      "unsupported",
      `LibriVox book ${book.id} has ${sections.length} sections, more than one download holds`,
    );
  }
  const items = new Set(sections.flatMap((section) => section.file?.item ?? []));
  if (items.size > MAX_ITEMS) {
    throw PluginError.fromWire("unsupported", `LibriVox book ${book.id} is in too many places`);
  }
  const held = new Map<string, Map<string, ArchiveMp3>>();
  for (const item of items) held.set(item, await archiveMp3s(item));
  return sections.map((section, at) => {
    const mp3s = held.get(section.file?.item ?? "") ?? new Map<string, ArchiveMp3>();
    const part = sectionPart(section, mp3s, quality);
    if (part === undefined) {
      throw PluginError.fromWire(
        "not_found",
        `section ${at + 1} of LibriVox book ${book.id} has no recording`,
      );
    }
    return part;
  });
}

/**
 * The files of one book: its sections as parts, then its cover.
 *
 * @param params - The host's fetch request; it carries no credentials, since
 *   LibriVox has no accounts.
 * @param quality - Which MP3s to download.
 * @returns The files and one chapter per section.
 * @throws `not_found` for an id that names no finished recording, and as the
 *   catalog and the archive answer otherwise.
 */
export async function fetchTitle(
  params: FetchTitleParams,
  quality: Quality,
): Promise<StreamedFetch> {
  const id = bookId(params.titleId);
  const book = id === undefined ? undefined : await findBook(id);
  if (book === undefined) {
    throw PluginError.fromWire("not_found", `LibriVox has no finished book ${params.titleId}`);
  }
  const parts = await bookParts(book, quality);
  const files = parts.map((part, at) =>
    partFile(params, `part-${String(at + 1).padStart(4, "0")}`, part, book.sections[at] as Section),
  );
  if (book.cover !== undefined) {
    files.push({ key: "cover", role: "cover", ...resumableBody(params, "cover", book.cover) });
  }
  return {
    mediaKind: "audio",
    files,
    chapters: chapterMarkers(book.sections, parts),
    chapterKind: "chapters",
  };
}
