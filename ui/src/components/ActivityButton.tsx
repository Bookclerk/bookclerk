import { useMemo, useState } from "react";
import { Activity } from "lucide-react";
import { fetchStatus, type AppView, type StatusResponse } from "@/lib/api";
import { useLoad } from "@/lib/hooks";
import { coalesced } from "@/lib/latestRead";
import { inAppClick } from "@/lib/links";
import { useLiveRefresh } from "@/lib/live";
import { pathForView } from "@/lib/routes";
import { cn } from "@/lib/utils";

/** How often the counts are read again while the live socket is down. */
const POLL_MS = 60_000;

/** And while it is up, so a read that failed once is made up for. */
const OPEN_POLL_MS = 300_000;

/**
 * The top bar's link to Activity. A dot says that books are on their way or
 * a store is being checked, and turns red when something stopped and needs a person.
 *
 * @param props - The page showing and the navigate callback.
 */
export function ActivityButton({
  view,
  onNavigate,
}: {
  view: AppView;
  onNavigate: (view: AppView) => void;
}) {
  const [status, setStatus] = useState<StatusResponse | null>(null);
  const read = useMemo(
    () =>
      coalesced(async () => {
        try {
          setStatus(await fetchStatus());
        } catch {
          /* the next read tries again; the link works without counts */
        }
      }),
    [],
  );
  useLoad(read);
  useLiveRefresh(["jobs", "deliveries", "library"], read, {
    pollMs: POLL_MS,
    openPollMs: OPEN_POLL_MS,
  });

  const active = status?.in_progress ?? 0;
  const scans = status?.active_scans ?? 0;
  const failedJobs = status?.failed_jobs ?? 0;
  const failedBooks = status?.error ?? 0;
  const stopped = status?.events?.dead_letter ?? 0;
  const alarm = failedJobs + failedBooks + stopped > 0;
  const label = [
    active > 0 ? `${active} in progress` : null,
    scans > 0 ? `${scans} ${scans === 1 ? "scan" : "scans"} under way` : null,
    failedJobs > 0 ? `${failedJobs} to try again` : null,
    failedBooks > 0 ? `${failedBooks} did not download` : null,
    stopped > 0 ? `${stopped} ${stopped === 1 ? "delivery" : "deliveries"} stopped` : null,
  ].filter(Boolean);
  const name = label.length > 0 ? `Activity: ${label.join(", ")}` : "Activity";
  return (
    <a
      href={pathForView("activity")}
      onClick={inAppClick(() => onNavigate("activity"))}
      aria-label={name}
      title={name}
      aria-current={view === "activity" ? "page" : undefined}
      className={cn(
        "relative inline-flex h-9 w-9 items-center justify-center rounded-md text-ink/70 transition-colors hover:bg-ink/5 hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal",
        view === "activity" && "bg-ink/5 text-ink",
      )}
    >
      <Activity className="h-5 w-5" aria-hidden />
      {label.length > 0 ? (
        <span
          aria-hidden
          className={cn(
            "absolute right-1.5 top-1.5 h-2 w-2 rounded-full ring-2 ring-bar",
            alarm ? "bg-brick" : "bg-teal",
          )}
        />
      ) : null}
    </a>
  );
}
