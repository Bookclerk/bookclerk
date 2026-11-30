import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  approveRecovery,
  getRecoveryPolicy,
  isApiError,
  listRecoveries,
  putRecoveryPolicy,
  refuseRecovery,
  type PendingRecovery,
} from "@/lib/api";
import { useLiveRefresh } from "@/lib/live";

/** How often the pending list is read again while it is open, in ms. */
const RECOVERY_POLL_MS = 30_000;

/** Longest wait an Owner may set, in days (the server's limit). */
const MAX_DELAY_DAYS = 90;

/**
 * A time as the cards show it.
 *
 * @param iso - RFC 3339 time.
 * @returns The date and time in the browser's locale.
 */
function whenText(iso: string): string {
  const at = new Date(iso);
  return Number.isNaN(at.getTime())
    ? iso
    : at.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/**
 * An error's message for the cards.
 *
 * @param err - What was thrown.
 * @param fallback - The message when it has none.
 * @returns The message to show.
 */
function messageOf(err: unknown, fallback: string): string {
  return isApiError(err) ? err.message : err instanceof Error ? err.message : fallback;
}

/**
 * Pending recoveries without a second factor, with Approve and Refuse for
 * the ones the caller may act on. Shows nothing while none is pending.
 *
 * @param props.onChanged - Called after a recovery is approved or refused.
 */
export function PendingRecoveriesCard({ onChanged }: { onChanged?: () => void | Promise<void> }) {
  const [recoveries, setRecoveries] = useState<PendingRecovery[]>([]);
  const [busyId, setBusyId] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Counts the reads started, so an older read that answers last cannot
  // bring back a recovery a newer read no longer lists.
  const latestRead = useRef(0);

  const reload = useCallback(() => {
    const read = ++latestRead.current;
    void listRecoveries()
      .then((list) => {
        if (read === latestRead.current) setRecoveries(list);
      })
      .catch(() => {
        /* Keep the last list; the card stays hidden while none loaded. */
      });
  }, []);

  useEffect(() => {
    reload();
  }, [reload]);
  // A recovery starts from a reset link, which sends no live event, so the
  // list is read again on a timer too; a failed first read retries there.
  useLiveRefresh(["users"], reload, {
    pollMs: RECOVERY_POLL_MS,
    openPollMs: RECOVERY_POLL_MS,
  });

  async function act(recovery: PendingRecovery, approve: boolean) {
    setBusyId(recovery.user_id);
    setError(null);
    try {
      if (approve) {
        await approveRecovery(recovery.user_id, recovery.started_at);
      } else {
        await refuseRecovery(recovery.user_id, recovery.started_at);
      }
      reload();
      await onChanged?.();
    } catch (err) {
      setError(messageOf(err, "The recovery could not be changed."));
      reload();
    } finally {
      setBusyId(null);
    }
  }

  if (recoveries.length === 0) return null;

  return (
    <section
      className="space-y-3 rounded-md border border-brick/35 bg-brick/10 px-3 py-3"
      aria-labelledby="pending-recoveries-heading"
    >
      <div className="space-y-1">
        <h3 id="pending-recoveries-heading" className="text-sm font-semibold text-ink">
          Pending recoveries
        </h3>
        <p className="text-sm text-ink/70">
          These patrons lost their second factor and recovery codes and started a recovery from a
          reset link. Approving it sets the password they chose and removes their authenticator app
          and passkeys. Approve only when you have confirmed it is them.
        </p>
      </div>
      {error ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      <ul className="divide-y divide-ink/10">
        {recoveries.map((recovery) => (
          <li
            key={recovery.user_id}
            className="flex flex-wrap items-center justify-between gap-2 py-2"
          >
            <div className="min-w-0 text-sm">
              <p className="font-medium text-ink">
                {recovery.display_name || recovery.email}{" "}
                <span className="font-normal text-ink/70">({recovery.role})</span>
              </p>
              <p className="text-ink/70">
                {recovery.email} · started {whenText(recovery.started_at)} ·{" "}
                {recovery.completes_at
                  ? `completes ${whenText(recovery.completes_at)}`
                  : "waits for an approval"}
              </p>
            </div>
            {recovery.actionable ? (
              <div className="flex shrink-0 gap-2">
                <Button
                  type="button"
                  variant="secondary"
                  className="h-8"
                  disabled={busyId !== null}
                  onClick={() => void act(recovery, false)}
                >
                  Refuse
                </Button>
                <Button
                  type="button"
                  className="h-8"
                  disabled={busyId !== null}
                  onClick={() => void act(recovery, true)}
                >
                  Approve
                </Button>
              </div>
            ) : (
              <p className="text-xs text-ink/70">An Owner decides this one.</p>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

/**
 * The library's delayed self-recovery waits, which an Owner or the
 * operator sets: how many days a recovery without a second factor waits
 * before it completes on its own, 0 to turn it off.
 */
export function RecoveryPolicyCard() {
  const [member, setMember] = useState("");
  const [administrator, setAdministrator] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void getRecoveryPolicy()
      .then((policy) => {
        if (cancelled) return;
        setMember(String(policy.member_delay_days));
        setAdministrator(String(policy.administrator_delay_days));
        setLoaded(true);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(messageOf(err, "The recovery policy could not be read."));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const parse = (value: string): number | null => {
    const n = Number(value);
    return value.trim() !== "" && Number.isInteger(n) && n >= 0 && n <= MAX_DELAY_DAYS ? n : null;
  };
  const memberDays = parse(member);
  const administratorDays = parse(administrator);

  async function onSave(event: FormEvent) {
    event.preventDefault();
    if (memberDays === null || administratorDays === null) return;
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const saved = await putRecoveryPolicy({
        member_delay_days: memberDays,
        administrator_delay_days: administratorDays,
      });
      setMember(String(saved.member_delay_days));
      setAdministrator(String(saved.administrator_delay_days));
      setNotice("Recovery waits saved.");
    } catch (err) {
      setError(messageOf(err, "The recovery policy could not be saved."));
    } finally {
      setSaving(false);
    }
  }

  return (
    <form
      className="space-y-3 rounded-md border border-ink/10 bg-card px-3 py-3"
      onSubmit={(e) => void onSave(e)}
      aria-labelledby="recovery-policy-heading"
    >
      <div className="space-y-1">
        <h3 id="recovery-policy-heading" className="text-sm font-semibold text-ink">
          Recovery without a second factor
        </h3>
        <p className="text-sm text-ink/70">
          A patron who lost their second factor and recovery codes can start a recovery from a reset
          link. It completes after this many days unless they cancel it or sign in, or sooner when
          an administrator approves it. Set 0 to require an approval.
        </p>
      </div>
      {error ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {notice ? (
        <p className="text-sm text-teal-text" role="status">
          {notice}
        </p>
      ) : null}
      <div className="grid gap-3 sm:grid-cols-[1fr_1fr_auto] sm:items-end">
        <div>
          <label className="block text-sm font-semibold" htmlFor="recovery-member-days">
            Members (days)
          </label>
          <Input
            id="recovery-member-days"
            type="number"
            inputMode="numeric"
            min={0}
            max={MAX_DELAY_DAYS}
            value={member}
            onChange={(e) => setMember(e.target.value)}
            className="mt-1.5"
            disabled={!loaded || saving}
          />
        </div>
        <div>
          <label className="block text-sm font-semibold" htmlFor="recovery-admin-days">
            Administrators and Owners (days)
          </label>
          <Input
            id="recovery-admin-days"
            type="number"
            inputMode="numeric"
            min={0}
            max={MAX_DELAY_DAYS}
            value={administrator}
            onChange={(e) => setAdministrator(e.target.value)}
            className="mt-1.5"
            disabled={!loaded || saving}
          />
        </div>
        <Button
          type="submit"
          disabled={!loaded || saving || memberDays === null || administratorDays === null}
        >
          {saving ? "Saving…" : "Save"}
        </Button>
      </div>
    </form>
  );
}
