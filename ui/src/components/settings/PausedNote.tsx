import { Note } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import type { Destination } from "@/lib/notificationSettings";

/**
 * Why a channel or an address gets nothing at the moment, and the button
 * that sends to it again. Nothing while it is active.
 *
 * @param props - The destination, whether a change is on its way, and what
 *   the button does.
 */
export function PausedNote({
  destination,
  busy,
  onResume,
}: {
  destination: Destination;
  busy: boolean;
  onResume: () => void;
}) {
  if (destination.paused_at === null) return null;
  const reason = destination.paused_reason?.trim();
  return (
    <Note
      tone="warn"
      actions={
        <Button type="button" variant="secondary" disabled={busy} onClick={onResume}>
          Send to it again
        </Button>
      }
    >
      Paused after several failures in a row.
      {reason ? ` The last one: ${reason}${/[.!?]$/.test(reason) ? "" : "."}` : null}
    </Note>
  );
}
