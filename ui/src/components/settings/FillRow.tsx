import { useCallback, useState } from "react";
import { PageMessages, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { isApiError, isDropFolder } from "@/lib/api";
import { askForFill } from "@/lib/fill";
import { useLatest, useLoad } from "@/lib/hooks";
import { inAppClick } from "@/lib/links";
import { pathForView } from "@/lib/routes";

/**
 * On a storage plugin's page, the way to give a destination the books that
 * were stored before it was turned on. It fills every destination that
 * lacks some, and starts only from here or from Activity. Nothing shows for
 * a drop folder, which no book is written to.
 *
 * @param props - `instanceId` is the storage plugin's instance; `running`
 *   is whether it runs, since a fill passes over one that does not;
 *   `onOpenActivity` opens Activity, which shows the copying;
 *   `onSessionExpired` is called on a 401.
 */
export function FillRow({
  instanceId,
  running,
  disabled,
  onOpenActivity,
  onSessionExpired,
}: {
  instanceId: string;
  running: boolean;
  disabled: boolean;
  onOpenActivity: () => void;
  onSessionExpired: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [destination, setDestination] = useState(false);
  const expired = useLatest(onSessionExpired);
  useLoad(
    useCallback(async () => {
      try {
        setDestination(!(await isDropFolder(instanceId)));
      } catch (err) {
        if (isApiError(err) && err.status === 401) expired.current();
        // Otherwise the row stays away; Activity has the same button.
      }
    }, [instanceId, expired]),
  );

  async function onFill() {
    setBusy(true);
    setNotice(null);
    setError(null);
    try {
      setNotice(await askForFill());
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        expired.current();
        return;
      }
      setError(err instanceof Error && err.message ? err.message : "The copying did not start.");
    } finally {
      setBusy(false);
    }
  }

  if (!destination) return null;
  return (
    <div>
      <Row
        label="Books stored before this was on"
        sub={
          running
            ? "Copies them to every destination that lacks them, without downloading them again"
            : "They can be copied here once it runs"
        }
        action={
          <Button
            type="button"
            variant="secondary"
            disabled={disabled || busy || !running}
            onClick={() => void onFill()}
          >
            Copy them
          </Button>
        }
      />
      {notice || error ? (
        <div className="flex flex-wrap items-center gap-x-4 pb-3.5">
          <PageMessages error={error} notice={notice} />
          {notice ? (
            <a
              href={pathForView("activity")}
              onClick={inAppClick(onOpenActivity)}
              className="inline-flex min-h-10 items-center rounded-sm font-semibold text-ink underline underline-offset-2 hover:text-teal-text focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
            >
              See it in Activity
            </a>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
