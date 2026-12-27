import { useCallback, useId, useState } from "react";
import { Compass, Flame, Hourglass, Moon, type LucideIcon } from "lucide-react";
import { GoalForm, MOST_SHARED } from "@/components/GoalForm";
import {
  BookLine,
  CoverButton,
  PatronPicture,
  PlainCover,
  ShareLine,
  StatsCard,
  StatsNotice,
  quietClass,
  statsGridClass,
  type OpenWork,
} from "@/components/StatsParts";
import { StatsTaste } from "@/components/StatsTaste";
import { useStatsRead, useStatsRefresh } from "@/components/statsRead";
import { Button } from "@/components/ui/button";
import type { QueueWisher, WorkSummary } from "@/lib/api";
import {
  BOARD_ORDERS,
  counted,
  fetchPatronStats,
  goalText,
  heardText,
  joinNames,
  rankBoard,
  safeToDiscuss,
  saveSharedGoal,
  saveStatsSettings,
  shareMyStats,
  whenText,
  type Award,
  type AwardKind,
  type BoardOrder,
  type ListenKind,
  type PatronStats,
  type StatsPeriod,
  patronName,
  worksById,
} from "@/lib/stats";
import { cn } from "@/lib/utils";

/** How often the page reads again who is listening now, in milliseconds. */
const REFRESH_MS = 60_000;

/** The days the leaderboard is over, in words. */
const PERIOD_TEXT: Record<StatsPeriod, string> = {
  week: "The last 7 days",
  month: "The last 30 days",
  year: "This year",
  all: "Since listening was first recorded",
};

/** What somebody did, between their name and the book. */
const DID: Record<ListenKind, string> = {
  started: "started",
  halfway: "got halfway through",
  finished: "finished",
  reviewed: "reviewed",
};

/** Each award's name and icon. */
const AWARDS: Record<AwardKind, { name: string; icon: LucideIcon }> = {
  night_owl: { name: "Night owl", icon: Moon },
  longest_sitting: { name: "Longest sitting", icon: Hourglass },
  explorer: { name: "Explorer", icon: Compass },
  on_a_roll: { name: "On a roll", icon: Flame },
};

/** What an award was earned with. */
function awardText({ kind, listened_ms, count }: Award): string {
  switch (kind) {
    case "night_owl":
      return `${heardText(listened_ms ?? 0)} between 10 PM and 4 AM`;
    case "longest_sitting":
      return `${heardText(listened_ms ?? 0)} in one go`;
    case "explorer":
      return counted(count ?? 0, "genre");
    case "on_a_roll":
      return `${counted(count ?? 0, "day")} in a row`;
  }
}

/** What every card of this part needs. */
interface PartProps {
  /** The answer shown. */
  stats: PatronStats;
  /** When it was read, in milliseconds. */
  readAt: number;
  /** A patron by id. */
  patron: (id: number) => QueueWisher | undefined;
  /** A named book by id. */
  work: (id: string) => WorkSummary | undefined;
  /** The viewer's id. */
  viewer: number | undefined;
  /** Opens a book. */
  onOpen: OpenWork;
}

/** Who is listening right now, or nothing. */
function ListeningNow({ stats, patron, work, viewer, onOpen }: PartProps) {
  const id = useId();
  const now = stats.now.flatMap((entry) => {
    const book = work(entry.work_id);
    return book ? [{ ...entry, book }] : [];
  });
  if (now.length === 0) return null;
  return (
    <section aria-labelledby={id} className="space-y-3">
      <h2 id={id} className="font-display text-lg font-semibold text-ink">
        Listening now
      </h2>
      <ul className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,max(18rem,(100%-3rem)/4)),1fr))] gap-4">
        {now.map(({ user_id, chapter, book }) => (
          <li
            key={user_id}
            className="flex min-w-0 items-center gap-3.5 rounded-xl bg-card p-3 shadow-sm ring-1 ring-ink/10"
          >
            <CoverButton
              work={book}
              onOpen={onOpen}
              size={360}
              className="h-20 w-20 short:h-14 short:w-14"
            />
            <span className="min-w-0 flex-1 space-y-0.5">
              <span className="flex items-center gap-2">
                <PatronPicture patron={patron(user_id)} className="h-6 w-6 text-xs" />
                <span className="truncate font-semibold text-ink">
                  {patronName(patron(user_id), viewer)}
                </span>
              </span>
              <span className="block truncate font-semibold text-ink">{book.title}</span>
              {chapter !== null ? (
                <span className={cn("block", quietClass)}>Chapter {chapter}</span>
              ) : null}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The leaderboard and what it ranks by. */
function Leaderboard({
  stats,
  patron,
  viewer,
  order,
  onOrder,
}: PartProps & { order: BoardOrder; onOrder: (order: BoardOrder) => void }) {
  const rows = rankBoard(stats.board, order, viewer);
  const most = Math.max(rows[0]?.value ?? 0, 1);
  return (
    <StatsCard
      title="Leaderboard"
      sub={PERIOD_TEXT[stats.span.period]}
      action={
        <select
          aria-label="Rank by"
          className="h-10 rounded-md border border-ink/15 bg-card-strong px-3 text-sm text-ink focus-visible:outline-2 focus-visible:outline-teal"
          value={order}
          onChange={(event) =>
            onOrder(BOARD_ORDERS.find(({ id }) => id === event.target.value)?.id ?? "time")
          }
        >
          {BOARD_ORDERS.map(({ id, label }) => (
            <option key={id} value={id}>
              {label}
            </option>
          ))}
        </select>
      }
    >
      {rows.length === 0 || (rows[0]?.value ?? 0) === 0 ? (
        <p className={quietClass}>Nobody has anything to show for these days yet.</p>
      ) : (
        <ol className="space-y-1">
          {rows.map(({ user_id, rank, value, text }) => (
            <li
              key={user_id}
              className={cn(
                "-mx-2 flex items-center gap-3 rounded-lg px-2 py-2",
                user_id === viewer && "bg-teal/10",
              )}
            >
              <span className="w-5 shrink-0 text-center font-display text-lg font-semibold text-ink">
                <span className="sr-only">Place </span>
                {rank}
              </span>
              <PatronPicture patron={patron(user_id)} />
              <span className="min-w-0 flex-1 space-y-1.5">
                <span className="flex items-baseline justify-between gap-3">
                  <span className="truncate font-semibold text-ink">
                    {patronName(patron(user_id), viewer)}
                  </span>
                  <span className="shrink-0 font-semibold text-ink tabular-nums">{text}</span>
                </span>
                <ShareLine share={value / most} />
              </span>
            </li>
          ))}
        </ol>
      )}
    </StatsCard>
  );
}

/** What patrons started and finished lately. */
function LatestListens({ stats, readAt, patron, work, viewer, onOpen }: PartProps) {
  const events = stats.latest.flatMap((event) => {
    const book = work(event.work_id);
    return book ? [{ ...event, book }] : [];
  });
  return (
    <StatsCard title="Latest listens">
      {events.length === 0 ? (
        <p className={quietClass}>Nobody has started or finished a book in the last 30 days.</p>
      ) : (
        <ul>
          {events.map(({ user_id, kind, at, day, book }) => (
            <li
              key={`${user_id}-${kind}-${book.id}`}
              className="flex items-center gap-3 border-b border-ink/10 py-2 first:pt-0 last:border-0 last:pb-0"
            >
              <PatronPicture patron={patron(user_id)} />
              <span className="min-w-0 flex-1">
                <span className="block text-ink">
                  <span className="font-semibold">{patronName(patron(user_id), viewer)}</span>{" "}
                  {DID[kind]}{" "}
                  <button
                    type="button"
                    onClick={() => onOpen(book)}
                    className="rounded-sm text-left font-semibold text-teal-text underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-teal"
                  >
                    {book.title}
                  </button>
                </span>
                <time dateTime={at} className={cn("block", quietClass)}>
                  {whenText(at, readAt, day)}
                </time>
              </span>
              {/* The title beside it opens the same book. */}
              <span aria-hidden className="shrink-0">
                <PlainCover work={book} />
              </span>
            </li>
          ))}
        </ul>
      )}
    </StatsCard>
  );
}

/** The awards of the last 30 days, or nothing. */
function Awards({ stats, patron, viewer }: PartProps) {
  if (stats.awards.length === 0) return null;
  return (
    <StatsCard title="Awards" sub="For the last 30 days">
      <ul className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,12rem),1fr))] gap-3">
        {stats.awards.map((award) => {
          const { name, icon: Icon } = AWARDS[award.kind];
          return (
            <li key={award.kind} className="flex gap-3 rounded-lg bg-card-mid p-3.5">
              <span className="flex h-11 w-11 shrink-0 items-center justify-center rounded-full bg-teal/20 text-teal-text">
                <Icon className="h-5 w-5" aria-hidden />
              </span>
              <span className="min-w-0">
                <span className="block font-semibold text-ink">{name}</span>
                <span className="block truncate text-ink">
                  {patronName(patron(award.user_id), viewer)}
                </span>
                <span className={cn("block", quietClass)}>{awardText(award)}</span>
              </span>
            </li>
          );
        })}
      </ul>
    </StatsCard>
  );
}

/** Books the viewer is in with others, and how much of each is safe to discuss. */
function InTheSameBook({ stats, work, viewer, onOpen }: PartProps) {
  const books = stats.together.flatMap((entry) => {
    const book = work(entry.work_id);
    return book ? [{ ...entry, book }] : [];
  });
  if (books.length === 0) return null;
  const name = (patron: QueueWisher) => patronName(patron, viewer);
  return (
    <StatsCard title="In the same book" sub="Who you can talk to, and about how much">
      <ul className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,17rem),1fr))] gap-x-8 gap-y-5">
        {books.map(({ book, places }) => {
          const patrons = places.patrons.map(({ patron }) => patron);
          return (
            <li key={book.id} className="flex min-w-0 gap-3.5">
              <CoverButton work={book} onOpen={onOpen} className="h-16 w-16" />
              <span className="min-w-0 flex-1 space-y-1">
                <span className="block truncate font-semibold text-ink">{book.title}</span>
                <span className="flex items-center gap-2">
                  <span className="flex shrink-0 -space-x-1.5">
                    {patrons.slice(0, 5).map((patron, index) => (
                      <PatronPicture
                        key={patron.user_id ?? index}
                        patron={patron}
                        className="h-7 w-7 rounded-full text-xs ring-2 ring-card"
                      />
                    ))}
                  </span>
                  <span className={cn("min-w-0 truncate", quietClass)}>
                    {joinNames(patrons.map(name))}
                  </span>
                </span>
                {safeToDiscuss(places, name).map((line) => (
                  <span key={line} className="block text-sm text-ink">
                    {line}
                  </span>
                ))}
              </span>
            </li>
          );
        })}
      </ul>
    </StatsCard>
  );
}

/** The year's shared hours, its goal, and the books the most patrons played. */
function Together({
  stats,
  work,
  onGoal,
  onOpen,
}: PartProps & { onGoal: (hours: number | null) => Promise<void> }) {
  const [editing, setEditing] = useState(false);
  const { listened_ms, goal_hours, may_set_goal: maySetGoal, most_played } = stats.year;
  const hours = Math.floor(listened_ms / 3_600_000);
  const goal =
    goal_hours === null
      ? null
      : goalText({ kind: "hours", target: goal_hours, done: hours }, stats.span.to);
  const played = most_played.flatMap((entry) => {
    const book = work(entry.work_id);
    return book ? [{ ...entry, book }] : [];
  });
  return (
    <StatsCard
      title="Together"
      sub="This year"
      wide="most"
      action={
        maySetGoal && !editing ? (
          <Button type="button" variant="ghost" onClick={() => setEditing(true)}>
            {goal ? "Change the goal" : "Set a goal"}
          </Button>
        ) : null
      }
    >
      <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,20rem),1fr))] gap-x-12 gap-y-6">
        <div className="space-y-3">
          <p className="font-display text-3xl font-bold text-ink">{heardText(listened_ms)}</p>
          {goal ? <ShareLine share={goal.share} thick /> : null}
          {editing ? (
            <GoalForm
              goal={goal_hours === null ? null : { kind: "hours", target: goal_hours }}
              most={MOST_SHARED}
              books={false}
              onSave={(next) => onGoal(next?.target ?? null)}
              onClose={() => setEditing(false)}
            />
          ) : (
            <p className={quietClass}>
              {goal_hours === null
                ? "By everyone who shares their listening"
                : `Of the ${goal_hours.toLocaleString("en")} hours the library is aiming for`}
            </p>
          )}
        </div>
        {played.length > 0 ? (
          <div className="space-y-2">
            <h3 className="font-semibold text-ink">Played by the most patrons</h3>
            <ul className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,15rem),1fr))] gap-x-6 gap-y-3 *:border-0 *:py-0">
              {played.map(({ book, patrons }) => (
                <BookLine
                  key={book.id}
                  work={book}
                  sub={counted(patrons, "patron")}
                  onOpen={onOpen}
                />
              ))}
            </ul>
          </div>
        ) : null}
      </div>
    </StatsCard>
  );
}

/**
 * What the patrons listen to together, for a viewer who shows theirs. The
 * server leaves out who and what the viewer may not see.
 *
 * @param props - The days and order of the leaderboard, the viewer, and
 *   handlers.
 */
export function StatsEveryone({
  period,
  order,
  viewer,
  onOrder,
  onOpen,
  onLogout,
}: {
  period: StatsPeriod;
  order: BoardOrder;
  viewer: number | undefined;
  onOrder: (order: BoardOrder) => void;
  onOpen: OpenWork;
  onLogout: () => void;
}) {
  const { answer, readAt, error, reload } = useStatsRead(
    useCallback(() => fetchPatronStats(period), [period]),
    onLogout,
  );
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);

  useStatsRefresh(reload, REFRESH_MS);

  /**
   * Saves one of the viewer's choices, then reads the page by it. It reads
   * after a failure too: a part of the choice may have been saved.
   */
  async function choose(save: () => Promise<void>) {
    setBusy(true);
    setFailed(null);
    try {
      await save();
    } catch (err) {
      setFailed(err instanceof Error ? err.message : "Could not save your choice");
    }
    await reload();
    setBusy(false);
  }

  if (!answer) return <StatsNotice error={error} />;
  const problem = failed ?? error;
  if (answer.state !== "on") {
    const hidden = answer.state === "hidden";
    return (
      <div className="space-y-4">
        {problem ? <StatsNotice error={problem} /> : null}
        <StatsCard title={hidden ? "You are hidden" : "Listening is private here"}>
          <p className="max-w-[60ch] text-ink/80">
            {hidden
              ? "Other patrons don't see what you listen to, and you don't see theirs. Your own stats and the library's still work."
              : "This library doesn't show patrons each other's listening. Your own stats and the library's still work."}
          </p>
          {hidden ? (
            <div>
              <Button
                type="button"
                disabled={busy}
                onClick={() => void choose(() => shareMyStats(true))}
              >
                Join in
              </Button>
            </div>
          ) : null}
        </StatsCard>
      </div>
    );
  }

  const patrons = new Map(answer.patrons.map((patron) => [patron.user_id, patron]));
  const part: PartProps = {
    stats: answer,
    readAt,
    patron: (id) => patrons.get(id),
    work: worksById(answer.works),
    viewer,
    onOpen,
  };
  return (
    <div className="space-y-5 sm:space-y-6">
      {problem ? <StatsNotice error={problem} /> : null}
      {answer.notice ? (
        <div
          role="note"
          className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-xl bg-teal/10 py-2.5 pr-3 pl-4 text-ink"
        >
          <p className="flex-[1_1_18rem]">
            Patrons here see each other's listening. You can leave at any time.
          </p>
          <div className="flex gap-2">
            <Button
              type="button"
              variant="ghost"
              disabled={busy}
              onClick={() =>
                void choose(async () => {
                  await shareMyStats(false);
                  await saveStatsSettings({ notice_seen: true });
                })
              }
            >
              Hide me
            </Button>
            <Button
              type="button"
              variant="secondary"
              disabled={busy}
              onClick={() => void choose(() => saveStatsSettings({ notice_seen: true }))}
            >
              Got it
            </Button>
          </div>
        </div>
      ) : null}
      <ListeningNow {...part} />
      <div className={cn(statsGridClass, "*:basis-[min(100%,max(21rem,30%))]")}>
        <Leaderboard {...part} order={order} onOrder={onOrder} />
        <LatestListens {...part} />
        <Awards {...part} />
        <InTheSameBook {...part} />
        <StatsTaste viewer={viewer} onOpen={onOpen} onLogout={onLogout} />
        <Together
          {...part}
          onGoal={async (hours) => {
            await saveSharedGoal(hours);
            await reload();
          }}
        />
      </div>
      {answer.notice ? null : (
        <p className={quietClass}>
          You are part of this.{" "}
          <button
            type="button"
            disabled={busy}
            onClick={() => void choose(() => shareMyStats(false))}
            className="rounded-sm font-semibold text-teal-text underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-teal"
          >
            Hide me
          </button>{" "}
          to keep your listening to yourself. You then don't see the others' either.
        </p>
      )}
    </div>
  );
}
