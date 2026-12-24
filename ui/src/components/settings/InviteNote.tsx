import { CopyBox, Note } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import type { PatronTicket } from "@/lib/patrons";

/**
 * A link just made for a patron, to copy and send, with a button to mail a
 * new one instead when that is possible.
 *
 * @param props - The link, and for a patron with an address `mailTo` and
 *   what the button does.
 */
export function InviteNote({
  ticket,
  mailTo,
  busy = false,
  onEmail,
}: {
  ticket: PatronTicket;
  mailTo?: string;
  busy?: boolean;
  onEmail?: () => void;
}) {
  return (
    <Note
      tone="good"
      actions={
        mailTo && onEmail ? (
          <Button type="button" variant="secondary" disabled={busy} onClick={onEmail}>
            Email a new one
          </Button>
        ) : undefined
      }
    >
      <CopyBox label={ticket.label} value={ticket.inviteUrl?.trim() || ticket.ticket} />
      <p className="pt-1.5 text-ink/70">
        Copy this link and send it yourself. It works once.
        {mailTo ? ` Or email a new one to ${mailTo}.` : ""}
      </p>
    </Note>
  );
}
