import { useCallback, useId, useState } from "react";
import { ChevronRight } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import {
  BranchDetails,
  BranchMeters,
  KindTag,
  LiveState,
  MetersNote,
} from "@/components/BranchHealth";
import { PageHeading } from "@/components/PageHeading";
import {
  PluginNamesContext,
  usePluginNames,
  useReadPluginNames,
} from "@/components/usePluginNames";
import { jobNote, jobProgress, jobTitle } from "@/lib/activity";
import {
  fetchJobs,
  fetchLibraryStatus,
  isApiError,
  signOut,
  type ConfigNodeView,
  type JobInfo,
  type LibraryStatusResponse,
} from "@/lib/api";
import { branchFacts, branchKind, branchName, type Branch } from "@/lib/branches";
import { useLatest, useLoad } from "@/lib/hooks";
import { libraryFigures, type LibraryFigure } from "@/lib/libraryStatus";
import { inAppClick } from "@/lib/links";
import { useLiveRefresh } from "@/lib/live";
import { showActivityNav } from "@/lib/nav";
import { ownerName, relationshipLabel } from "@/lib/nodeFormat";
import { pathForView } from "@/lib/routes";
import { pathForSettings } from "@/lib/settingsPages";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";

/**
 * How often the page re-reads library status while the live socket is
 * down (nodes report every 15 s).
 */
const REFRESH_MS = 15_000;

/**
 * Re-read while the socket is up too: a node that stops heartbeating
 * changes no row, it just ages out of `live`.
 */
const OPEN_REFRESH_MS = 60_000;

/**
 * One headline figure.
 *
 * @param props - See {@link LibraryFigure}.
 */
function Figure({ value, label, detail, alarm }: LibraryFigure) {
  return (
    <li className="min-w-0">
      <span
        className={cn(
          "block font-display text-[1.75rem]/8.5 font-semibold",
          alarm ? "text-brick-text" : "text-ink",
        )}
      >
        {value}
      </span>
      <span className="block font-semibold text-ink">{label}</span>
      {detail ? <span className="block text-ink/70">{detail}</span> : null}
    </li>
  );
}

/** How many running jobs a branch's card names; Activity lists them all. */
const JOBS_SHOWN = 3;

/** The running jobs, for those who may see them. */
interface RunningJobs {
  /** The running jobs of the whole library. */
  jobs: JobInfo[];
  /** When they were read. */
  at: Date;
  /** Opens the Activity page. */
  onOpenActivity: () => void;
}

/**
 * What a branch works on now.
 *
 * @param props - The branch's running jobs; see {@link RunningJobs}.
 */
function BranchJobs({ jobs, at, onOpenActivity }: RunningJobs) {
  const names = usePluginNames();
  const more = jobs.length - JOBS_SHOWN;
  return (
    <div className="border-t border-ink/10 pt-3.5">
      <h3 className="text-[0.9375rem]/5 text-ink/70">Working on</h3>
      {jobs.length === 0 ? (
        <p className="text-ink">Nothing right now</p>
      ) : (
        <ul className="mt-1 space-y-2.5">
          {jobs.slice(0, JOBS_SHOWN).map((job) => {
            const share = jobProgress(job);
            return (
              <li key={job.id} className="min-w-0 [overflow-wrap:anywhere]">
                <p className="font-semibold text-ink">{jobTitle(job, names)}</p>
                {/* The line below says the same as the bar. */}
                {share === null ? null : (
                  <div className="my-1.5 h-1.5 overflow-hidden rounded-full bg-ink/10" aria-hidden>
                    <div className="h-full bg-teal" style={{ width: `${share * 100}%` }} />
                  </div>
                )}
                <p className="text-[0.9375rem]/5 text-ink/70">{jobNote(job, at, names)}</p>
              </li>
            );
          })}
        </ul>
      )}
      {more > 0 ? (
        <a
          href={pathForView("activity")}
          onClick={inAppClick(onOpenActivity)}
          className="mt-2 inline-flex min-h-10 items-center rounded-sm font-semibold text-ink underline underline-offset-2 hover:text-teal-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
        >
          {more} more in Activity
        </a>
      ) : null}
    </div>
  );
}

/**
 * One branch and how it does; it is changed in Settings, Branches.
 *
 * @param props - The branch, and the library's running jobs for those who
 *   may see them.
 */
function BranchStatus({ node, running }: { node: ConfigNodeView; running: RunningJobs | null }) {
  const headingId = useId();
  const branch: Branch = { id: node.node_id, node, books: null, editable: false };
  const kind = branchKind(branch);
  // The relationship is said here too: which server answers does not tell it.
  const relationship = node.this_node ? relationshipLabel(node.relationship) : null;
  const name = branchName(branch);
  const machine = branchFacts(branch);
  const owner = node.owner ? ownerName(node.owner) : null;
  // Already named by "Sam's branch", in the title or the line under it.
  const facts =
    owner === null || `${name} ${machine}`.includes(`${owner}'s branch`)
      ? machine
      : [`Looked after by ${owner}`, machine].filter(Boolean).join(". ");
  return (
    <li
      aria-labelledby={headingId}
      className="flex min-w-0 flex-col gap-3.5 rounded-xl bg-card px-3.5 py-4 shadow-sm ring-1 ring-ink/5 md:px-5"
    >
      <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-1">
        <div className="min-w-0 flex-1 basis-52">
          <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1">
            <h2
              id={headingId}
              className="font-display text-xl font-semibold text-ink [overflow-wrap:anywhere]"
            >
              {name}
            </h2>
            {kind ? <KindTag>{kind}</KindTag> : null}
            {relationship ? <KindTag>{relationship}</KindTag> : null}
          </div>
          <p className="text-ink/70">{facts}</p>
        </div>
        <LiveState
          live={node.live}
          heard={node.status?.heartbeat_at}
          resting={!node.runtime.schedulable}
        />
      </div>
      {node.status ? (
        <BranchMeters status={node.status} live={node.live} />
      ) : (
        <p className="text-ink/70">It has not reported how it does yet.</p>
      )}
      <div className="border-t border-ink/10 pt-3.5">
        <BranchDetails node={node} />
      </div>
      {running && node.live ? (
        <BranchJobs
          {...running}
          jobs={running.jobs.filter((job) => job.node_id === node.node_id)}
        />
      ) : null}
    </li>
  );
}

/**
 * Status: how the library does as a whole, and each branch the caller may
 * see. The operator sees every branch; an Administrator, an Owner or a
 * Member who looks after a branch sees their own.
 *
 * @param props - Sign-out callback, navigation, and `onOpenBranches`, which
 *   opens Settings, Branches, where a branch is changed.
 */
export function StatusPage({
  onLogout,
  nav,
  onOpenBranches,
}: {
  onLogout: () => void;
  nav: AppNavProps;
  onOpenBranches: () => void;
}) {
  const [status, setStatus] = useState<LibraryStatusResponse | null>(null);
  const [running, setRunning] = useState<RunningJobs | null>(null);
  const [error, setError] = useState<string | null>(null);
  const logout = useLatest(onLogout);

  // Who looks after a branch may see it here without seeing the library's jobs.
  const seesJobs = showActivityNav(nav.role);
  const names = useReadPluginNames(seesJobs);
  const openActivity = useLatest(() => nav.onNavigate("activity"));

  const refresh = useCallback(async () => {
    try {
      const [next, jobs] = await Promise.all([
        fetchLibraryStatus(),
        // The page is worth reading without them.
        seesJobs ? fetchJobs().catch(() => null) : null,
      ]);
      setStatus(next);
      setRunning(
        jobs && {
          jobs: jobs.filter((job) => job.status === "running"),
          at: new Date(),
          onOpenActivity: () => openActivity.current(),
        },
      );
      setError(null);
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        logout.current();
        return;
      }
      setError(err instanceof Error ? err.message : "The library's status could not be read");
    }
  }, [logout, openActivity, seesJobs]);

  useLoad(refresh);
  useLiveRefresh(["nodes", "jobs", "deliveries"], refresh, {
    pollMs: REFRESH_MS,
    openPollMs: OPEN_REFRESH_MS,
  });

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  const owned = status?.capabilities.scope === "owned";
  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>
      {/* Focusable, so the page scrolls from the keyboard when nothing in it takes focus. */}
      <div
        className="flex-1 overflow-y-auto px-3 py-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-teal/40 sm:px-5"
        tabIndex={0}
      >
        <main className={cn("space-y-6 text-base/5.5", pageWidthClass)}>
          <PageHeading
            title="Status"
            actions={
              <a
                href={pathForSettings({ page: "branches" })}
                onClick={inAppClick(onOpenBranches)}
                className="inline-flex min-h-10 items-center gap-1 rounded-sm font-semibold text-ink hover:text-teal-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
              >
                Branch settings
                <ChevronRight className="h-4.5 w-4.5" aria-hidden />
              </a>
            }
          >
            <p className="max-w-[70ch] text-ink/70">
              How the library does, from what each branch reports every few seconds.
              {owned && status.nodes.length > 0 ? " Below are the branches you look after." : ""}
            </p>
          </PageHeading>
          {error ? (
            <p role="alert" className="font-semibold text-brick-text">
              {error}
            </p>
          ) : null}
          {status == null ? (
            error ? null : (
              <p role="status" className="text-ink/70">
                Loading…
              </p>
            )
          ) : (
            <PluginNamesContext value={names}>
              <ul className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,9.5rem),1fr))] gap-x-6 gap-y-5">
                {libraryFigures(status.library).map((figure) => (
                  <Figure key={figure.label} {...figure} />
                ))}
              </ul>
              {status.nodes.length === 0 ? (
                <p className="text-ink/70">
                  {owned
                    ? "Only the branches you look after are shown here, and none is in your care. The operator sees them all."
                    : "No branch has reported yet."}
                </p>
              ) : (
                <ul
                  aria-label={owned ? "Your branches" : "Branches"}
                  className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,27rem),1fr))] items-start gap-5"
                >
                  {status.nodes.map((node) => (
                    <BranchStatus key={node.node_id} node={node} running={running} />
                  ))}
                </ul>
              )}
              {status.nodes.some((node) => node.status) ? <MetersNote /> : null}
            </PluginNamesContext>
          )}
        </main>
      </div>
    </div>
  );
}
