/**
 * The playback routes of the daemon (`/api/playback` and
 * `/api/library/editions/{id}`), as the web player calls them.
 *
 * Positions are milliseconds on an edition's whole timeline, across all
 * of its tracks.
 *
 * @module
 */
import { ApiError, type QueueWisher, type WorkSummary } from "@/lib/api";
import { liveFetch as fetch } from "@/lib/liveFetch";

/** One audio file of an edition. */
export interface PlaybackTrack {
  /** Its place in play order, from 0. */
  index: number;
  /** Same-origin path to stream it from; only in a session's answer. */
  path?: string;
  /**
   * Same-origin path to its captions (WebVTT); only in a session's
   * answer, and only when the track has a transcript of the whole file.
   */
  captions?: string;
  /** Media type the stream states, such as `audio/mp4`. */
  content_type: string;
  /** Average bitrate in kilobits per second, once probed. */
  bitrate_kbps: number | null;
  /** True for a lossless encoding. */
  lossless: boolean;
}

/** The caller's progress in one edition. */
export interface PlaybackProgress {
  /** The edition. */
  edition_id: string;
  /** Its work, when known. */
  work_id: string | null;
  /** Position on the edition's timeline. */
  position_ms: number;
  /** Runtime the last player reported; `null` until one has. */
  duration_ms: number | null;
  /** True once the caller reached the end. */
  is_finished: boolean;
  /** When the caller first played it (RFC 3339). */
  started_at: string;
  /** When the caller last reached the end (RFC 3339). */
  finished_at: string | null;
  /** When the progress last changed (RFC 3339). */
  updated_at: string;
  /** The language the position was measured in, for files with a stream per language. */
  language?: string | null;
}

/** A place the caller marked in an edition. */
export interface Bookmark {
  /** Bookmark id. */
  id: string;
  /** The edition it is in. */
  edition_id: string;
  /** The marked place, on the timeline of `language`. */
  position_ms: number;
  /**
   * The language the place is measured in; null when the copy has no
   * choice of languages.
   */
  language?: string | null;
  /** The caller's note; may be empty. */
  title: string;
  /** When it was made (RFC 3339). */
  created_at: string;
}

/** A chapter of the edition, as a player seeks between them. */
export interface ChapterSpan {
  /** Chapter title. */
  title: string;
  /** Where it starts on the edition's timeline, in milliseconds. */
  start_ms: number;
  /** Where it ends: the next chapter's start, or the end of the timeline. */
  end_ms: number;
  /** Nesting depth; 0 for a top-level chapter. */
  depth: number;
}

/** `GET /api/library/editions/{id}/playback`. */
export interface PlaybackManifest {
  /** The edition. */
  edition_id: string;
  /** Its work. */
  work_id: string | null;
  /** The edition's display title. */
  title: string;
  /** True when this server holds a copy the caller may play. */
  playable: boolean;
  /** Runtime, when known. */
  duration_ms: number | null;
  /** The tracks in play order; empty when not playable. */
  tracks: PlaybackTrack[];
  /** The caller's progress; `null` before they first play it. */
  progress: PlaybackProgress | null;
  /** The caller's bookmarks, in timeline order. */
  bookmarks: Bookmark[];
  /** The chapters the edition plays in `language`, in pre-order; empty when it has none. */
  chapters: ChapterSpan[];
  /** The languages to choose between (`en`), the default first; empty for no choice. */
  languages?: string[];
  /** The language `duration_ms` and `chapters` describe; `null` with no choice. */
  language?: string | null;
}

/** Where a session's listener was in another language. */
export interface LanguageMove {
  /**
   * The language the stored position was measured in; `null` when unknown
   * (a place from before languages were kept, on a stream naming none).
   */
  language: string | null;
  /** The stored position, on that language's timeline. */
  position_ms: number;
  /** True when the session starts at the same point of the same chapter; false for the start. */
  mapped: boolean;
}

/** `POST /api/playback/sessions` answer. */
export interface PlaybackSession {
  /** Session id for the sync, close and stream routes. */
  session_id: string;
  /** The edition. */
  edition_id: string;
  /** Its work. */
  work_id: string | null;
  /** Where to start. */
  position_ms: number;
  /** Runtime, when known. */
  duration_ms: number | null;
  /** The tracks, each with its stream `path`. */
  tracks: PlaybackTrack[];
  /** Seconds a silent session keeps streaming. */
  idle_secs: number;
  /** The language the session plays; `null` when the files hold one stream each. */
  language?: string | null;
  /** The languages a new session could play instead; empty for no choice. */
  languages?: string[];
  /** Set when the stored position was in another language. */
  moved_from?: LanguageMove;
}

/** A position report. */
export interface PlaybackReport {
  /** Position on the edition's timeline. */
  position_ms: number;
  /** Milliseconds listened since the last report. */
  listened_ms?: number;
  /** The edition's whole runtime, when the player knows it. */
  duration_ms?: number;
}

/** The answer to a report or an outright progress write. */
export interface PlaybackSynced {
  /** The progress after the write. */
  progress: PlaybackProgress;
  /** True when this write finished the edition. */
  finished_now: boolean;
}

/** A page of `GET /api/playback/progress`. */
export interface ProgressPage {
  /** The rows, most recent first. */
  items: PlaybackProgress[];
  /** Cursor of the next page; absent on the last. */
  next_cursor?: string;
}

/**
 * Reads a JSON answer, or throws what the daemon said.
 *
 * @param res - A response from a playback route.
 * @returns The decoded body; `undefined` for 204.
 * @throws ApiError with the status and the `error` slug as `code`.
 */
async function answer<T>(res: Response): Promise<T> {
  if (res.ok) {
    return (res.status === 204 ? undefined : await res.json()) as T;
  }
  const text = await res.text().catch(() => "");
  let code: string | undefined;
  try {
    const body = JSON.parse(text) as { error?: unknown };
    if (typeof body.error === "string") code = body.error;
  } catch {
    // Not JSON: the status speaks for itself.
  }
  throw new ApiError(res.status, code ?? `${res.status} ${res.statusText}`, { code });
}

/**
 * Sends a JSON body to a playback route.
 *
 * @param method - HTTP method.
 * @param url - Route path.
 * @param body - JSON body; omitted for none.
 * @param keepalive - True to let the request outlive the page.
 * @returns The response.
 */
function send(method: string, url: string, body?: unknown, keepalive = false): Promise<Response> {
  return fetch(url, {
    method,
    credentials: "include",
    keepalive,
    headers: body === undefined ? undefined : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

/** Path part for an id. */
const part = encodeURIComponent;

/**
 * Reads whether and what the caller may play of an edition.
 *
 * @param editionId - The edition.
 * @param language - The language whose chapters and running time to read;
 *   left out, the one a session would play.
 * @returns The manifest.
 */
export async function fetchPlaybackManifest(
  editionId: string,
  language?: string | null,
): Promise<PlaybackManifest> {
  const query = language ? `?language=${encodeURIComponent(language)}` : "";
  return answer(await send("GET", `/api/library/editions/${part(editionId)}/playback${query}`));
}

/**
 * Reads a track's captions.
 *
 * @param path - The track's `captions` path from its session.
 * @returns The WebVTT file.
 * @throws ApiError when the track has no captions (`no_captions`) or its
 *   session no longer streams.
 */
export async function fetchCaptions(path: string): Promise<string> {
  const res = await send("GET", path);
  if (res.ok) return res.text();
  return answer(res);
}

/** Most languages a session body may list as preferred. */
const MAX_PREFERRED_LANGUAGES = 8;

/** Longest preferred language tag a session body may list, in bytes. */
const MAX_LANGUAGE_TAG_BYTES = 35;

/**
 * The browser's languages, most preferred first, as a session body takes
 * them: at most eight, each a short tag.
 *
 * @param languages - `navigator.languages`.
 * @returns The tags to send.
 */
export function preferredLanguages(languages: readonly string[]): string[] {
  return languages
    .filter(
      (tag) => tag.length > 0 && tag.length <= MAX_LANGUAGE_TAG_BYTES && /^[\x20-\x7e]+$/.test(tag),
    )
    .slice(0, MAX_PREFERRED_LANGUAGES);
}

/**
 * Opens a play session.
 *
 * @param editionId - The edition to play.
 * @param playerName - A short name for this player, shown in history.
 * @param language - The language the listener picked; left out, the
 *   server chooses (their last language, else `preferred`, else the
 *   edition's).
 * @param preferred - The browser's languages, most preferred first.
 * @returns The session, its tracks and where to start.
 */
export async function openPlaybackSession(
  editionId: string,
  playerName: string,
  language?: string | null,
  preferred: readonly string[] = [],
): Promise<PlaybackSession> {
  return answer(
    await send("POST", "/api/playback/sessions", {
      edition_id: editionId,
      player: "web",
      player_name: playerName,
      ...(language ? { language } : {}),
      ...(preferred.length > 0 ? { preferred_languages: preferredLanguages(preferred) } : {}),
    }),
  );
}

/**
 * Reports the position of a playing session.
 *
 * @param sessionId - The session.
 * @param report - Where the listener is.
 * @returns The progress after the report.
 */
export async function syncPlaybackSession(
  sessionId: string,
  report: PlaybackReport,
): Promise<PlaybackSynced> {
  return answer(await send("POST", `/api/playback/sessions/${part(sessionId)}/sync`, report));
}

/**
 * Sends a session's last report and ends it.
 *
 * @param sessionId - The session.
 * @param report - Where the listener stopped.
 * @param keepalive - True while the page is going away.
 * @returns The progress after the report.
 */
export async function closePlaybackSession(
  sessionId: string,
  report: PlaybackReport,
  keepalive = false,
): Promise<PlaybackSynced> {
  return answer(
    await send("POST", `/api/playback/sessions/${part(sessionId)}/close`, report, keepalive),
  );
}

/**
 * Reads the caller's progress, most recent first.
 *
 * @param options - Page size, cursor and whether finished editions count.
 * @returns One page.
 */
export async function fetchPlaybackProgress(
  options: { limit?: number; cursor?: string; includeFinished?: boolean } = {},
): Promise<ProgressPage> {
  const query = new URLSearchParams();
  if (options.limit) query.set("limit", String(options.limit));
  if (options.cursor) query.set("cursor", options.cursor);
  if (options.includeFinished) query.set("include_finished", "true");
  const suffix = query.size ? `?${query.toString()}` : "";
  return answer(await send("GET", `/api/playback/progress${suffix}`));
}

/**
 * Sets the caller's progress in an edition outright.
 *
 * @param editionId - The edition.
 * @param edit - The fields to change.
 * @returns The progress after the write.
 */
export async function putPlaybackProgress(
  editionId: string,
  edit: { position_ms?: number; duration_ms?: number; is_finished?: boolean },
): Promise<PlaybackSynced> {
  return answer(await send("PUT", `/api/playback/progress/${part(editionId)}`, edit));
}

/**
 * Forgets the caller's progress in an edition.
 *
 * @param editionId - The edition.
 */
export async function deletePlaybackProgress(editionId: string): Promise<void> {
  await answer<void>(await send("DELETE", `/api/playback/progress/${part(editionId)}`));
}

/**
 * Marks a place in an edition.
 *
 * @param editionId - The edition.
 * @param positionMs - The place.
 * @param title - A note; may be empty.
 * @param language - The language the place is measured in; null for a copy
 * without a choice, or to let the server tell from what plays.
 * @returns The new bookmark.
 */
export async function addBookmark(
  editionId: string,
  positionMs: number,
  title: string,
  language: string | null = null,
): Promise<Bookmark> {
  return answer(
    await send("POST", `/api/library/editions/${part(editionId)}/bookmarks`, {
      position_ms: Math.round(positionMs),
      title,
      ...(language ? { language } : {}),
    }),
  );
}

/**
 * Changes the note of one of the caller's bookmarks.
 *
 * @param id - The bookmark.
 * @param title - The new note; may be empty.
 * @param language - The language the answer's place is told in: the one
 * playing.
 * @returns The bookmark after the change.
 */
export async function editBookmark(
  id: string,
  title: string,
  language: string | null = null,
): Promise<Bookmark> {
  return answer(
    await send("PUT", `/api/playback/bookmarks/${part(id)}`, {
      title,
      ...(language ? { language } : {}),
    }),
  );
}

/**
 * Removes one of the caller's bookmarks.
 *
 * @param id - The bookmark.
 */
export async function deleteBookmark(id: string): Promise<void> {
  await answer<void>(await send("DELETE", `/api/playback/bookmarks/${part(id)}`));
}

/** How far somebody is in the edition the listener plays. */
export interface PatronPlace {
  /** Whether they finished the book, in any edition or elsewhere. */
  finished: boolean;
  /** Whether their place lines up with this edition; the rest is `null` when not. */
  comparable: boolean;
  /** The chapter they are in, from 1; `null` once finished or without chapters. */
  chapter: number | null;
  /** Chapters heard to the end, from the first. */
  chapters_heard: number | null;
  /** The furthest place heard, on this edition's timeline. */
  position_ms: number | null;
}

/** Another patron in the book. */
export interface PatronInBook {
  /** Who, with what their picture is made from. */
  patron: QueueWisher;
  /** How far they are. */
  place: PatronPlace;
}

/** Where the patrons are in a book (`GET /api/library/editions/{id}/patrons`). */
export interface EditionPatrons {
  /** Whether the library lets patrons see each other's place. */
  enabled: boolean;
  /** Whether the listener shows theirs; when not, nobody is listed. */
  sharing: boolean;
  /** How many chapters the edition has. */
  chapters: number | null;
  /** How far the listener is; `null` before they have started. */
  you: PatronPlace | null;
  /** Chapters, from the first, that everybody listed has heard. */
  safe_chapters: number | null;
  /** The others, furthest first. */
  patrons: PatronInBook[];
}

/**
 * Reads where the other patrons are in a book.
 *
 * @param editionId - The edition the listener plays.
 * @param language - The language that plays, when there is a choice.
 * @returns The patrons; nobody while either switch is off.
 */
export async function fetchEditionPatrons(
  editionId: string,
  language?: string | null,
): Promise<EditionPatrons> {
  const query = language ? `?language=${part(language)}` : "";
  return answer(await send("GET", `/api/library/editions/${part(editionId)}/patrons${query}`));
}

/**
 * Shows the listener's place in books to the other patrons, or hides it
 * and with it theirs.
 *
 * @param places - True to show it.
 */
export async function shareMyPlaces(places: boolean): Promise<void> {
  await answer(await send("PATCH", "/api/sharing/me", { places }));
}

/** A place the listener stopped at in an earlier sitting. */
export interface HeardPlace {
  /** The play session that ended there. */
  session_id: string;
  /** The place, on the timeline that plays now. */
  position_ms: number;
  /** When they were there (ISO-8601). */
  at: string;
  /** The kind of player they used. */
  player: "web" | "desktop" | "app";
  /** That player's name for itself; may be empty. */
  player_name: string;
}

/**
 * Reads where the listener stopped each time they played an edition.
 *
 * @param editionId - The edition.
 * @param language - The language that plays, when there is a choice.
 * @returns The places, the latest first.
 */
export async function fetchHeardPlaces(
  editionId: string,
  language?: string | null,
): Promise<HeardPlace[]> {
  const query = language ? `?language=${part(language)}` : "";
  const found = await answer<{ places: HeardPlace[] }>(
    await send("GET", `/api/library/editions/${part(editionId)}/history${query}`),
  );
  return found.places;
}

/**
 * Reads the books the listener put up next.
 *
 * @returns The books, the next one first.
 */
export async function fetchQueue(): Promise<WorkSummary[]> {
  return (await answer<{ works: WorkSummary[] }>(await send("GET", "/api/playback/queue"))).works;
}

/**
 * Replaces the books up next.
 *
 * @param works - Their work ids, the next one first, each once.
 * @returns The books as stored.
 */
export async function putQueue(works: readonly string[]): Promise<WorkSummary[]> {
  const stored = await answer<{ works: WorkSummary[] }>(
    await send("PUT", "/api/playback/queue", { works }),
  );
  return stored.works;
}
