/**
 * The Stats page's data: its routes, its address, and the words and shapes
 * its numbers are shown in.
 *
 * How each number is counted is in `docs/server/stats.md`.
 *
 * @module
 */
import { ApiError, type QueueWisher, type WorkSummary } from "@/lib/api";
import { request } from "@/lib/join";

/** The days a page of stats is over. */
export type StatsPeriod = "week" | "month" | "year" | "all";

/** The parts of the Stats page. */
export type StatsTab = "everyone" | "you" | "library";

/** What the leaderboard ranks by. */
export type BoardOrder = "time" | "finished" | "run" | "authors";

/** The days an answer is over. */
export interface StatsSpan {
  /** What was asked for. */
  period: StatsPeriod;
  /** Its first day (`YYYY-MM-DD`); absent when the history is empty. */
  from: string | null;
  /** Its last day: today where the reader is. */
  to: string;
  /** IANA name of the zone the days are counted in. */
  time_zone: string;
}

/** Days in a row with listening on each. */
export interface ListeningRun {
  /** The first of them. */
  from: string;
  /** How many. */
  days: number;
}

/** One name of a list with what was heard of it. */
export interface HeardName {
  /** The author, narrator or genre. */
  name: string;
  /** Time heard, in milliseconds. */
  listened_ms: number;
  /** How many books that was. */
  works: number;
}

/** What a patron's goal counts. */
export type GoalKind = "books" | "hours";

/** The viewer's goal, and how far they are this calendar year. */
export interface GoalProgress {
  /** What it counts. */
  kind: GoalKind;
  /** How many they aim for. */
  target: number;
  /** How many they have. */
  done: number;
}

/** Answer of `GET /api/stats/me`. */
export interface MyStats {
  /** The days the totals are over. */
  span: StatsSpan;
  /** Time heard, in milliseconds. */
  listened_ms: number;
  /** The same over the stretch before; absent for the whole history. */
  listened_before_ms: number | null;
  /** How many books they finished. */
  finished: number;
  /** The same over the stretch before. */
  finished_before: number | null;
  /** How many days the period has had so far. */
  days: number;
  /** On how many of them they listened. */
  days_listened: number;
  /** Days in a row up to today, or yesterday. */
  current_run: ListeningRun | null;
  /** The days of the last 53 weeks with listening, in order. */
  calendar: { day: string; listened_ms: number }[];
  /** Every month since the first with listening (`YYYY-MM`). */
  months: { month: string; listened_ms: number }[];
  /** Time heard in each hour of the day, from midnight. */
  hours: number[];
  /** Time heard on each day of the week, from Monday. */
  weekdays: number[];
  /** Their goal for the year. */
  goal: GoalProgress | null;
  /** The authors they heard most. */
  authors: HeardName[];
  /** The narrators they heard most. */
  narrators: HeardName[];
  /** The broad genres they heard most. */
  genres: HeardName[];
  /** Their records over the whole history. */
  records: {
    /** The longest sitting. */
    sitting: { started_at: string; listened_ms: number; work_id: string | null } | null;
    /** The book finished in the fewest days. */
    fastest: { work_id: string; days: number } | null;
    /** The longest book they finished. */
    longest_work_id: string | null;
    /** The most days in a row. */
    run: ListeningRun | null;
  };
  /** Their calendar year. */
  year: {
    /** The year. */
    year: number;
    /** Time heard in it, in milliseconds. */
    listened_ms: number;
    /** How many books they finished in it. */
    finished: number;
    /** Up to 100 of those, the last finished first. */
    work_ids: string[];
    /** The most days in a row in it. */
    run: ListeningRun | null;
  };
  /** The works named above, each once. */
  works: WorkSummary[];
}

/** One patron's place on the leaderboard. */
export interface BoardRow {
  /** The patron. */
  user_id: number;
  /** Time heard, in milliseconds. */
  listened_ms: number;
  /** Books finished. */
  finished: number;
  /** The most days in a row. */
  longest_run: number;
  /** Authors first heard. */
  new_authors: number;
}

/** What somebody did with a book. */
export type ListenKind = "started" | "halfway" | "finished" | "reviewed";

/** One of the latest listens. */
export interface ListenEvent {
  /** The patron. */
  user_id: number;
  /** What they did. */
  kind: ListenKind;
  /** The book. */
  work_id: string;
  /** When (RFC 3339). */
  at: string;
  /** The day (`YYYY-MM-DD`) by their own calendar, when only that is known. */
  day: string | null;
}

/** What an award is for. */
export type AwardKind = "night_owl" | "longest_sitting" | "explorer" | "on_a_roll";

/** An award for the last 30 days. */
export interface Award {
  /** What for. */
  kind: AwardKind;
  /** Who has it. */
  user_id: number;
  /** Time heard, for a night owl and the longest sitting. */
  listened_ms: number | null;
  /** How many genres for an explorer, or days for a run. */
  count: number | null;
}

/** How far somebody is in a book. */
export interface PatronPlace {
  /** Whether they finished it. */
  finished: boolean;
  /** Whether their place can be compared with the viewer's. */
  comparable: boolean;
  /** The chapter they are in, from 1. */
  chapter: number | null;
  /** How many chapters they heard to the end. */
  chapters_heard: number | null;
  /** The furthest they heard, in milliseconds on the viewer's edition. */
  position_ms: number | null;
}

/** How far the patrons are in one book. */
export interface EditionPlaces {
  /** How many chapters the viewer's edition has. */
  chapters: number | null;
  /** How far the viewer is. */
  you: PatronPlace | null;
  /** How many chapters everybody listed has heard. */
  safe_chapters: number | null;
  /** The others, furthest first. */
  patrons: { patron: QueueWisher; place: PatronPlace }[];
}

/** Answer of `GET /api/stats/patrons`. */
export interface PatronStats {
  /** Whether patrons are listed, and why not. */
  state: "on" | "hidden" | "off";
  /** Whether to tell the viewer that patrons see each other's listening. */
  notice: boolean;
  /** The days the leaderboard is over. */
  span: StatsSpan;
  /** The patrons who show their listening, the viewer included. */
  patrons: QueueWisher[];
  /** How each of them did. */
  board: BoardRow[];
  /** Who is listening right now. */
  now: { user_id: number; work_id: string; chapter: number | null }[];
  /** The latest listens, the newest first. */
  latest: ListenEvent[];
  /** Awards for the last 30 days. */
  awards: Award[];
  /** Books the viewer is in the middle of together with others. */
  together: { work_id: string; edition_id: string; places: EditionPlaces }[];
  /** This calendar year, over all of them. */
  year: {
    /** Time heard, in milliseconds. */
    listened_ms: number;
    /** The hours the library aims for. */
    goal_hours: number | null;
    /** Whether the viewer may change that goal. */
    may_set_goal: boolean;
    /** The books the most patrons played. */
    most_played: { work_id: string; patrons: number }[];
  };
  /** The works named above, each once. */
  works: WorkSummary[];
}

/** Answer of `GET /api/stats/taste`. */
export interface TasteStats {
  /** Whether patrons are listed, and why not. */
  state: "on" | "hidden" | "off";
  /** The patrons whose taste is closest to the viewer's, the closest first. */
  closest: {
    /** The patron. */
    user_id: number;
    /** How alike the two tastes are, 0 to 100. */
    alike: number;
    /** A genre both finished books of. */
    genre: string | null;
  }[];
  /** Books others finished that fit the viewer, the best match first. */
  fitting: {
    /** The book; its `taste_match` in `works` says how well it fits. */
    work_id: string;
    /** Who finished it, the last to do so first. */
    finished_by: number[];
  }[];
  /** The patrons named above, each once. */
  patrons: QueueWisher[];
  /** The works named above, each once. */
  works: WorkSummary[];
}

/** Something the library holds a number of books of. */
export interface HeldName {
  /** The author, narrator, genre or store id. */
  name: string;
  /** How many books. */
  works: number;
}

/** Answer of `GET /api/stats/library`. */
export interface LibraryStats {
  /** How many books the library holds. */
  books: number;
  /** Minutes of audio in them. */
  minutes: number;
  /** How many were added in the last 30 days. */
  added_lately: number;
  /** How many authors. */
  authors: number;
  /** How many narrators. */
  narrators: number;
  /** How many series. */
  series: number;
  /** Books added in each of the last 12 months. */
  added: { month: string; works: number }[];
  /** The broad genres with the most books. */
  genres: HeldName[];
  /** When the books came out, by decade. */
  decades: { decade: number; works: number }[];
  /** How long they are. */
  lengths: { from_hours: number; to_hours: number | null; works: number }[];
  /** The authors with the most books. */
  top_authors: HeldName[];
  /** The narrators with the most books. */
  top_narrators: HeldName[];
  /** The stores the books came from, by plugin id. */
  sources: HeldName[];
  /** The longest books. */
  longest: string[];
  /** The books added last. */
  newest: string[];
  /** Series to finish. */
  open_series: {
    /** The series. */
    series_id: string;
    /** Its name. */
    name: string;
    /** One of its books, for the cover. */
    work_id: string;
    /** How many of its books the library holds. */
    held: number;
    /** How many it is known to have. */
    known: number;
  }[];
  /** What patrons played and liked of it; absent when that is not shown. */
  readers: {
    /** How many of the books somebody played or finished. */
    played: number;
    /** Books nobody has, the newest first. */
    waiting: string[];
    /** The books they rated highest. */
    loved: { work_id: string; rating: number; ratings: number }[];
  } | null;
  /** The works named above, each once. */
  works: WorkSummary[];
}

/**
 * The browser's time zone, by the name the server knows it by.
 *
 * @returns An IANA name, or `undefined` for a browser that reports none or
 *   only an offset.
 */
export function browserZone(): string | undefined {
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  return zone && /^[A-Za-z]/.test(zone) ? zone : undefined;
}

/**
 * Reads one stats route in the browser's zone, or in the saved one when the
 * server's list of zones does not have the browser's.
 *
 * @param part - The route's last segment.
 * @param period - The days asked for.
 * @returns The answer.
 */
async function readStats<T>(part: string, period: StatsPeriod): Promise<T> {
  const query = new URLSearchParams({ period });
  const zone = browserZone();
  if (!zone) return request<T>(`/api/stats/${part}?${query}`);
  try {
    return await request<T>(`/api/stats/${part}?${new URLSearchParams({ period, tz: zone })}`);
  } catch (err) {
    if (!(err instanceof ApiError) || err.status !== 400) throw err;
    return request<T>(`/api/stats/${part}?${query}`);
  }
}

/**
 * Reads the viewer's own stats.
 *
 * @param period - The days asked for.
 * @returns The stats.
 */
export function fetchMyStats(period: StatsPeriod): Promise<MyStats> {
  return readStats("me", period);
}

/**
 * Reads what the patrons who share listened to.
 *
 * @param period - The days of the leaderboard.
 * @returns The stats.
 */
export function fetchPatronStats(period: StatsPeriod): Promise<PatronStats> {
  return readStats("patrons", period);
}

/**
 * Reads whose taste is closest to the viewer's, and what others finished
 * that fits it.
 *
 * @returns The answer.
 */
export function fetchTasteStats(): Promise<TasteStats> {
  return request<TasteStats>("/api/stats/taste");
}

/**
 * Reads what the library holds.
 *
 * @returns The stats.
 */
export function fetchLibraryStats(): Promise<LibraryStats> {
  return readStats("library", "all");
}

/** What a patron can set for their stats; a field left out stays. */
export interface StatsSettingsEdit {
  /** The zone their days are counted in when others see them. */
  time_zone?: string;
  /** Their goal for the year; `null` for none. */
  goal?: { kind: GoalKind; target: number } | null;
  /** `true` once they answered the note about sharing. */
  notice_seen?: true;
}

/**
 * Changes the viewer's stats settings.
 *
 * @param edit - What to change.
 */
export async function saveStatsSettings(edit: StatsSettingsEdit): Promise<void> {
  await request("/api/stats/settings", { method: "PATCH", body: edit });
}

/**
 * Sets the hours the library aims for together in a year.
 *
 * @param hours - The hours, or `null` for no goal.
 */
export async function saveSharedGoal(hours: number | null): Promise<void> {
  await request("/api/stats/goal", { method: "PUT", body: { hours } });
}

/**
 * Shows or hides the viewer on the Stats page, which works both ways.
 *
 * @param stats - Whether patrons see the viewer and the viewer sees them.
 */
export async function shareMyStats(stats: boolean): Promise<void> {
  await request("/api/sharing/me", { method: "PATCH", body: { stats } });
}

/** Where the zone last saved from this browser is kept, and for whom. */
const ZONE_KEY = "bookclerk.statsZone";

/**
 * Saves the browser's zone as the viewer's when this browser has not yet,
 * so the days others see of them are the viewer's own.
 *
 * @param userId - The viewer.
 */
export async function rememberZone(userId: number): Promise<void> {
  const zone = browserZone();
  if (!zone) return;
  const mark = `${userId}:${zone}`;
  try {
    if (localStorage.getItem(ZONE_KEY) === mark) return;
  } catch {
    // Storage is blocked: the zone is saved again on each visit.
  }
  await saveStatsSettings({ time_zone: zone });
  try {
    localStorage.setItem(ZONE_KEY, mark);
  } catch {
    // As above.
  }
}

/** The Stats page's state as its address holds it. */
export interface StatsAddress {
  /** The part shown. */
  tab: StatsTab;
  /** The days it is over. */
  period: StatsPeriod;
  /** What the leaderboard ranks by. */
  order: BoardOrder;
}

/** The address parameters the Stats page owns. */
export const STATS_PARAMS: readonly string[] = ["tab", "period", "rank"];

/** The parts, in the order the page shows them. */
export const STATS_TABS: readonly { id: StatsTab; label: string }[] = [
  { id: "everyone", label: "Everyone" },
  { id: "you", label: "You" },
  { id: "library", label: "Library" },
];

/** The periods, in the order the page offers them. */
export const STATS_PERIODS: readonly { id: StatsPeriod; label: string }[] = [
  { id: "week", label: "Week" },
  { id: "month", label: "Month" },
  { id: "year", label: "Year" },
  { id: "all", label: "All time" },
];

/** The leaderboard's orders, in the order the list offers them. */
export const BOARD_ORDERS: readonly { id: BoardOrder; label: string }[] = [
  { id: "time", label: "Time listened" },
  { id: "finished", label: "Books finished" },
  { id: "run", label: "Days in a row" },
  { id: "authors", label: "New authors" },
];

/**
 * Reads the page's state from an address; what it does not know is as usual.
 *
 * @param search - The address's query.
 * @returns The state.
 */
export function readStatsAddress(search: string): StatsAddress {
  const params = new URLSearchParams(search);
  return {
    tab: STATS_TABS.find(({ id }) => id === params.get("tab"))?.id ?? "everyone",
    period: STATS_PERIODS.find(({ id }) => id === params.get("period"))?.id ?? "year",
    order: BOARD_ORDERS.find(({ id }) => id === params.get("rank"))?.id ?? "time",
  };
}

/**
 * Writes the page's state into an address's query, leaving out what is as
 * usual and keeping other parts' parameters.
 *
 * @param search - The query now.
 * @param state - The page's state.
 * @returns The new query, with its `?`, or an empty string.
 */
export function writeStatsAddress(search: string, state: StatsAddress): string {
  const params = new URLSearchParams(search);
  for (const name of STATS_PARAMS) params.delete(name);
  if (state.tab !== "everyone") params.set("tab", state.tab);
  if (state.period !== "year") params.set("period", state.period);
  if (state.order !== "time") params.set("rank", state.order);
  const text = params.toString();
  return text ? `?${text}` : "";
}

/** Milliseconds in a minute. */
const MINUTE_MS = 60_000;

/** Milliseconds in a day. */
const DAY_MS = 86_400_000;

/**
 * A length of listening in words: `45 min`, `3 h 25 min`, and whole hours
 * from ten on.
 *
 * @param ms - The length in milliseconds.
 * @returns The text.
 */
export function heardText(ms: number): string {
  const minutes = Math.round(ms / MINUTE_MS);
  if (minutes < 1) return ms > 0 ? "Under 1 min" : "0 min";
  if (minutes < 60) return `${minutes} min`;
  if (minutes >= 600) return `${Math.round(minutes / 60).toLocaleString("en")} h`;
  const rest = minutes % 60;
  return rest ? `${Math.floor(minutes / 60)} h ${rest} min` : `${minutes / 60} h`;
}

/**
 * A count with its noun.
 *
 * @param count - How many.
 * @param one - The noun for one.
 * @param many - The noun for more, when it is not `one` with an `s`.
 * @returns Such as `1 book` or `1,204 books`.
 */
export function counted(count: number, one: string, many = `${one}s`): string {
  return `${count.toLocaleString("en")} ${count === 1 ? one : many}`;
}

/**
 * Midnight UTC of a day, for arithmetic on days.
 *
 * @param day - The day (`YYYY-MM-DD`).
 * @returns Milliseconds since the epoch.
 */
function dayTime(day: string): number {
  return Date.parse(`${day}T00:00:00Z`);
}

/**
 * The day of a time at midnight UTC.
 *
 * @param time - Milliseconds since the epoch.
 * @returns The day (`YYYY-MM-DD`).
 */
function dayName(time: number): string {
  return new Date(time).toISOString().slice(0, 10);
}

/**
 * A calendar day in words, with the year only when it is not `today`'s.
 *
 * @param day - The day (`YYYY-MM-DD`).
 * @param today - The day it is.
 * @returns Such as `July 16` or `July 16, 2025`.
 */
export function dayText(day: string, today: string): string {
  return new Date(dayTime(day)).toLocaleDateString("en", {
    timeZone: "UTC",
    month: "long",
    day: "numeric",
    year: day.slice(0, 4) === today.slice(0, 4) ? undefined : "numeric",
  });
}

/**
 * The day a time falls on where the browser is.
 *
 * @param at - The time.
 * @returns The day (`YYYY-MM-DD`).
 */
export function localDay(at: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
}

/**
 * When something happened, in words: how long ago within a few hours, then
 * `Today`, `Yesterday`, the weekday, and the date from a week on.
 *
 * @param at - The time (RFC 3339).
 * @param now - The time it is, in milliseconds.
 * @param onDay - The day (`YYYY-MM-DD`), when no more than that is known; it
 *   is told as written, whatever the reader's time zone.
 * @returns The text.
 */
export function whenText(at: string, now: number, onDay: string | null = null): string {
  const then = new Date(at);
  const ago = now - then.getTime();
  if (onDay === null && ago < 6 * 60 * MINUTE_MS) {
    const minutes = Math.max(0, Math.floor(ago / MINUTE_MS));
    // Times are kept to the quarter hour, so a minute more says too much.
    if (minutes < 15) return "Just now";
    if (minutes < 60) return `${Math.floor(minutes / 15) * 15} minutes ago`;
    return `${counted(Math.floor(minutes / 60), "hour")} ago`;
  }
  const day = onDay ?? localDay(then);
  const today = localDay(new Date(now));
  const days = Math.round((dayTime(today) - dayTime(day)) / DAY_MS);
  // A patron further east can be a day ahead: that day is told by its date.
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days > 0 && days < 7) {
    return new Date(dayTime(day)).toLocaleDateString("en", { timeZone: "UTC", weekday: "long" });
  }
  return dayText(day, today);
}

/**
 * A month in words.
 *
 * @param month - The month (`YYYY-MM`).
 * @param style - Whether to shorten it (`Jul`) or name it in full with its year.
 * @returns The text.
 */
export function monthText(month: string, style: "short" | "full"): string {
  return new Date(dayTime(`${month}-01`)).toLocaleDateString("en", {
    timeZone: "UTC",
    month: style === "short" ? "short" : "long",
    year: style === "short" ? undefined : "numeric",
  });
}

/**
 * An hour of the day on a 12-hour clock.
 *
 * @param hour - The hour, from 0 to 23.
 * @returns Such as `9 PM`.
 */
export function hourText(hour: number): string {
  return `${hour % 12 || 12} ${hour < 12 ? "AM" : "PM"}`;
}

/**
 * The three hours in a row a patron hears most in, across midnight too.
 *
 * @param hours - Time heard in each of the 24 hours.
 * @returns The hour it begins at, or `null` when it holds under a quarter
 *   of the listening, or there is none.
 */
export function peakHours(hours: readonly number[]): number | null {
  const total = hours.reduce((sum, ms) => sum + ms, 0);
  if (total === 0 || hours.length !== 24) return null;
  let best = 0;
  let from = 0;
  for (let hour = 0; hour < 24; hour += 1) {
    const three = [0, 1, 2].reduce((sum, i) => sum + (hours[(hour + i) % 24] ?? 0), 0);
    if (three > best) {
      best = three;
      from = hour;
    }
  }
  return best * 4 >= total ? from : null;
}

/** One day of the drawn calendar. */
export interface CalendarDay {
  /** The day. */
  day: string;
  /** Time heard on it, in milliseconds. */
  listened_ms: number;
  /** How dark it is drawn, from 0 (nothing) to 4. */
  level: 0 | 1 | 2 | 3 | 4;
}

/** The drawn calendar: weeks from Monday, the last holding today. */
export interface Calendar {
  /** The weeks, oldest first; the last ends today. */
  weeks: CalendarDay[][];
  /** Where each month's name goes: over the week holding its first day. */
  months: { week: number; month: string }[];
}

/** Minutes heard from which a day is one step darker. */
const LEVELS = [15, 30, 60] as const;

/**
 * How dark a day is drawn.
 *
 * @param ms - Time heard on it, in milliseconds.
 * @returns The step.
 */
function levelOf(ms: number): CalendarDay["level"] {
  if (ms < MINUTE_MS) return 0;
  const minutes = ms / MINUTE_MS;
  if (minutes < LEVELS[0]) return 1;
  if (minutes < LEVELS[1]) return 2;
  return minutes < LEVELS[2] ? 3 : 4;
}

/**
 * Lays the last `weeks` weeks out as a calendar.
 *
 * @param heard - The days with listening.
 * @param today - The day it is.
 * @param weeks - How many weeks to draw.
 * @returns The calendar.
 */
export function calendarOf(
  heard: readonly { day: string; listened_ms: number }[],
  today: string,
  weeks: number,
): Calendar {
  const byDay = new Map(heard.map(({ day, listened_ms }) => [day, listened_ms]));
  const end = dayTime(today);
  const sinceMonday = (new Date(end).getUTCDay() + 6) % 7;
  const first = end - (sinceMonday + (weeks - 1) * 7) * DAY_MS;
  const rows: CalendarDay[][] = [];
  const months: Calendar["months"] = [];
  for (let time = first; time <= end; time += DAY_MS) {
    const day = dayName(time);
    const index = Math.round((time - first) / DAY_MS);
    const listened_ms = byDay.get(day) ?? 0;
    const week = Math.floor(index / 7);
    (rows[week] ??= []).push({ day, listened_ms, level: levelOf(listened_ms) });
    if (day.endsWith("-01")) months.push({ week, month: day.slice(0, 7) });
  }
  return { weeks: rows, months };
}

/**
 * Counts the days with a minute of listening or more in the twelve months
 * that end today.
 *
 * @param heard - The days with listening.
 * @param today - The day it is.
 * @returns How many.
 */
export function daysInYearTo(
  heard: readonly { day: string; listened_ms: number }[],
  today: string,
): number {
  const end = new Date(dayTime(today));
  const before = dayName(end.setUTCFullYear(end.getUTCFullYear() - 1));
  return heard.filter(
    ({ day, listened_ms }) => listened_ms >= MINUTE_MS && day > before && day <= today,
  ).length;
}

/** Books that came out in some years in a row. */
export interface YearsGroup {
  /** The first year. */
  from: number;
  /** The last year. */
  to: number;
  /** How many books. */
  works: number;
}

/** How many years a group may span; the shortest that draws few enough bars is used. */
const YEARS_SPANS = [10, 20, 50, 100, 500] as const;

/** The most bars the years are drawn in. */
const MOST_YEAR_BARS = 12;

/**
 * Lays decades out on an even scale: empty ones between the first and the
 * last stay as gaps, and a long stretch is grouped by more years at a time.
 *
 * @param decades - The decades with books, by first year.
 * @returns The groups in order, or none without a decade.
 */
export function yearsGroups(decades: readonly { decade: number; works: number }[]): YearsGroup[] {
  const years = decades.map(({ decade }) => decade);
  if (years.length === 0) return [];
  const first = Math.min(...years);
  const last = Math.max(...years);
  const start = (year: number, span: number) => Math.floor(year / span) * span;
  const bars = (span: number) => (start(last, span) - start(first, span)) / span + 1;
  const span = YEARS_SPANS.find((years) => bars(years) <= MOST_YEAR_BARS) ?? 1000;
  return Array.from({ length: bars(span) }, (_, index) => {
    const from = start(first, span) + index * span;
    const works = decades
      .filter(({ decade }) => start(decade, span) === from)
      .reduce((sum, group) => sum + group.works, 0);
    return { from, to: from + span - 1, works };
  });
}

/** One leaderboard row as it is drawn. */
export interface RankedRow {
  /** The patron. */
  user_id: number;
  /** Their place; those who tie share one. */
  rank: number;
  /** What they are ranked by. */
  value: number;
  /** Its text. */
  text: string;
}

/**
 * What a row is ranked by.
 *
 * @param row - The row.
 * @param order - The order chosen.
 * @returns The number.
 */
function boardValue(row: BoardRow, order: BoardOrder): number {
  switch (order) {
    case "time":
      return row.listened_ms;
    case "finished":
      return row.finished;
    case "run":
      return row.longest_run;
    case "authors":
      return row.new_authors;
  }
}

/**
 * A row's value in words.
 *
 * @param value - The number it is ranked by.
 * @param order - The order chosen.
 * @returns Such as `12 h` or `3 books`.
 */
function boardText(value: number, order: BoardOrder): string {
  switch (order) {
    case "time":
      return heardText(value);
    case "finished":
      return counted(value, "book");
    case "run":
      return counted(value, "day");
    case "authors":
      return counted(value, "author");
  }
}

/**
 * Ranks the leaderboard. Patrons with nothing to show are left out, the
 * viewer excepted.
 *
 * @param board - The rows, as the server sent them.
 * @param order - What to rank by.
 * @param viewer - The viewer.
 * @returns The rows, the highest first.
 */
export function rankBoard(
  board: readonly BoardRow[],
  order: BoardOrder,
  viewer: number | undefined,
): RankedRow[] {
  const values = board
    .map((row) => ({ user_id: row.user_id, value: boardValue(row, order) }))
    .filter((row) => row.value > 0 || row.user_id === viewer)
    .sort((a, b) => b.value - a.value);
  return values.map((row) => ({
    ...row,
    rank: values.findIndex((other) => other.value === row.value) + 1,
    text: boardText(row.value, order),
  }));
}

/**
 * What the viewer and the others in a book can talk about: how far those
 * whose place compares have all heard, and with whom all the viewer has
 * heard is safe. Somebody whose place does not compare is named as unknown,
 * so nothing here promises for them.
 *
 * @param places - How far everybody is.
 * @param name - A patron's name.
 * @returns Sentences, or none when nobody's place compares.
 */
export function safeToDiscuss(
  places: EditionPlaces,
  name: (patron: QueueWisher) => string,
): string[] {
  const { you, safe_chapters: safe, patrons } = places;
  const mine = you?.position_ms ?? null;
  const names = (rows: EditionPlaces["patrons"]) =>
    joinNames(rows.map(({ patron }) => name(patron)));
  const known = patrons.filter(({ place }) => place.finished || place.comparable);
  if (!you || known.length === 0) return [];
  // Part of a chapter gives as much away as a whole one, so this goes by the
  // exact place.
  const ahead =
    mine === null || mine === 0
      ? []
      : known.filter(({ place }) => place.finished || (place.position_ms ?? -1) >= mine);
  const unknown = patrons.filter((row) => !known.includes(row));
  const everyone = unknown.length === 0 ? "everyone" : names(known);
  const lines: string[] = [];
  if (ahead.length > 0 && ahead.length === known.length) {
    lines.push(
      patrons.length === 1 ? "All you have heard is safe" : `All you have heard, with ${everyone}`,
    );
  } else if (safe !== null) {
    lines.push(
      safe === 0
        ? `With ${everyone}: nothing yet`
        : safe === 1
          ? `With ${everyone}: chapter 1`
          : `With ${everyone}: chapters 1 to ${safe}`,
    );
    if (ahead.length > 0) lines.push(`With ${names(ahead)}: all you have heard`);
  }
  if (lines.length > 0 && unknown.length > 0) {
    lines.push(`Not known how far ${names(unknown)} ${unknown.length === 1 ? "is" : "are"}`);
  }
  return lines;
}

/**
 * Names in a sentence, the fourth and later as a count.
 *
 * @param names - The names.
 * @returns Such as `Sam, Robin and 2 more`.
 */
export function joinNames(names: readonly string[]): string {
  const shown = names.length > 3 ? [...names.slice(0, 2), `${names.length - 2} more`] : [...names];
  if (shown.length < 2) return shown[0] ?? "";
  return `${shown.slice(0, -1).join(", ")} and ${shown.at(-1)}`;
}

/** The words a goal's progress is told in. */
export interface GoalText {
  /** How far it is, such as `11 of 12 books`. */
  headline: string;
  /** What is left, or that it is reached. */
  rest: string;
  /** The share reached, from 0 to 1. */
  share: number;
}

/**
 * Tells how far a goal is.
 *
 * @param goal - The goal.
 * @param today - The day it is.
 * @returns The words.
 */
export function goalText(goal: GoalProgress, today: string): GoalText {
  const left = goal.target - goal.done;
  const noun = goal.kind === "books" ? "book" : "hour";
  const yearEnd = `${today.slice(0, 4)}-12-31`;
  const daysLeft = Math.round((dayTime(yearEnd) - dayTime(today)) / DAY_MS) + 1;
  let rest = "You reached your goal for the year.";
  if (left > 0 && goal.kind === "hours") {
    const minutes = Math.ceil((left * 60) / daysLeft);
    rest = `${counted(left, noun)} to go by December 31, or about ${heardText(minutes * MINUTE_MS)} a day.`;
  } else if (left > 0) {
    rest = `${counted(left, noun)} to go by December 31.`;
  }
  return {
    headline: `${goal.done.toLocaleString("en")} of ${counted(goal.target, noun)}`,
    rest,
    share: Math.min(1, goal.done / goal.target),
  };
}

/**
 * How a total compares with the stretch before.
 *
 * @param now - The total.
 * @param before - The one before; `null` for the whole history.
 * @param period - The days it is over.
 * @param text - A difference in words.
 * @returns Such as `11 h more than last year by now`, or an empty string
 *   when there is nothing to compare with.
 */
export function comparedText(
  now: number,
  before: number | null,
  period: StatsPeriod,
  text: (difference: number) => string,
): string {
  if (!before || period === "all") return "";
  const than = {
    week: "the week before",
    month: "the 30 days before",
    year: "last year by now",
  }[period];
  if (now === before) return `As much as ${than}`;
  return `${text(Math.abs(now - before))} ${now > before ? "more" : "less"} than ${than}`;
}

/**
 * A patron's name as the page shows it.
 *
 * @param patron - The patron.
 * @param viewer - The viewer's id.
 * @returns `You` for the viewer, their display name, or `A patron` for one
 *   who set none.
 */
export function patronName(patron: QueueWisher | undefined, viewer: number | undefined): string {
  if (!patron) return "A patron";
  if (viewer !== undefined && patron.user_id === viewer) return "You";
  return patron.display_name?.trim() || "A patron";
}

/**
 * The books an answer names, by id.
 *
 * @param works - The answer's books.
 * @returns A function from an id to the book, if it is named.
 */
export function worksById(
  works: readonly WorkSummary[],
): (id: string | null | undefined) => WorkSummary | undefined {
  const byId = new Map(works.map((work) => [work.id, work]));
  return (id) => (id ? byId.get(id) : undefined);
}
