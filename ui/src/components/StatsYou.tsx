import { useCallback, useEffect, useId, useRef, useState } from "react";
import { X } from "lucide-react";
import { GoalForm, MOST_OWN } from "@/components/GoalForm";
import {
  CoverButton,
  PlainCover,
  RankedNames,
  ShareLine,
  StatsBars,
  StatsCard,
  StatsNotice,
  StatsTotals,
  quietClass,
  statsGridClass,
  type OpenWork,
  type Total,
} from "@/components/StatsParts";
import { useStatsRead } from "@/components/statsRead";
import { Button } from "@/components/ui/button";
import type { WorkSummary } from "@/lib/api";
import {
  calendarOf,
  comparedText,
  counted,
  dayText,
  daysInYearTo,
  fetchMyStats,
  goalText,
  heardText,
  hourText,
  monthText,
  peakHours,
  saveStatsSettings,
  type CalendarDay,
  type HeardName,
  type MyStats,
  type StatsPeriod,
  worksById,
} from "@/lib/stats";
import { cn } from "@/lib/utils";

/** The days of the week, from Monday. */
const WEEKDAYS = [
  "Monday",
  "Tuesday",
  "Wednesday",
  "Thursday",
  "Friday",
  "Saturday",
  "Sunday",
] as const;

/** The fill of each step of the calendar, from nothing to an hour or more. */
const LEVEL_CLASS: Record<CalendarDay["level"], string> = {
  0: "bg-ink/8",
  1: "bg-teal/30",
  2: "bg-teal/55",
  3: "bg-teal/80",
  4: "bg-teal",
};

/** How many weeks the calendar draws at each width; the first that fits is shown. */
const CALENDAR_SIZES = [
  { weeks: 18, className: "sm:hidden" },
  { weeks: 30, className: "hidden sm:block lg:hidden" },
  { weeks: 53, className: "hidden lg:block" },
] as const;

/** How many finished books the banner shows. */
const BANNER_COVERS = 5;

/** The names a facet's list draws, with their time in words. */
function heardNames(names: readonly HeardName[]) {
  return names.map(({ name, listened_ms }) => ({
    name,
    value: listened_ms,
    text: heardText(listened_ms),
  }));
}

/** The numbers over the period. */
function totalsOf(stats: MyStats): Total[] {
  const { span, current_run: run, records } = stats;
  const best = records.run?.days ?? 0;
  const daily = stats.days > 0 ? stats.listened_ms / stats.days : 0;
  return [
    {
      value: heardText(stats.listened_ms),
      name: "listened",
      note: comparedText(stats.listened_ms, stats.listened_before_ms, span.period, heardText),
    },
    {
      value: stats.finished.toLocaleString("en"),
      name: stats.finished === 1 ? "book finished" : "books finished",
      note: comparedText(stats.finished, stats.finished_before, span.period, (more) =>
        more.toLocaleString("en"),
      ),
    },
    {
      value: counted(run?.days ?? 0, "day"),
      name: "in a row",
      note:
        best > (run?.days ?? 0)
          ? `Your best is ${best}`
          : best > 1
            ? "Your best so far"
            : undefined,
    },
    {
      value: heardText(daily),
      name: "a day",
      note: `You listened on ${stats.days_listened.toLocaleString("en")} of ${counted(stats.days, "day")}`,
    },
  ];
}

/** One drawing of the calendar, for the widths `className` shows it at. */
function CalendarGrid({
  stats,
  weeks,
  className,
}: {
  stats: MyStats;
  weeks: number;
  className: string;
}) {
  const { weeks: columns, months } = calendarOf(stats.calendar, stats.span.to, weeks);
  const heard = columns.flat().filter(({ level }) => level > 0).length;
  const grid = { gridTemplateColumns: `repeat(${columns.length}, minmax(0, 1fr))` };
  return (
    <div className={cn("space-y-1.5", className)}>
      <div aria-hidden className="grid text-sm text-ink/70" style={grid}>
        {months.map(({ week, month }) => (
          <span
            key={month}
            className="whitespace-nowrap"
            style={{ gridColumn: `${week + 1} / span 1` }}
          >
            {/* No room is left beside the last week. */}
            {week < columns.length - 1 ? monthText(month, "short") : ""}
          </span>
        ))}
      </div>
      <div
        role="img"
        aria-label={`You listened on ${heard} of the last ${columns.flat().length} days`}
        className="grid grid-flow-col gap-[3px] xl:gap-1"
        style={{ ...grid, gridTemplateRows: "repeat(7, auto)" }}
      >
        {columns.flat().map(({ day, listened_ms, level }) => (
          <span
            key={day}
            title={`${dayText(day, stats.span.to)}: ${level > 0 ? heardText(listened_ms) : "nothing"}`}
            className={cn("aspect-square rounded-[3px]", LEVEL_CLASS[level])}
          />
        ))}
      </div>
    </div>
  );
}

/** The last weeks, a square a day. */
function ListeningCalendar({ stats }: { stats: MyStats }) {
  const days = daysInYearTo(stats.calendar, stats.span.to);
  return (
    <StatsCard
      title="Your calendar"
      sub={`${counted(days, "day")} with a book in the last 12 months`}
      wide
    >
      {CALENDAR_SIZES.map((size) => (
        <CalendarGrid key={size.weeks} stats={stats} {...size} />
      ))}
      <div aria-hidden className={cn("flex items-center justify-end gap-1.5", quietClass)}>
        Less
        {([0, 1, 2, 3, 4] as const).map((level) => (
          <span key={level} className={cn("h-3.5 w-3.5 rounded-[3px]", LEVEL_CLASS[level])} />
        ))}
        More
      </div>
    </StatsCard>
  );
}

/** The viewer's goal for the year, and the form that changes it. */
function YearGoal({ stats, onSaved }: { stats: MyStats; onSaved: () => Promise<void> }) {
  const [editing, setEditing] = useState(false);
  const goal = stats.goal;
  const text = goal ? goalText(goal, stats.span.to) : null;
  return (
    <StatsCard
      title="Goal for the year"
      action={
        editing ? null : (
          <Button type="button" variant="ghost" onClick={() => setEditing(true)}>
            {goal ? "Change" : "Set a goal"}
          </Button>
        )
      }
    >
      {text ? (
        <div className="space-y-3">
          <p className="font-display text-3xl font-bold text-ink">{text.headline}</p>
          <ShareLine share={text.share} thick />
          <p className={quietClass}>{text.rest}</p>
        </div>
      ) : editing ? null : (
        <p className={quietClass}>Pick how many books or hours you would like to hear this year.</p>
      )}
      {editing ? (
        <GoalForm
          goal={goal}
          most={MOST_OWN}
          books
          onSave={async (next) => {
            await saveStatsSettings({ goal: next });
            await onSaved();
          }}
          onClose={() => setEditing(false)}
        />
      ) : null}
    </StatsCard>
  );
}

/** The viewer's records over the whole history, or nothing. */
function Records({
  stats,
  work,
}: {
  stats: MyStats;
  work: (id: string | null) => WorkSummary | undefined;
}) {
  const { sitting, fastest, longest_work_id, run } = stats.records;
  const longest = work(longest_work_id);
  const quickest = work(fastest?.work_id ?? null);
  const rows: { name: string; what: string; value: string }[] = [];
  if (sitting) {
    const day = new Date(sitting.started_at).toLocaleDateString("en", {
      month: "long",
      day: "numeric",
      year: "numeric",
    });
    const book = work(sitting.work_id)?.title;
    rows.push({
      name: "Longest sitting",
      what: book ? `${book}, ${day}` : day,
      value: heardText(sitting.listened_ms),
    });
  }
  if (fastest && quickest) {
    rows.push({
      name: "Fastest finish",
      what: quickest.title,
      value: counted(fastest.days, "day"),
    });
  }
  if (longest) {
    rows.push({
      name: "Longest book",
      what: longest.title,
      value: heardText((longest.length_minutes ?? 0) * 60_000),
    });
  }
  if (run && run.days > 1) {
    rows.push({
      name: "Longest run of days",
      what: `From ${dayText(run.from, stats.span.to)}`,
      value: counted(run.days, "day"),
    });
  }
  if (rows.length === 0) return null;
  return (
    <StatsCard title="Your records">
      <dl>
        {rows.map(({ name, what, value }) => (
          <div
            key={name}
            className="flex items-center gap-3 border-b border-ink/10 py-2 first:pt-0 last:border-0 last:pb-0"
          >
            <dt className="min-w-0 flex-1">
              <span className="block font-semibold text-ink">{name}</span>
              <span className={cn("block truncate", quietClass)}>{what}</span>
            </dt>
            <dd className="shrink-0 font-semibold text-ink">{value}</dd>
          </div>
        ))}
      </dl>
    </StatsCard>
  );
}

/** The year in one sentence. */
function yearText({ listened_ms, finished, run }: MyStats["year"]): string {
  const parts = [`${counted(finished, "book")} finished`, `${heardText(listened_ms)} listened`];
  if (run && run.days > 1) parts.push(`${counted(run.days, "day")} in a row at best`);
  return `${parts.join(", ")}.`;
}

/** Every book of the year, in a window of its own. */
function YearDialog({
  year,
  books,
  onOpen,
  onClose,
}: {
  year: MyStats["year"];
  books: readonly WorkSummary[];
  onOpen: OpenWork;
  onClose: () => void;
}) {
  const titleId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog
      ref={dialog}
      aria-labelledby={titleId}
      onClose={onClose}
      onClick={(event) => {
        // Outside the content is the backdrop, which is the dialog itself.
        if (event.target === event.currentTarget) onClose();
      }}
      className="m-auto max-h-[calc(100dvh-2rem)] w-[min(64rem,calc(100vw-2rem))] max-w-none overflow-y-auto rounded-xl border border-ink/10 bg-paper p-0 text-ink shadow-xl backdrop:bg-scrim"
    >
      <div className="space-y-5 p-5 sm:p-6">
        <div className="flex items-start justify-between gap-3">
          <div>
            <h2 id={titleId} className="font-display text-2xl font-semibold">
              Your {year.year} in books
            </h2>
            <p className="text-ink/80">{yearText(year)}</p>
          </div>
          <Button type="button" variant="ghost" aria-label="Close" onClick={onClose}>
            <X className="h-5 w-5" aria-hidden />
          </Button>
        </div>
        <ul className="grid grid-cols-[repeat(auto-fill,minmax(7rem,1fr))] gap-4">
          {books.map((book) => (
            <li key={book.id} className="min-w-0 space-y-1">
              <CoverButton
                work={book}
                onOpen={onOpen}
                size={360}
                className="h-auto w-full rounded-lg"
              />
              <span className="block truncate text-sm font-semibold">{book.title}</span>
            </li>
          ))}
        </ul>
        {year.finished > books.length ? (
          <p className={quietClass}>And {counted(year.finished - books.length, "more book")}.</p>
        ) : null}
      </div>
    </dialog>
  );
}

/** The banner over the viewer's own stats once the year has a finished book. */
function YearInBooks({
  stats,
  work,
  onOpen,
}: {
  stats: MyStats;
  work: (id: string | null) => WorkSummary | undefined;
  onOpen: OpenWork;
}) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const { year } = stats;
  const books = year.work_ids.flatMap((workId) => work(workId) ?? []);
  if (books.length === 0) return null;
  return (
    <section
      aria-labelledby={id}
      className="flex flex-wrap items-center gap-x-8 gap-y-5 rounded-xl bg-teal/10 p-5 sm:px-6"
    >
      <div className="flex-[1_1_16rem] space-y-2">
        <h2 id={id} className="font-display text-2xl font-semibold text-ink">
          Your {year.year} in books
        </h2>
        <p className="text-ink/80">{yearText(year)}</p>
        <Button type="button" onClick={() => setOpen(true)}>
          See your year
        </Button>
      </div>
      <div
        aria-hidden
        className="flex min-w-0 flex-[0_1_30rem] sm:flex-[0_1_17rem] sm:justify-end lg:flex-[0_1_30rem]"
      >
        {books.slice(0, BANNER_COVERS).map((book) => (
          <span
            key={book.id}
            className="-mr-5 min-w-0 flex-[0_1_7.5rem] last:mr-0 *:aspect-square *:h-auto *:w-full *:rounded-lg *:shadow-lg"
          >
            <PlainCover work={book} />
          </span>
        ))}
      </div>
      {open ? (
        <YearDialog
          year={year}
          books={books}
          onOpen={(book) => {
            setOpen(false);
            onOpen(book);
          }}
          onClose={() => setOpen(false)}
        />
      ) : null}
    </section>
  );
}

/**
 * What the viewer listened to, over a period and over their whole history.
 *
 * @param props - The days, and what opens a book, My taste and the sign-in
 *   page.
 */
export function StatsYou({
  period,
  onOpen,
  onTaste,
  onLogout,
}: {
  period: StatsPeriod;
  onOpen: OpenWork;
  onTaste: () => void;
  onLogout: () => void;
}) {
  const { answer, error, reload } = useStatsRead(
    useCallback(() => fetchMyStats(period), [period]),
    onLogout,
  );
  // The totals don't say which days they are for, so those of the period
  // shown before are dimmed until the new ones come, and never stay after a
  // read that failed.
  const stale = answer !== null && answer.span.period !== period;
  if (!answer || (stale && error)) return <StatsNotice error={error} />;
  const work = worksById(answer.works);
  const peak = peakHours(answer.hours);
  const inPeak = (hour: number) => peak !== null && (hour - peak + 24) % 24 < 3;
  const months = answer.months.slice(-12);
  return (
    <div className={cn("space-y-5 sm:space-y-6", stale && "opacity-50")} aria-busy={stale}>
      {error ? <StatsNotice error={error} /> : null}
      <YearInBooks stats={answer} work={work} onOpen={onOpen} />
      <div className={statsGridClass}>
        <StatsTotals totals={totalsOf(answer)} />
        <ListeningCalendar stats={answer} />
        {months.length > 1 ? (
          <StatsCard title="Month by month">
            <StatsBars
              bars={months.map(({ month, listened_ms }) => ({
                id: month,
                label: monthText(month, "short").slice(0, months.length > 6 ? 1 : 3),
                name: monthText(month, "full"),
                value: listened_ms,
                text: heardText(listened_ms),
              }))}
            />
          </StatsCard>
        ) : null}
        {answer.listened_ms > 0 ? (
          <>
            <StatsCard
              title="Time of day"
              sub={
                peak === null
                  ? "All around the clock"
                  : `Mostly between ${hourText(peak)} and ${hourText((peak + 3) % 24)}`
              }
            >
              <StatsBars
                bars={answer.hours.map((listened_ms, hour) => ({
                  id: String(hour),
                  label: hour % 6 === 0 ? hourText(hour) : "",
                  name: hourText(hour),
                  value: listened_ms,
                  text: heardText(listened_ms),
                  quiet: peak !== null && !inPeak(hour),
                }))}
              />
            </StatsCard>
            <StatsCard title="Day of the week">
              <StatsBars
                bars={WEEKDAYS.map((name, index) => ({
                  id: name,
                  label: name.slice(0, 3),
                  name,
                  value: answer.weekdays[index] ?? 0,
                  text: heardText(answer.weekdays[index] ?? 0),
                }))}
              />
            </StatsCard>
          </>
        ) : null}
        <YearGoal stats={answer} onSaved={reload} />
        {answer.authors.length > 0 ? (
          <StatsCard title="Authors you play most">
            <RankedNames names={heardNames(answer.authors)} />
          </StatsCard>
        ) : null}
        {answer.narrators.length > 0 ? (
          <StatsCard title="Narrators you play most">
            <RankedNames names={heardNames(answer.narrators)} />
          </StatsCard>
        ) : null}
        {answer.genres.length > 0 ? (
          <StatsCard
            title="Genres you play most"
            action={
              <Button type="button" variant="ghost" onClick={onTaste}>
                My taste
              </Button>
            }
          >
            <RankedNames names={heardNames(answer.genres)} />
          </StatsCard>
        ) : null}
        <Records stats={answer} work={work} />
      </div>
    </div>
  );
}
