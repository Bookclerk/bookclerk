import { useId, useMemo, useState, type ReactNode } from "react";
import { Copy, Download, RefreshCw } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { PageHeading } from "@/components/PageHeading";
import { Button } from "@/components/ui/button";
import { useReadPluginNames } from "@/components/usePluginNames";
import {
  DELIVERY_ACTIONS,
  UPKEEP_PARAM,
  activityPlugin,
  deliveryNote,
  duration,
  groupJobs,
  jobNote,
  jobProgress,
  jobTitle,
  openDeliveries,
  type DeliveryAction,
} from "@/lib/activity";
import {
  ackEventDelivery,
  cancelEventDelivery,
  cancelJob,
  fetchEventDeliveries,
  fetchJobs,
  fetchStatus,
  isApiError,
  resumeEventDelivery,
  retryEventDelivery,
  retryJob,
  signOut,
  triggerAcquire,
  triggerScan,
  type EventDeliveryInfo,
  type EventQueueStatus,
  type JobInfo,
  type StatusResponse,
} from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { askForFill } from "@/lib/fill";
import { useLatest, useLoad } from "@/lib/hooks";
import { coalesced } from "@/lib/latestRead";
import { inAppClick } from "@/lib/links";
import { useLiveRefresh } from "@/lib/live";
import { NO_PLUGIN_NAMES, namePluginKeys } from "@/lib/pluginNames";
import { useServerCan } from "@/lib/serverCan";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";

/** How often the page reads again while the live socket is down. */
const POLL_MS = 4_000;

/** And while it is up, so a read that failed once is made up for. */
const OPEN_POLL_MS = 30_000;

/** The Library showing only the books that did not download. */
const FAILED_BOOKS = "/library?status=error";

/** What the page shows, read together. */
interface Snapshot {
  /** The library's counts. */
  status: StatusResponse;
  /** The jobs, newest first. */
  jobs: JobInfo[];
  /** The plugin deliveries. */
  deliveries: EventDeliveryInfo[];
  /** When it was read, which its times are told against. */
  at: Date;
}

/** The request behind each delivery button. */
const DELIVERY_REQUESTS: Record<
  DeliveryAction,
  { label: string; send: (id: string) => Promise<unknown> }
> = {
  retry: { label: "Retry", send: retryEventDelivery },
  dismiss: { label: "Dismiss", send: ackEventDelivery },
  resume: { label: "Resume", send: resumeEventDelivery },
  cancel: { label: "Cancel", send: cancelEventDelivery },
};

/** One headline count, a link when there is a list behind it. */
function Stat({
  value,
  label,
  alarm = false,
  href,
  onOpen,
}: {
  value: ReactNode;
  label: string;
  alarm?: boolean;
  href?: string;
  /** Opens `href` inside the app. */
  onOpen?: () => void;
}) {
  const inner = (
    <>
      <span
        className={cn(
          "block font-display text-2xl font-semibold text-ink short:text-xl",
          alarm && "text-brick-text",
        )}
      >
        {value}
      </span>
      <span className={cn("block text-sm text-ink/70", href && "underline underline-offset-2")}>
        {label}
      </span>
    </>
  );
  return (
    <li>
      {href ? (
        <a
          href={href}
          onClick={inAppClick(() => onOpen?.())}
          className="block rounded-md focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-teal"
        >
          {inner}
        </a>
      ) : (
        inner
      )}
    </li>
  );
}

/** One job or delivery: its line, a smaller one, and its buttons. */
function Row({
  title,
  note,
  progress = null,
  facts,
  children,
}: {
  title: string;
  note: string;
  progress?: number | null;
  /** What a report about it needs, behind Details. */
  facts: [string, string | number | null | undefined][];
  children?: ReactNode;
}) {
  return (
    <li className="border-t border-ink/10 py-3 first:border-t-0">
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <p className="font-semibold text-ink [overflow-wrap:anywhere]">{title}</p>
          {progress !== null ? (
            <div
              role="progressbar"
              aria-label={title}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(progress * 100)}
              className="my-1.5 h-1.5 overflow-hidden rounded-full bg-ink/10"
            >
              <div
                className="h-full rounded-full bg-teal"
                style={{ width: `${progress * 100}%` }}
              />
            </div>
          ) : null}
          <p className="text-sm text-ink/70 [overflow-wrap:anywhere]">{note}</p>
          <details className="mt-1 text-xs text-ink/70">
            <summary className="w-fit cursor-pointer rounded-sm hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal">
              Details<span className="sr-only"> of {title}</span>
            </summary>
            <dl className="mt-1 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5">
              {facts
                .filter(([, value]) => value !== null && value !== undefined && value !== "")
                .map(([name, value]) => (
                  <div key={name} className="contents">
                    <dt>{name}</dt>
                    <dd className="font-mono text-ink [overflow-wrap:anywhere]">{value}</dd>
                  </div>
                ))}
            </dl>
          </details>
        </div>
        {children ? <div className="flex shrink-0 flex-wrap gap-1.5">{children}</div> : null}
      </div>
    </li>
  );
}

/** A named list of rows; nothing when it is empty and `empty` says nothing. */
function Section({
  title,
  empty,
  aside,
  children,
}: {
  title: string;
  empty?: string;
  aside?: ReactNode;
  children: ReactNode[];
}) {
  const id = useId();
  if (children.length === 0 && !empty) return null;
  return (
    <section aria-labelledby={id}>
      <h2 id={id} className="font-display text-lg font-semibold text-ink">
        {title}
      </h2>
      {aside}
      {children.length > 0 ? (
        <ul>{children}</ul>
      ) : (
        <p className="py-3 text-sm text-ink/70">{empty}</p>
      )}
    </section>
  );
}

/** The delivery queue's counts, and how quickly it is worked through. */
function QueueCounts({ events }: { events: EventQueueStatus }) {
  const speed = [
    events.oldest_pending_age_secs != null
      ? `the oldest has waited ${duration(events.oldest_pending_age_secs * 1000)}`
      : null,
    events.dispatch_latency_ms_avg != null
      ? `starts in ${duration(events.dispatch_latency_ms_avg)}`
      : null,
    events.handler_latency_ms_avg != null
      ? `takes ${duration(events.handler_latency_ms_avg)}`
      : null,
    events.retries_total ? `${events.retries_total} retried` : null,
    events.suspensions_total ? `${events.suspensions_total} paused so far` : null,
  ].filter(Boolean);
  return (
    <div className="space-y-0.5 pb-1 text-sm text-ink/70">
      <p>
        {events.pending} waiting, {events.running} running, {events.suspended} paused,{" "}
        <span className={cn(events.dead_letter > 0 && "font-semibold text-brick-text")}>
          {events.dead_letter} stopped
        </span>
      </p>
      {speed.length > 0 ? <p>On average: {speed.join(", ")}</p> : null}
    </div>
  );
}

/**
 * What the library is doing: the downloads, scans and other jobs that need
 * someone, run, wait or are done, and what it is delivering to plugins.
 * For the operator, Owners and Administrators.
 *
 * @param props - Sign-out callback and navigation.
 */
export function ActivityPage({ onLogout, nav }: { onLogout: () => void; nav: AppNavProps }) {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  // A failed read clears itself; a failed button stays until the next one.
  const [readError, setReadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [said, setSaid] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [upkeep, setUpkeep] = useState(() =>
    new URLSearchParams(window.location.search).has(UPKEEP_PARAM),
  );
  const logout = useLatest(onLogout);
  const acquires = useServerCan().acquire;

  // A busy library announces changes faster than three reads answer.
  const refresh = useMemo(
    () =>
      coalesced(async () => {
        try {
          const [status, jobs, deliveries] = await Promise.all([
            fetchStatus(),
            fetchJobs(),
            fetchEventDeliveries(),
          ]);
          setSnapshot({ status, jobs, deliveries, at: new Date() });
          setReadError(null);
        } catch (err) {
          if (isApiError(err) && err.status === 401) {
            logout.current();
            return;
          }
          setReadError(
            err instanceof Error ? err.message : "Could not read the library's activity",
          );
        }
      }),
    [logout],
  );

  useLoad(refresh);
  useLiveRefresh(["jobs", "deliveries", "library"], refresh, {
    pollMs: POLL_MS,
    openPollMs: OPEN_POLL_MS,
  });

  /**
   * Sends one button's request, says what came of it, and reads again.
   * `done` is said once it worked, or made from what `send` answers.
   */
  async function act<T>(
    key: string,
    done: string | ((answer: T) => string),
    send: () => Promise<T>,
  ) {
    setBusy(key);
    setActionError(null);
    setSaid("");
    try {
      const answer = await send();
      setSaid(typeof done === "string" ? done : done(answer));
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "That did not work");
    } finally {
      setBusy(null);
      await refresh();
    }
  }

  /** Lists ended upkeep or leaves it out, in the address too. */
  function showUpkeep(show: boolean) {
    setUpkeep(show);
    const params = new URLSearchParams(window.location.search);
    if (show) params.set(UPKEEP_PARAM, "1");
    else params.delete(UPKEEP_PARAM);
    const search = params.toString();
    window.history.replaceState(
      window.history.state,
      "",
      `${window.location.pathname}${search ? `?${search}` : ""}`,
    );
  }

  const names = useReadPluginNames() ?? NO_PLUGIN_NAMES;
  const status = snapshot?.status;
  const now = snapshot?.at ?? new Date(0);
  const groups = groupJobs(snapshot?.jobs ?? [], now, upkeep);
  const deliveries = openDeliveries(snapshot?.deliveries ?? []);

  /** One job's row; a failed one offers another try, an unfinished one a stop. */
  const jobRow = (job: JobInfo) => {
    const title = jobTitle(job, names);
    const { retry } = job;
    const open = job.status === "pending" || job.status === "running";
    return (
      <Row
        key={job.id}
        title={title}
        note={jobNote(job, now, names)}
        progress={job.status === "running" ? jobProgress(job) : null}
        facts={[
          ["Job", job.id],
          ["Kind", job.kind],
          ["Status", job.status],
          ["Progress", job.progress && namePluginKeys(job.progress, names)],
          ["Error", job.error_kind],
          ["Reason", job.error && namePluginKeys(job.error, names)],
          ["Tries", job.attempt_count ? `${job.attempt_count}/${job.max_attempts ?? "?"}` : null],
          ["Account", job.account],
          ["Asked for as", job.title_id],
          ["Asked at", job.created_at],
          ["Ended at", job.finished_at],
        ]}
      >
        {open ? (
          <Button
            type="button"
            variant="ghost"
            className="h-8"
            disabled={busy !== null}
            aria-label={`Cancel: ${title}`}
            onClick={() =>
              void act(job.id, `Cancellation requested: ${title}`, () => cancelJob(job.id))
            }
          >
            Cancel
          </Button>
        ) : retry && !job.superseded && (acquires || retry.action === "scan") ? (
          <Button
            type="button"
            variant="secondary"
            className="h-8"
            disabled={busy !== null}
            aria-label={`Try again: ${title}`}
            onClick={() => void act(job.id, "Asked for again", () => retryJob(retry))}
          >
            Try again
          </Button>
        ) : null}
      </Row>
    );
  };

  const error = actionError ?? readError;
  const quiet =
    snapshot !== null &&
    groups.needsYou.length + groups.running.length + groups.waiting.length === 0;
  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar
            nav={nav}
            onSignOut={async () => {
              await signOut();
              onLogout();
            }}
          />
        </div>
      </header>
      {/* Focusable, so the page scrolls from the keyboard when nothing in it takes focus. */}
      <div
        className="flex-1 overflow-y-auto px-3 py-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/40 sm:px-5"
        tabIndex={0}
      >
        <main className={cn("space-y-6", pageWidthClass)}>
          <PageHeading
            title="Activity"
            actions={
              <>
                <Button
                  type="button"
                  variant="secondary"
                  disabled={busy !== null}
                  onClick={() => void act("scan", "Scan asked for", triggerScan)}
                >
                  <RefreshCw className="h-4 w-4" aria-hidden />
                  Scan stores
                </Button>
                {acquires ? (
                  <>
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={busy !== null || !status || status.pending === 0}
                      onClick={() =>
                        void act("acquire", "Downloads asked for", () => triggerAcquire({}))
                      }
                    >
                      <Download className="h-4 w-4" aria-hidden />
                      {status && status.pending > 0 ? `Acquire ${status.pending}` : "Acquire"}
                    </Button>
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={busy !== null}
                      onClick={() =>
                        void act(
                          "fill",
                          (said) => said ?? "",
                          () => askForFill(),
                        )
                      }
                    >
                      <Copy className="h-4 w-4" aria-hidden />
                      Fill destinations
                    </Button>
                  </>
                ) : null}
              </>
            }
          >
            <p className="text-sm text-ink/70">
              Downloads, scans and what the library sends to its plugins.
              {acquires
                ? null
                : " This library has no storage, so it cannot download or play books."}
            </p>
          </PageHeading>
          {error ? (
            <p role="alert" className="text-sm font-medium text-brick-text">
              {error}
            </p>
          ) : null}
          <p role="status" className="sr-only">
            {said}
          </p>
          {status ? (
            <ul className="flex flex-wrap gap-x-10 gap-y-4">
              <Stat value={status.books} label={status.books === 1 ? "book" : "books"} />
              <Stat value={status.pending} label="waiting" />
              <Stat value={status.in_progress} label="in progress" />
              <Stat
                value={status.error}
                label="did not download"
                alarm={status.error > 0}
                href={status.error > 0 ? FAILED_BOOKS : undefined}
                onOpen={() => {
                  // The Library reads its filters from the address.
                  window.history.pushState(null, "", FAILED_BOOKS);
                  nav.onNavigate("library");
                }}
              />
              {acquires ? (
                <Stat value={storeLabel(status.storage_backend)} label="storage" />
              ) : null}
            </ul>
          ) : null}
          {snapshot ? (
            <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,26rem),1fr))] items-start gap-x-12 gap-y-8">
              <div className="space-y-6">
                <Section title="Needs you">{groups.needsYou.map(jobRow)}</Section>
                <Section title="Running">{groups.running.map(jobRow)}</Section>
                <Section title="Waiting">{groups.waiting.map(jobRow)}</Section>
                {quiet ? (
                  <p className="text-sm text-ink/70">
                    Nothing is running, waiting or in need of you.
                  </p>
                ) : null}
              </div>
              <div className="space-y-6">
                <Section title="Done today" empty="Nothing yet.">
                  {groups.today.map(jobRow)}
                </Section>
                <Section title="Earlier">{groups.earlier.map(jobRow)}</Section>
                {upkeep || groups.hiddenUpkeep > 0 ? (
                  <a
                    href={upkeep ? "/activity" : `/activity?${UPKEEP_PARAM}=1`}
                    onClick={inAppClick(() => showUpkeep(!upkeep))}
                    className="inline-block rounded-sm text-sm text-teal-text underline underline-offset-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
                  >
                    {upkeep
                      ? "Hide the library's own upkeep"
                      : `Show the library's own upkeep (${groups.hiddenUpkeep})`}
                  </a>
                ) : null}
              </div>
              <Section
                title="Plugin deliveries"
                empty="Nothing is on its way to a plugin."
                aside={status?.events ? <QueueCounts events={status.events} /> : null}
              >
                {deliveries.map(({ row, state }) => {
                  const name = activityPlugin(row.pluginId, names);
                  return (
                    <Row
                      key={row.id}
                      title={name}
                      note={deliveryNote(row, state, now, names)}
                      facts={[
                        ["Delivery", namePluginKeys(row.id, names)],
                        ["Event", row.eventId],
                        ["State", row.state],
                        ["Tries", row.attemptCount],
                        ["Reason", row.errorMessage && namePluginKeys(row.errorMessage, names)],
                        ["Changed at", row.updatedAt],
                      ]}
                    >
                      {DELIVERY_ACTIONS[state].map((action, i) => {
                        const { label, send } = DELIVERY_REQUESTS[action];
                        return (
                          <Button
                            key={action}
                            type="button"
                            variant={i === 0 && action !== "cancel" ? "secondary" : "ghost"}
                            className="h-8"
                            disabled={busy !== null}
                            aria-label={`${label}: delivery to ${name}`}
                            onClick={() =>
                              void act(row.id, `${label}: delivery to ${name}`, () => send(row.id))
                            }
                          >
                            {label}
                          </Button>
                        );
                      })}
                    </Row>
                  );
                })}
              </Section>
            </div>
          ) : error ? null : (
            <p role="status" className="text-sm text-ink/70">
              Loading…
            </p>
          )}
        </main>
      </div>
    </div>
  );
}
