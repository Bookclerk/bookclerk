import { useState } from "react";
import { Note } from "@/components/settings/rows";
import type { Recoveries } from "@/components/settings/usePendingRecoveries";
import { Button } from "@/components/ui/button";
import { approveRecovery, isApiError, refuseRecovery, type PendingRecovery } from "@/lib/api";
import { formatWhen, roleName } from "@/lib/patrons";

/**
 * An error's message for the page.
 *
 * @param err - What was thrown.
 * @param fallback - The message when it has none.
 * @returns The message to show.
 */
function messageOf(err: unknown, fallback: string): string {
  return isApiError(err) ? err.message : err instanceof Error ? err.message : fallback;
}

/**
 * The patrons asking to come back without a second factor, with Approve and
 * Refuse for the ones the session may answer. Shows nothing while none waits.
 *
 * @param props - The list from `usePendingRecoveries`, and what to do after
 *   one is approved or refused.
 */
export function PendingRecoveries({
  recoveries,
  onChanged,
}: {
  recoveries: Recoveries;
  onChanged?: () => void | Promise<void>;
}) {
  const [busyId, setBusyId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function act(recovery: PendingRecovery, approve: boolean) {
    setBusyId(recovery.user_id);
    setError(null);
    try {
      if (approve) {
        await approveRecovery(recovery.user_id, recovery.started_at);
      } else {
        await refuseRecovery(recovery.user_id, recovery.started_at);
      }
      recoveries.reload();
      await onChanged?.();
    } catch (err) {
      setError(messageOf(err, "The recovery could not be changed."));
      recoveries.reload();
    } finally {
      setBusyId(null);
    }
  }

  if (recoveries.pending.length === 0) return null;

  return (
    <section className="space-y-2.5" aria-label="Waiting to come back in">
      {error ? (
        <p className="font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {recoveries.pending.map((recovery) => (
        <Note
          key={recovery.user_id}
          tone="warn"
          actions={
            recovery.actionable ? (
              <>
                <Button
                  type="button"
                  variant="ghost"
                  disabled={busyId !== null}
                  onClick={() => void act(recovery, false)}
                >
                  Refuse
                </Button>
                <Button
                  type="button"
                  disabled={busyId !== null}
                  onClick={() => void act(recovery, true)}
                >
                  Approve
                </Button>
              </>
            ) : undefined
          }
        >
          <p>
            <strong>
              {recovery.display_name || recovery.email} wants back in without a second factor.
            </strong>{" "}
            {roleName(recovery.role)}, {recovery.email}. Started {formatWhen(recovery.started_at)}
            {recovery.completes_at
              ? `, lets them in ${formatWhen(recovery.completes_at)}`
              : ", waits for an approval"}
            . Approving sets the password they chose and removes their authenticator app and
            passkeys.{" "}
            {recovery.actionable
              ? "Approve only when you have checked it is them."
              : "An Owner decides this one."}
          </p>
        </Note>
      ))}
    </section>
  );
}
