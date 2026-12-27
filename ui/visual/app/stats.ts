/**
 * Sample answers for the Stats page: a year of listening by three patrons of
 * the sample library, computed rather than written out so the calendar has
 * the shape of a real one.
 */

/** One answer to a stats request. */
type StatsAnswer = { json: unknown };

/** Milliseconds in an hour. */
const HOUR = 3_600_000;

/** Milliseconds in a day. */
const DAY = 24 * HOUR;

/**
 * Hours as whole milliseconds.
 *
 * @param hours - The hours.
 * @returns The milliseconds.
 */
function ms(hours: number): number {
  return Math.round(hours * HOUR);
}

/** The patrons who share their listening, the owner first. */
const PATRONS = [
  { user_id: 1, display_name: "Robin Reader" },
  { user_id: 2, display_name: "Sam Shelver" },
  { user_id: 3, display_name: "Kit Patron" },
].map((patron) => ({ ...patron, operator: false, has_avatar: false, avatar_source: "initials" }));

/** How well the books others finished match the viewer's taste. */
const FITTING: Record<string, number> = {
  "w-war": 92,
  "w-pride": 81,
  "w-moby": 74,
  "w-time": 66,
};

/**
 * The stats routes for the sample library.
 *
 * @param now - The fixed now, in Unix milliseconds.
 * @param works - The books an answer can name.
 * @returns Answers by `METHOD /path`.
 */
export function statsAnswers(
  now: number,
  works: readonly Record<string, unknown>[],
): Record<string, () => StatsAnswer> {
  const day = (time: number) => new Date(time).toISOString().slice(0, 10);
  const at = (hoursAgo: number) =>
    new Date(now - hoursAgo * HOUR).toISOString().replace(".000Z", "Z");
  const today = day(now);
  const span = { period: "year", from: `${today.slice(0, 4)}-01-01`, to: today, time_zone: "UTC" };
  // Two days in three have a book, with a fortnight away in between.
  const calendar = Array.from({ length: 371 }, (_, i) => 370 - i)
    .filter((back) => (back * 7) % 11 < 7 && (back < 150 || back > 164))
    .map((back) => ({
      day: day(now - back * DAY),
      listened_ms: ((back * 37) % 90) * 60_000 + 60_000,
    }));
  const month = (back: number) => {
    const date = new Date(now);
    return day(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() - back, 1)).slice(0, 7);
  };
  const months = Array.from({ length: 12 }, (_, i) => 11 - i);
  const heard = (name: string, hours: number, count: number) => ({
    name,
    listened_ms: ms(hours),
    works: count,
  });
  const held = (name: string, count: number) => ({ name, works: count });
  const place = (chapter: number | null, finished = false) => ({
    finished,
    comparable: true,
    chapter,
    chapters_heard: finished ? 27 : chapter === null ? null : chapter - 1,
    position_ms: finished ? ms(18) : chapter === null ? null : ms(chapter * 0.66),
  });
  const settings = { time_zone: "UTC", goal: { kind: "books", target: 24 }, notice_seen: true };
  return {
    "GET /api/stats/me": () => ({
      json: {
        span,
        listened_ms: ms(21.4),
        listened_before_ms: ms(18.1),
        finished: 2,
        finished_before: 1,
        days: 15,
        days_listened: 9,
        current_run: { from: day(now - 5 * DAY), days: 6 },
        calendar,
        months: months.map((back) => ({
          month: month(back),
          listened_ms: ms(14 + ((back * 5) % 13)),
        })),
        hours: Array.from({ length: 24 }, (_, hour) =>
          hour >= 21 ? ms(4.2) : hour >= 7 && hour < 9 ? ms(2.4) : hour >= 17 ? HOUR : 0,
        ),
        weekdays: [2.5, 3, 2.2, 3.6, 1.8, 4.6, 3.7].map(ms),
        goal: { kind: "books", target: 24, done: 2 },
        authors: [
          heard("Bram Stoker", 6.6, 1),
          heard("Arthur Conan Doyle", 6.35, 1),
          heard("Jane Austen", 5, 1),
        ],
        narrators: [
          heard("Theo Marsh", 12.95, 2),
          heard("Iris Vale", 5, 1),
          heard("Ada Quill", 3.4, 1),
        ],
        genres: [heard("Classics", 11.6, 2), heard("Mystery", 6.35, 1), heard("Horror", 3.4, 1)],
        records: {
          sitting: { started_at: at(80), listened_ms: ms(3.75), work_id: "w-dracula" },
          fastest: { work_id: "w-hound", days: 2 },
          longest_work_id: "w-moby",
          run: { from: day(now - 60 * DAY), days: 19 },
        },
        year: {
          year: Number(today.slice(0, 4)),
          listened_ms: ms(21.4),
          finished: 2,
          work_ids: ["w-hound", "w-alice"],
          run: { from: day(now - 5 * DAY), days: 6 },
        },
        works,
      },
    }),
    "GET /api/stats/patrons": () => ({
      json: {
        state: "on",
        notice: true,
        span,
        patrons: PATRONS,
        board: [
          { user_id: 2, listened_ms: ms(34), finished: 3, longest_run: 13, new_authors: 2 },
          { user_id: 1, listened_ms: ms(21.4), finished: 2, longest_run: 6, new_authors: 3 },
          { user_id: 3, listened_ms: ms(8.5), finished: 2, longest_run: 4, new_authors: 1 },
        ],
        now: [
          { user_id: 2, work_id: "w-dracula", chapter: 12 },
          { user_id: 3, work_id: "w-treasure", chapter: null },
        ],
        latest: [
          { user_id: 3, kind: "started", work_id: "w-treasure", at: at(1.5), day: null },
          { user_id: 2, kind: "reviewed", work_id: "w-pride", at: at(5), day: null },
          { user_id: 1, kind: "finished", work_id: "w-hound", at: at(20), day: null },
          { user_id: 2, kind: "halfway", work_id: "w-dracula", at: at(47), day: null },
          { user_id: 2, kind: "finished", work_id: "w-pride", at: at(120), day: null },
          { user_id: 3, kind: "finished", work_id: "w-war", at: at(240), day: day(now - 10 * DAY) },
        ],
        awards: [
          { kind: "night_owl", user_id: 1, listened_ms: ms(9.2), count: null },
          { kind: "longest_sitting", user_id: 2, listened_ms: ms(5.5), count: null },
          { kind: "explorer", user_id: 3, listened_ms: null, count: 7 },
          { kind: "on_a_roll", user_id: 2, listened_ms: null, count: 13 },
        ],
        together: [
          {
            work_id: "w-dracula",
            edition_id: "e-dracula",
            places: {
              enabled: true,
              sharing: true,
              chapters: 27,
              you: place(11),
              safe_chapters: 10,
              patrons: [
                { patron: PATRONS[1], place: place(12) },
                { patron: PATRONS[2], place: place(null, true) },
              ],
            },
          },
        ],
        year: {
          listened_ms: ms(63.9),
          goal_hours: 1200,
          may_set_goal: true,
          most_played: [
            { work_id: "w-dracula", patrons: 3 },
            { work_id: "w-pride", patrons: 2 },
            { work_id: "w-hound", patrons: 2 },
          ],
        },
        works,
      },
    }),
    "GET /api/stats/taste": () => ({
      json: {
        state: "on",
        closest: [
          { user_id: 2, alike: 84, genre: "Gothic" },
          { user_id: 3, alike: 61, genre: null },
        ],
        fitting: [
          { work_id: "w-war", finished_by: [3] },
          { work_id: "w-pride", finished_by: [3, 2] },
          { work_id: "w-moby", finished_by: [2] },
          { work_id: "w-time", finished_by: [2] },
        ],
        patrons: PATRONS.slice(1),
        // What fits is not started, and its match is known.
        works: works
          .filter(({ id }) => FITTING[String(id)] !== undefined)
          .map(({ listening: _heard, ...work }) => ({
            ...work,
            taste_match: FITTING[String(work.id)],
          })),
      },
    }),
    "GET /api/stats/library": () => ({
      json: {
        books: 10,
        minutes: 5813,
        added_lately: 3,
        authors: 9,
        narrators: 3,
        series: 1,
        added: months.map((back) => ({
          month: month(back),
          works: [3, 1, 2, 0, 1, 1, 1, 0, 0, 1, 0, 0][back],
        })),
        genres: [
          held("Classics", 5),
          held("Science Fiction", 3),
          held("Mystery", 2),
          held("Horror", 2),
        ],
        decades: [
          { decade: 1810, works: 2 },
          { decade: 1850, works: 1 },
          { decade: 1860, works: 1 },
          { decade: 1880, works: 1 },
          { decade: 1890, works: 4 },
          { decade: 1900, works: 1 },
        ],
        lengths: [
          { from_hours: 0, to_hours: 6, works: 2 },
          { from_hours: 6, to_hours: 12, works: 6 },
          { from_hours: 12, to_hours: 24, works: 1 },
          { from_hours: 24, to_hours: null, works: 1 },
        ],
        top_authors: [
          held("Arthur Conan Doyle", 2),
          held("H. G. Wells", 2),
          held("Jane Austen", 1),
        ],
        top_narrators: [held("Theo Marsh", 5), held("Iris Vale", 3), held("Ada Quill", 3)],
        sources: [held("echo", 5), held("libro", 5)],
        longest: ["w-moby", "w-dracula", "w-pride"],
        newest: ["w-sherlock", "w-frankenstein", "w-time"],
        open_series: [
          {
            series_id: "s-sherlock",
            name: "Sherlock Holmes",
            work_id: "w-hound",
            held: 2,
            known: 9,
          },
        ],
        readers: {
          played: 6,
          waiting: ["w-frankenstein", "w-sherlock", "w-time", "w-moby"],
          loved: [
            { work_id: "w-pride", rating: 4.7, ratings: 3 },
            { work_id: "w-hound", rating: 4.3, ratings: 4 },
          ],
        },
        works,
      },
    }),
    "PATCH /api/stats/settings": () => ({ json: settings }),
  };
}
