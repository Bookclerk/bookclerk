/**
 * LibriVox and the Internet Archive as the tests see them: canned answers
 * by URL, and the requests made.
 */

import { mock } from "node:test";

/** One canned answer: JSON to send, or a whole response. */
export type Answer = Response | object;

/** The requests made and what they carried. */
export interface Requests {
  /** Every requested URL, in order. */
  urls: URL[];
  /** Each request's `Range` header, in the same order. */
  ranges: (string | null)[];
}

/**
 * Replaces `fetch` until the test ends (`mock.restoreAll`).
 *
 * @param answer - Gives the answer for a URL.
 * @returns What was asked for.
 */
export function serve(answer: (url: URL) => Answer): Requests {
  const seen: Requests = { urls: [], ranges: [] };
  mock.method(globalThis, "fetch", (input: string | URL, init?: RequestInit) => {
    const url = new URL(input);
    seen.urls.push(url);
    seen.ranges.push(new Headers(init?.headers).get("range"));
    const given = answer(url);
    return Promise.resolve(given instanceof Response ? given : Response.json(given));
  });
  return seen;
}

/** LibriVox's answer when nothing matches. */
export const NOTHING = { error: "Audiobooks could not be found" };

/** The parts of a LibriVox book a test sets. */
export interface BookParts {
  /** Book id. */
  id: string;
  /** Title as LibriVox files it. */
  title: string;
  /** Author's first and last name. */
  author?: [string, string];
  /** Language name. */
  language?: string;
  /** The page's last path part. */
  slug?: string;
  /** Sections; two of two minutes unless given. */
  sections?: object[];
  /** Anything else, laid over the book. */
  extra?: object;
}

/**
 * One section as LibriVox's API gives it.
 *
 * @param number - Its place, from 1.
 * @param extra - Fields laid over it.
 * @returns The JSON object.
 */
export function section(number: number, extra: object = {}): object {
  return {
    id: String(9000 + number),
    section_number: String(number),
    title: `Chapter ${number}`,
    listen_url: `https://www.archive.org/download/some_item/part_${number}_64kb.mp3`,
    playtime: "120",
    readers: [{ reader_id: "14", display_name: "Kristin LeMoine" }],
    ...extra,
  };
}

/**
 * One finished book as LibriVox's API gives it.
 *
 * @param parts - What to set.
 * @returns The JSON object.
 */
export function book(parts: BookParts): object {
  const [first, last] = parts.author ?? ["Jane", "Austen"];
  return {
    id: parts.id,
    title: parts.title,
    description: "<p>A novel.</p>",
    language: parts.language ?? "English",
    totaltimesecs: 240,
    url_librivox: `https://librivox.org/${parts.slug ?? "some-book"}/`,
    coverart_jpg: "https://www.archive.org/download/covers/some.jpg",
    authors: [{ id: "155", first_name: first, last_name: last }],
    translators: [],
    genres: [{ id: "1", name: "*Romance" }],
    sections: parts.sections ?? [section(1), section(2)],
    ...parts.extra,
  };
}
