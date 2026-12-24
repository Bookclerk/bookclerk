import { useMemo } from "react";
import { Cable, IdCard, Monitor, Smartphone, Tablet } from "lucide-react";
import { Group } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { type ListedSession } from "@/lib/api";

/** The icon for a session's device kind (desktop when unknown). */
function SessionDeviceIcon({
  deviceType,
  className,
}: {
  /** The session's reported device type, if any. */
  deviceType: string | null | undefined;
  /** Size and color classes for the icon. */
  className: string;
}) {
  switch ((deviceType ?? "").toLowerCase()) {
    case "mobile":
      return <Smartphone className={className} aria-hidden />;
    case "tablet":
      return <Tablet className={className} aria-hidden />;
    case "api":
      return <Cable className={className} aria-hidden />;
    case "clerk":
      return <IdCard className={className} aria-hidden />;
    default:
      return <Monitor className={className} aria-hidden />;
  }
}

function sessionLabel(row: ListedSession): string {
  const label = row.client_label?.trim();
  if (label) return label;
  if ((row.device_type ?? "").toLowerCase() === "api" || row.kind === "operator") {
    return "API";
  }
  return "Unknown";
}

function formatSessionWhen(iso: string | null | undefined): string {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

/** What else a session is, beyond a browser: a card, an app, a link, or raised rights. */
function sessionNotes(row: ListedSession): string[] {
  const notes: string[] = [];
  if (row.channel === "clerk") notes.push("Library card");
  if (row.channel === "player") notes.push("Player app");
  if (row.channel === "person_sync") notes.push("Linked account");
  if (row.elevated) notes.push("Operator access");
  if (row.impersonating_user_id) notes.push(`Acting as patron #${row.impersonating_user_id}`);
  return notes;
}

/**
 * When a session was last used, started and runs out.
 *
 * @param row - The session.
 */
function sessionTimes(row: ListedSession): string {
  const parts = [`signed in ${formatSessionWhen(row.created_at)}`];
  if (row.is_current) parts.unshift("Active now");
  else if (row.last_used_at) parts.unshift(`Active ${formatSessionWhen(row.last_used_at)}`);
  parts.push(`ends ${formatSessionWhen(row.expires_at)}`);
  const line = parts.join(", ");
  return line.charAt(0).toUpperCase() + line.slice(1);
}

/**
 * Everywhere the person is signed in: this device first, then the others,
 * each with Sign out, and one button for all the others.
 *
 * @param props - The sessions as last read, and what each button does.
 */
export function SignedInGroup({
  sessions,
  busy,
  error,
  onRevoke,
  onRevokeOthers,
}: {
  sessions: ListedSession[];
  busy: boolean;
  error: string | null;
  onRevoke: (id: number) => void;
  onRevokeOthers: () => void;
}) {
  const rows = useMemo(
    () =>
      [...sessions].sort((a, b) => Number(b.is_current ?? false) - Number(a.is_current ?? false)),
    [sessions],
  );
  const others = rows.filter((row) => !row.is_current);

  return (
    <Group
      title="Signed in"
      sub="Sign out anything you do not recognize."
      actions={
        others.length > 0 ? (
          <Button type="button" variant="ghost" disabled={busy} onClick={onRevokeOthers}>
            Sign out everywhere else
          </Button>
        ) : undefined
      }
    >
      {error ? (
        <p className="py-3 font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {rows.length === 0 ? <p className="py-4 text-ink/70">No sessions to show.</p> : null}
      {rows.map((row) => (
        <div
          key={`${row.kind}-${row.id}`}
          className="flex min-h-14 items-center gap-3.5 py-2.5 text-base/5.5"
        >
          <SessionDeviceIcon
            deviceType={row.device_type}
            className="h-5 w-5 shrink-0 text-ink/70"
          />
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="font-semibold text-ink">{sessionLabel(row)}</span>
            <span className="text-ink/70">
              {[...sessionNotes(row), sessionTimes(row)].join(". ")}
            </span>
          </span>
          {row.is_current ? (
            <span className="shrink-0 text-ink/70">This device</span>
          ) : (
            <Button
              type="button"
              variant="ghost"
              className="shrink-0"
              disabled={busy}
              aria-label={`Sign out ${sessionLabel(row)}`}
              onClick={() => onRevoke(row.id)}
            >
              Sign out
            </Button>
          )}
        </div>
      ))}
    </Group>
  );
}
