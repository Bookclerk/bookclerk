/**
 * The Internet Archive's side of a recording: which files its item holds,
 * and its title search over the LibriVox collection. Sans IO, so the fuzz
 * test and the client drive the same code.
 */

import {
  asObject,
  objects,
  playingTimeMs,
  shapeError,
  text,
  whole,
  type JsonObject,
} from "./parse.ts";

/** One file of an Internet Archive item. */
export interface ArchiveFileRef {
  /** The item's identifier ("emma_solo_librivox"). */
  item: string;
  /** The file's name inside the item, never a path. */
  name: string;
}

/** What the archive says about one MP3 of an item. */
export interface ArchiveMp3 {
  /** The file's name inside the item. */
  name: string;
  /** The MP3 it was made from, for a smaller copy the archive made. */
  original?: string;
  /** Size in bytes, when stated. */
  size?: number;
  /** Playing time in milliseconds, when stated. */
  durationMs?: number;
  /** MD5 of the file, naming its version, when stated. */
  md5?: string;
}

/** Item identifiers the archive gives out. */
const ITEM = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

/** Longest file name accepted, in UTF-16 units. */
const MAX_NAME = 255;

/**
 * Whether a file name is one file inside its item.
 *
 * @param name - The name.
 * @returns False for a blank or over-long name, a path, `.` or `..`, and
 *   anything with control characters.
 */
function isFileName(name: string): boolean {
  return (
    name !== "" &&
    name !== "." &&
    name !== ".." &&
    name.length <= MAX_NAME &&
    // `u`: a lone surrogate, which no URL can carry, is one code point.
    !/[/\\\p{Cc}\p{Cs}]/u.test(name)
  );
}

/**
 * The file a download link names.
 *
 * @param raw - A link such as
 *   `https://www.archive.org/download/<item>/<file>.mp3`, if any.
 * @returns The item and file, or `undefined` for any other link.
 */
export function archiveFile(raw: string | undefined): ArchiveFileRef | undefined {
  if (raw === undefined || !URL.canParse(raw)) return undefined;
  const url = new URL(raw);
  if (url.protocol !== "https:" && url.protocol !== "http:") return undefined;
  if (url.hostname !== "archive.org" && url.hostname !== "www.archive.org") return undefined;
  const [, download, item, file, ...rest] = url.pathname.split("/");
  if (download !== "download" || item === undefined || file === undefined || rest.length > 0) {
    return undefined;
  }
  let name: string;
  try {
    name = decodeURIComponent(file);
  } catch {
    return undefined;
  }
  return ITEM.test(item) && isFileName(name) ? { item, name } : undefined;
}

/**
 * Where a file is downloaded from.
 *
 * @param ref - The file.
 * @returns Its `https` link on archive.org.
 */
export function downloadUrl(ref: ArchiveFileRef): string {
  return `https://archive.org/download/${ref.item}/${encodeURIComponent(ref.name)}`;
}

/**
 * Reads one file of an item's metadata.
 *
 * @param o - The JSON object.
 * @returns The file, or `undefined` when it is not an MP3.
 */
function readMp3(o: JsonObject): ArchiveMp3 | undefined {
  // Not trimmed: the name must match the file's own exactly.
  const name = o["name"];
  if (typeof name !== "string" || !isFileName(name) || !/\.mp3$/i.test(name)) return undefined;
  const mp3: ArchiveMp3 = { name };
  const original = o["original"];
  if (typeof original === "string" && isFileName(original)) mp3.original = original;
  const size = whole(o, "size");
  if (size !== undefined && size > 0) mp3.size = size;
  const durationMs = playingTimeMs(text(o, "length"));
  if (durationMs !== undefined) mp3.durationMs = durationMs;
  const md5 = text(o, "md5")?.toLowerCase();
  if (md5 !== undefined && /^[0-9a-f]{32}$/.test(md5)) mp3.md5 = md5;
  return mp3;
}

/**
 * The MP3 files in an item's metadata.
 *
 * @param answer - The parsed JSON of `https://archive.org/metadata/<item>`.
 * @returns The MP3s by name; empty for an item the archive does not hold
 *   (it answers `{}`).
 * @throws `unavailable` for an answer that is not an object, or whose file
 *   list is not a list.
 */
export function itemMp3s(answer: unknown): Map<string, ArchiveMp3> {
  const o = asObject(answer);
  if (o === undefined) throw shapeError("the Internet Archive did not answer with an object");
  const files = o["files"];
  if (files !== undefined && !Array.isArray(files)) {
    throw shapeError("the Internet Archive's file list is not a list");
  }
  const mp3s = new Map<string, ArchiveMp3>();
  for (const item of objects(files)) {
    const mp3 = readMp3(item);
    if (mp3 !== undefined && !mp3s.has(mp3.name)) mp3s.set(mp3.name, mp3);
  }
  return mp3s;
}

/**
 * The titles an answer of the archive's search lists.
 *
 * @param answer - The parsed JSON of an `advancedsearch.php` answer.
 * @returns The distinct titles, in the archive's order.
 * @throws `unavailable` for an answer with no result list.
 */
export function searchTitles(answer: unknown): string[] {
  const docs = asObject(asObject(answer)?.["response"])?.["docs"];
  if (!Array.isArray(docs)) throw shapeError("the Internet Archive's search has no results list");
  return [...new Set(objects(docs).flatMap((doc) => text(doc, "title") ?? []))];
}
