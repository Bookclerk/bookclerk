import { useEffect, useState, type FormEvent } from "react";
import { Actions, Field, Fields, PageMessages, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { getRecoveryPolicy, isApiError, putRecoveryPolicy } from "@/lib/api";

/** Longest wait an Owner may set, in days (the server's limit). */
const MAX_DELAY_DAYS = 90;

/**
 * A wait as the row shows it.
 *
 * @param days - The days; 0 needs an approval.
 */
function waitLabel(days: number): string {
  return days === 0 ? "after an approval" : days === 1 ? "1 day" : `${days} days`;
}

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
 * Settings, Signing in: the library's delayed self-recovery waits, which an Owner or the
 * operator sets: how many days a recovery without a second factor waits
 * before it completes on its own, 0 to turn it off.
 */
export function LostSecondFactorRow() {
  const [member, setMember] = useState("");
  const [administrator, setAdministrator] = useState("");
  // The waits as saved; none until they are read.
  const [stored, setStored] = useState<{ member: number; administrator: number } | null>(null);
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
        setStored({
          member: policy.member_delay_days,
          administrator: policy.administrator_delay_days,
        });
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
      setStored({ member: saved.member_delay_days, administrator: saved.administrator_delay_days });
      setNotice("Saved.");
    } catch (err) {
      setError(messageOf(err, "The recovery policy could not be saved."));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Row
      label="Lost second factor"
      id="lost-second-factor"
      value={
        stored
          ? stored.member === stored.administrator
            ? waitLabel(stored.member)
            : `${waitLabel(stored.member)}, ${waitLabel(stored.administrator)} for administrators`
          : undefined
      }
    >
      <p className="max-w-[75ch] text-ink/70">
        Someone who lost their second factor and recovery codes can ask to come back from a reset
        link. It happens after this many days unless they cancel it or sign in, or sooner when an
        administrator approves it. 0 always needs an approval.
      </p>
      <PageMessages error={error} notice={notice} />
      <form className="flex flex-col gap-3.5" onSubmit={(e) => void onSave(e)}>
        <Fields>
          <Field
            label="Members, days"
            type="number"
            inputMode="numeric"
            min={0}
            max={MAX_DELAY_DAYS}
            value={member}
            onChange={(e) => setMember(e.target.value)}
            disabled={!stored || saving}
          />
          <Field
            label="Administrators and Owners, days"
            type="number"
            inputMode="numeric"
            min={0}
            max={MAX_DELAY_DAYS}
            value={administrator}
            onChange={(e) => setAdministrator(e.target.value)}
            disabled={!stored || saving}
          />
        </Fields>
        <Actions>
          <Button
            type="submit"
            variant="secondary"
            disabled={!stored || saving || memberDays === null || administratorDays === null}
          >
            Save
          </Button>
        </Actions>
      </form>
    </Row>
  );
}
