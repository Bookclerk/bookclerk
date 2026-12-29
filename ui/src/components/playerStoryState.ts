/**
 * Fixed player states for the player's stories: an engine that calls no
 * route and plays nothing, and a book paused part way through.
 *
 * Only stories import this module, so it never reaches the app's bundle.
 *
 * @module
 */
import type { WorkSummary } from "@/lib/api";
import type { Bookmark, ChapterSpan, PatronInBook, PatronPlace } from "@/lib/playback";
import { Player, type PlayTarget, type PlayerDeps, type PlayerState } from "@/lib/player";
import { NO_EXTRAS, type PlayerActions, type PlayerExtras } from "@/lib/playerExtras";

/** The day the stories happen on: 23 November 2026, a Monday, at noon. */
export const TODAY = new Date(2026, 10, 23, 12, 0).getTime();

/** A route no story calls. */
const unused = () => Promise.reject(new Error("a story calls no route"));

/** Routes that answer nothing and a clock that stands still. */
const deps: PlayerDeps = {
  audio: () => {
    throw new Error("a story plays nothing");
  },
  manifest: unused,
  open: unused,
  sync: unused,
  close: unused,
  addBookmark: unused,
  deleteBookmark: unused,
  editBookmark: unused,
  setProgress: unused,
  probe: unused,
  now: () => 0,
  today: () => TODAY,
  ended: () => {},
  hasVolume: true,
  wait: () => Promise.resolve(),
  loadSpeed: () => null,
  saveSpeed: () => {},
  loadVolume: () => null,
  saveVolume: () => {},
  captions: unused,
  loadCaptions: () => null,
  saveCaptions: () => {},
};

/** A book with no cover, so a story loads no image. */
export const book: PlayTarget = {
  editionId: "edition-1",
  workId: "work-1",
  title: "The Long Way Round",
  authors: "Avery Lindqvist",
  coverPath: null,
};

/** {@link book} paused forty minutes into ten hours. */
export const paused: PlayerState = {
  status: "paused",
  target: book,
  positionMs: 40 * 60_000,
  durationMs: 10 * 3_600_000,
  speed: 1,
  sleepAt: null,
  sleepChapter: null,
  volume: 0.8,
  jumpedFrom: null,
  earlier: [],
  bookmarks: [],
  chapters: [],
  language: null,
  languages: [],
  movedFrom: null,
  captioned: false,
  captionsOn: false,
  caption: null,
  finished: false,
  error: null,
};

/**
 * An engine holding `state`, which the player's views draw.
 *
 * @param state - The state to show.
 * @returns The engine.
 */
export function playerIn(state: PlayerState): Player {
  const player = new Player(deps);
  player.state = state;
  return player;
}

/** Minutes as milliseconds. */
const minutes = (count: number) => count * 60_000;

/** The chapters of {@link book}: fourteen of about forty minutes. */
export const chapters: ChapterSpan[] = [
  "The Harbour",
  "A Letter from Home",
  "The Map",
  "Setting Out",
  "The Northern Road",
  "Snow",
  "What the Ferryman Said",
  "The Long Bridge",
  "Two Strangers",
  "The Inn at Vik",
  "An Argument",
  "The Way Back",
  "The Other Map",
  "Home",
].map((title, index) => ({
  title,
  start_ms: minutes(index * 43),
  end_ms: minutes(index === 13 ? 600 : (index + 1) * 43),
  depth: 0,
}));

/**
 * A bookmark in {@link book}.
 *
 * @param id - Its id.
 * @param at - Its place, in minutes from the start.
 * @param title - Its note.
 * @returns The bookmark.
 */
function bookmark(id: string, at: number, title: string): Bookmark {
  return {
    id,
    edition_id: book.editionId,
    position_ms: minutes(at),
    title,
    created_at: "2026-11-01T12:00:00Z",
  };
}

/** {@link book} playing in its fifth chapter, with bookmarks and places left. */
export const deep: PlayerState = {
  ...paused,
  status: "playing",
  positionMs: minutes(191),
  chapters,
  bookmarks: [
    bookmark("b1", 12, "Where the map turns up"),
    bookmark("b2", 180, "The ferry times"),
    bookmark("b3", 402, ""),
  ],
  jumpedFrom: minutes(171.5),
  earlier: [
    { positionMs: minutes(171.5), at: TODAY - minutes(4), because: "chapter" },
    { positionMs: minutes(150), at: TODAY - minutes(800), because: "sleep" },
  ],
};

/**
 * Somebody in {@link book}.
 *
 * @param id - Their user id.
 * @param name - Their name.
 * @param place - What is not that of somebody part way through chapter 1.
 * @returns The patron.
 */
function patron(id: number, name: string, place: Partial<PatronPlace>): PatronInBook {
  return {
    patron: { user_id: id, display_name: name },
    place: {
      finished: false,
      comparable: true,
      chapter: 1,
      chapters_heard: 0,
      position_ms: 0,
      ...place,
    },
  };
}

/**
 * A book of the library.
 *
 * @param id - Its id.
 * @param title - Its title.
 * @param authors - Its authors.
 * @param length - Its length in minutes.
 * @returns The book as the library lists it.
 */
function work(id: string, title: string, authors: string, length: number): WorkSummary {
  return {
    id,
    kind: "book",
    title,
    authors,
    series: null,
    series_position: null,
    cover_edition_id: null,
    cover_path: null,
    formats: ["audiobook"],
    held_formats: ["audiobook"],
    acquire_status: "acquired",
    edition_count: 1,
    holding_count: 1,
    added_at: "2026-11-01T12:00:00Z",
    length_minutes: length,
  };
}

/** What is loaded around {@link deep}. */
export const extras: PlayerExtras = {
  ...NO_EXTRAS,
  today: TODAY,
  series: { id: "series-1", name: "The Northern Roads" },
  author: { id: "author-1", name: "Avery Lindqvist" },
  patrons: {
    enabled: true,
    sharing: true,
    chapters: chapters.length,
    you: patron(1, "You", { chapter: 5, chapters_heard: 4, position_ms: minutes(191) }).place,
    safe_chapters: 2,
    patrons: [
      patron(2, "Maren", {
        finished: true,
        chapter: null,
        chapters_heard: 14,
        position_ms: minutes(600),
      }),
      patron(3, "Theo", { chapter: 7, chapters_heard: 6, position_ms: minutes(275) }),
      patron(4, "Sam", { chapter: 3, chapters_heard: 2, position_ms: minutes(100) }),
      patron(5, "Riley", {
        comparable: false,
        chapter: null,
        chapters_heard: null,
        position_ms: null,
      }),
    ],
  },
  upNext: [
    work("work-2", "Salt and Lantern Light", "Imogen Vale", 512),
    work("work-3", "A Field Guide to Quiet Places", "Jonas Hale", 384),
  ],
  nextInSeries: {
    series: { id: "series-1", name: "The Northern Roads" },
    workId: "work-9",
    title: "The Short Way Home",
    coverPath: null,
    held: null,
    card: null,
    wished: false,
  },
  heard: [
    {
      session_id: "s1",
      position_ms: minutes(131),
      at: new Date(2026, 10, 22, 18, 12).toISOString(),
      player: "app",
      player_name: "Riley's phone",
    },
    {
      session_id: "s2",
      position_ms: minutes(80),
      at: new Date(2026, 10, 20, 9, 5).toISOString(),
      player: "web",
      player_name: "Web (Firefox)",
    },
  ],
};

/** Commands that do nothing. */
export const still: PlayerActions = {
  playNow: async () => {},
  playNext: async () => {},
  move: async () => {},
  remove: async () => {},
  sample: async () => {},
  wish: async () => {},
  shareMyPlace: async () => {},
  openEntity: () => {},
  openBook: () => {},
};
