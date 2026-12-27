import { useId, type ReactNode } from "react";
import { UserAvatar } from "@/components/UserAvatar";
import { WorkCover } from "@/components/WorkCover";
import type { CoverSize, QueueWisher, WorkSummary } from "@/lib/api";
import { userDisplayLabel } from "@/lib/userLabel";
import { cn } from "@/lib/utils";

/** The cards of a part of the Stats page: as many across as fit, each growing to fill its row. */
export const statsGridClass =
  "flex flex-wrap gap-4 sm:gap-6 *:min-w-0 *:grow *:basis-[min(100%,max(21rem,22%))]";

/** The style of a quiet line under a name or a number. */
export const quietClass = "text-sm text-ink/70";

/** Opens a book. */
export type OpenWork = (work: WorkSummary) => void;

/**
 * One card of the Stats page, named by its heading.
 *
 * @param props - `sub` is a quiet line under the title, `action` sits at
 *   the end of the heading's row, and `wide` takes the whole row, or
 *   with `"most"` leaves room for one other card beside it.
 */
export function StatsCard({
  title,
  sub,
  action,
  wide = false,
  children,
}: {
  title: string;
  sub?: ReactNode;
  action?: ReactNode;
  wide?: boolean | "most";
  children: ReactNode;
}) {
  const id = useId();
  return (
    <section
      aria-labelledby={id}
      className={cn(
        "flex flex-col gap-3.5 rounded-xl bg-card p-4 shadow-sm ring-1 ring-ink/10 sm:p-5",
        wide === true && "basis-full!",
        wide === "most" && "basis-[min(100%,max(42rem,62%))]!",
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
        <div className="min-w-0">
          <h2 id={id} className="font-display text-lg font-semibold text-ink">
            {title}
          </h2>
          {sub ? <p className={quietClass}>{sub}</p> : null}
        </div>
        {action}
      </div>
      {children}
    </section>
  );
}

/** One number of {@link StatsTotals}. */
export interface Total {
  /** The number, as text. */
  value: string;
  /** What it counts. */
  name: string;
  /** A quiet line under it. */
  note?: string;
}

/**
 * The large numbers at the top of a part of the page.
 *
 * @param props - The numbers.
 */
export function StatsTotals({ totals }: { totals: readonly Total[] }) {
  return (
    <dl className="flex basis-full! flex-wrap gap-px overflow-hidden rounded-xl bg-ink/10 shadow-sm ring-1 ring-ink/10">
      {totals.map(({ value, name, note }) => (
        <div key={name} className="flex flex-[1_1_8.5rem] flex-col bg-card px-4 py-3.5 sm:px-5">
          {/* The number is read after its name, and drawn above it. */}
          <dt className="order-2 text-ink">{name}</dt>
          <dd className="order-1 font-display text-2xl font-bold text-ink lg:text-3xl short:text-2xl">
            {value}
          </dd>
          {note ? <dd className={cn("order-3", quietClass)}>{note}</dd> : null}
        </div>
      ))}
    </dl>
  );
}

/**
 * A share drawn as a filled line. The numbers beside it say the same, so a
 * screen reader skips it.
 *
 * @param props - `share` from 0 to 1, and whether it is drawn thick.
 */
export function ShareLine({ share, thick = false }: { share: number; thick?: boolean }) {
  return (
    <span
      aria-hidden
      className={cn("block overflow-hidden rounded-full bg-ink/10", thick ? "h-2.5" : "h-1.5")}
    >
      <span
        className="block h-full rounded-full bg-teal"
        style={{ width: `${Math.max(0, Math.min(1, share)) * 100}%` }}
      />
    </span>
  );
}

/** One row of {@link RankedNames}. */
export interface RankedName {
  /** The name. */
  name: string;
  /** What it is ranked by. */
  value: number;
  /** That in words. */
  text: string;
}

/**
 * Names with the most of something, each with a line as long as its share
 * of the first.
 *
 * @param props - The names, the most first.
 */
export function RankedNames({ names }: { names: readonly RankedName[] }) {
  const most = Math.max(...names.map(({ value }) => value), 1);
  return (
    <ol className="space-y-3">
      {names.map(({ name, value, text }, i) => (
        // Two may share a name: a store served by two installs of its plugin.
        <li key={`${i} ${name}`} className="space-y-1.5">
          <div className="flex items-baseline justify-between gap-3">
            <span className="min-w-0 truncate font-semibold text-ink" title={name}>
              {name}
            </span>
            <span className={cn("shrink-0 tabular-nums", quietClass)}>{text}</span>
          </div>
          <ShareLine share={value / most} />
        </li>
      ))}
    </ol>
  );
}

/** One bar of {@link StatsBars}. */
export interface Bar {
  /** What tells it apart from the others. */
  id: string;
  /** Its name under it; empty for none. */
  label: string;
  /** Its name in full, for its tooltip and a screen reader. */
  name: string;
  /** Its height, against the highest. */
  value: number;
  /** Its value in words. */
  text: string;
  /** Whether it is drawn quieter than the others. */
  quiet?: boolean;
}

/**
 * Upright bars with their names under them. Each bar says its name and
 * value when it is pointed at, and to a screen reader.
 *
 * @param props - The bars, in order.
 */
export function StatsBars({ bars }: { bars: readonly Bar[] }) {
  const most = Math.max(...bars.map(({ value }) => value), 1);
  return (
    <ol className="flex h-40 items-stretch gap-1">
      {bars.map(({ id, label, name, value, text, quiet }) => (
        <li
          key={id}
          title={`${name}: ${text}`}
          className="group flex min-w-0 flex-1 flex-col items-center gap-1.5"
        >
          <span className="sr-only">{`${name}: ${text}`}</span>
          <span aria-hidden className="flex w-full flex-1 items-end justify-center">
            <span
              className={cn(
                "block min-h-0.5 w-full max-w-12 rounded-t transition-[filter] group-hover:brightness-110",
                value <= 0
                  ? "bg-ink/15"
                  : quiet
                    ? "bg-[color-mix(in_srgb,var(--color-teal)_45%,var(--color-card-mid))]"
                    : "bg-teal",
              )}
              style={{ height: `${(value / most) * 100}%` }}
            />
          </span>
          {/* With many bars only a few are named, each from its bar on. */}
          <span
            aria-hidden
            className={cn(
              "h-5 whitespace-nowrap text-sm text-ink/70",
              bars.length > 12 && "self-start",
            )}
          >
            {label}
          </span>
        </li>
      ))}
    </ol>
  );
}

/**
 * A patron's picture. Their name stands beside it, so a screen reader
 * skips it.
 *
 * @param props - The patron and the picture's size.
 */
export function PatronPicture({
  patron,
  className,
}: {
  patron: QueueWisher | undefined;
  className?: string;
}) {
  // The picture is of the identity they chose, which only the choice names.
  const chosen = /^sso:(\d+)$/.exec(patron?.avatar_source ?? "")?.[1];
  return (
    <span aria-hidden className="shrink-0">
      <UserAvatar
        userId={patron?.user_id ?? undefined}
        label={patron ? userDisplayLabel(patron) : "?"}
        hasAvatar={patron?.has_avatar}
        avatarSource={patron?.avatar_source}
        gravatarHash={patron?.gravatar_hash}
        ssoPictures={
          patron?.picture_path
            ? [
                {
                  identity_id: patron.identity_id ?? Number(chosen ?? 0),
                  provider: "sso",
                  picture_url: patron.picture_url ?? "",
                  picture_path: patron.picture_path,
                },
              ]
            : []
        }
        className={cn(
          // Initials need more than the menu's fill to stand out on a dark card.
          "h-9 w-9 text-sm dark:*:bg-[color-mix(in_srgb,var(--color-teal)_28%,var(--color-card))]",
          className,
        )}
      />
    </span>
  );
}

/**
 * A book's cover as a button that opens the book.
 *
 * @param props - The book, what opens it, the picture to ask for (`size`:
 *   360 for a cover drawn wider than a row's), and the cover's classes.
 */
export function CoverButton({
  work,
  onOpen,
  size = 128,
  className,
}: {
  work: WorkSummary;
  onOpen: OpenWork;
  size?: CoverSize;
  className?: string;
}) {
  return (
    <button
      type="button"
      onClick={() => onOpen(work)}
      aria-label={`Open details for ${work.title}`}
      title={work.title}
      className={cn(
        "block aspect-square h-12 w-12 shrink-0 overflow-hidden rounded-md bg-fold shadow-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal",
        className,
      )}
    >
      <WorkCover work={work} size={size} />
    </button>
  );
}

/**
 * A book's cover that opens nothing, beside a title that does.
 *
 * @param props - The book.
 */
export function PlainCover({ work }: { work: WorkSummary }) {
  return (
    <span className="block h-12 w-12 overflow-hidden rounded-md bg-fold shadow-sm">
      <WorkCover work={work} size={128} />
    </span>
  );
}

/**
 * A book in a list: its cover, its title, a quiet line and something at
 * the end of the row.
 *
 * @param props - The book, the title when it is not the book's, the line
 *   under it, and the end of the row.
 */
export function BookLine({
  work,
  title,
  sub,
  end,
  onOpen,
}: {
  work: WorkSummary;
  title?: ReactNode;
  sub?: ReactNode;
  end?: ReactNode;
  onOpen: OpenWork;
}) {
  return (
    <li className="flex items-center gap-3 border-b border-ink/10 py-2 first:pt-0 last:border-0 last:pb-0">
      <CoverButton work={work} onOpen={onOpen} />
      <span className="min-w-0 flex-1">
        <span className="block truncate font-semibold text-ink">{title ?? work.title}</span>
        {sub ? <span className={cn("block truncate", quietClass)}>{sub}</span> : null}
      </span>
      {end ? <span className={cn("shrink-0", quietClass)}>{end}</span> : null}
    </li>
  );
}

/**
 * What stands in for a part of the page while it loads or when it could not.
 *
 * @param props - The error, or `null` while loading.
 */
export function StatsNotice({ error }: { error: string | null }) {
  return error ? (
    <p
      className="rounded-md border border-brick/25 bg-brick/5 px-3 py-2 text-sm text-brick-text"
      role="alert"
    >
      {error}
    </p>
  ) : (
    <p className={quietClass} role="status">
      Loading…
    </p>
  );
}
