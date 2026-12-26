import { useCallback, useState, type ReactNode } from "react";
import { Badge } from "@/components/ui/badge";
import { Actions, Group, PageMessages, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import {
  fetchAccountMailLog,
  fetchDeliveries,
  isApiError,
  listNotifiers,
  type AccountMailStatus,
  type NotifierOption,
  type PluginSettingsGroup,
} from "@/lib/api";
import {
  accountMailName,
  outcomeWords,
  recipientWords,
  type DeliveryRecipientView,
  type OutcomeWords,
} from "@/lib/deliveries";
import { useLoad } from "@/lib/hooks";
import { cn } from "@/lib/utils";

/** The chip colours of each tone. */
const toneClasses: Record<OutcomeWords["tone"], string> = {
  good: "bg-teal/15 text-ink",
  plain: "bg-ink/5 text-ink/70",
  bad: "bg-brick/10 text-brick-text",
};

/** One message as the list shows it. */
export interface DeliveryLogEntry {
  /** Identifies the message. */
  id: string;
  /** What it was. */
  title: string;
  /** Who it was for, when one person. */
  to: string | null;
  /** When it was made (RFC 3339). */
  at: string;
  /** How it fared. */
  outcome: OutcomeWords;
  /** Each recipient, for a message to several. */
  recipients: DeliveryRecipientView[];
}

/** What {@link DeliveryLogView} shows. */
export interface DeliveryLogViewProps {
  /** The messages, newest first; `null` while the first page is read. */
  entries: DeliveryLogEntry[] | null;
  /** Whether the service says later what became of a message. */
  reports: boolean;
  /** Why the last read failed. */
  error: string | null;
  /** Whether a read is on its way. */
  busy: boolean;
  /** Reads the next page; left out on the last one. */
  onMore?: () => void;
}

/**
 * A list of sent messages with what is known of each.
 *
 * @param props - See {@link DeliveryLogViewProps}.
 */
export function DeliveryLogView({ entries, reports, error, busy, onMore }: DeliveryLogViewProps) {
  return (
    <>
      <p className="max-w-[70ch] text-ink/70">
        {reports
          ? "Handed over means the service took the message. What it reports later replaces that."
          : "Handed over means the service took the message. It does not report whether a message arrives, so Bookclerk cannot show that."}
      </p>
      <PageMessages error={error} />
      {entries === null ? (
        error ? null : (
          <p className="text-ink/70" role="status">
            Loading…
          </p>
        )
      ) : entries.length === 0 ? (
        <p className="text-ink/70">Nothing was sent in the last 30 days.</p>
      ) : (
        <ul className="grid gap-3">
          {entries.map((entry) => (
            <li key={entry.id}>
              <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
                <Badge
                  className={cn("normal-case tracking-normal", toneClasses[entry.outcome.tone])}
                >
                  {entry.outcome.label}
                </Badge>
                <span className="font-medium text-ink [overflow-wrap:anywhere]">
                  {entry.title}
                  {entry.to ? `, to ${entry.to}` : ""}
                </span>
                <time className="text-sm text-ink/70" dateTime={entry.at}>
                  {new Date(entry.at).toLocaleString()}
                </time>
              </div>
              {entry.outcome.detail ? (
                <p className="text-ink/70 [overflow-wrap:anywhere]">{entry.outcome.detail}</p>
              ) : null}
              {entry.recipients.length > 0 ? (
                <ul className="text-ink/70">
                  {entry.recipients.map((recipient, at) => {
                    const words = recipientWords(recipient);
                    return (
                      <li key={`${at}-${recipient.label}`} className="[overflow-wrap:anywhere]">
                        {recipient.label}: {words.label}
                        {words.detail ? `. ${words.detail}` : ""}
                      </li>
                    );
                  })}
                </ul>
              ) : null}
            </li>
          ))}
        </ul>
      )}
      {onMore ? (
        <Actions>
          <Button type="button" variant="secondary" disabled={busy} onClick={onMore}>
            Show older
          </Button>
        </Actions>
      ) : null}
    </>
  );
}

/** One page of a log. */
interface LogPage {
  /** The page's messages. */
  entries: DeliveryLogEntry[];
  /** Where the next page starts; `null` on the last. */
  next: string | null;
}

/**
 * Reads a log page by page and shows it.
 *
 * @param props - `read` fetches one page and must keep its identity between
 *   renders; `reports` is as in {@link DeliveryLogViewProps}.
 */
function PagedLog({
  read,
  reports,
  onSessionExpired,
}: {
  read: (cursor: string | null) => Promise<LogPage>;
  reports: boolean;
  onSessionExpired?: () => void;
}): ReactNode {
  const [entries, setEntries] = useState<DeliveryLogEntry[] | null>(null);
  const [next, setNext] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const readFrom = useCallback(
    async (cursor: string | null) => {
      try {
        const page = await read(cursor);
        setEntries((shown) =>
          cursor === null ? page.entries : [...(shown ?? []), ...page.entries],
        );
        setNext(page.next);
        setError(null);
      } catch (err) {
        if (isApiError(err) && err.status === 401 && onSessionExpired) {
          onSessionExpired();
          return;
        }
        setError(isApiError(err) ? err.message : "Could not read the messages");
      }
    },
    [read, onSessionExpired],
  );
  const first = useCallback(() => readFrom(null), [readFrom]);
  useLoad(first);

  async function more() {
    setBusy(true);
    await readFrom(next);
    setBusy(false);
  }

  return (
    <DeliveryLogView
      entries={entries}
      reports={reports}
      error={error}
      busy={busy}
      onMore={next === null ? undefined : () => void more()}
    />
  );
}

/**
 * The messages one notifier sent, for its plugin page.
 *
 * @param props - The notifier, and what a 401 does.
 */
export function NotifierDeliveryLog({
  notifier,
  onSessionExpired,
}: {
  notifier: NotifierOption;
  onSessionExpired: () => void;
}) {
  const instance = notifier.plugin_instance_id;
  const read = useCallback(
    async (cursor: string | null): Promise<LogPage> => {
      const page = await fetchDeliveries(instance, cursor);
      return {
        entries: page.deliveries.map((delivery) => ({
          id: delivery.id,
          title: delivery.title,
          to: null,
          at: delivery.created_at,
          outcome: outcomeWords(delivery),
          recipients: delivery.recipients,
        })),
        next: page.next_cursor,
      };
    },
    [instance],
  );
  return (
    <PagedLog
      read={read}
      reports={notifier.delivery_reports.length > 0}
      onSessionExpired={onSessionExpired}
    />
  );
}

/**
 * Sent messages on a notifier's plugin page. Renders nothing for a plugin
 * that is not one, or that cannot send now.
 *
 * @param props - The plugin instance, and what a 401 does.
 */
export function NotifierMessagesGroup({
  plugin,
  onSessionExpired,
}: {
  plugin: PluginSettingsGroup;
  onSessionExpired: () => void;
}) {
  const instance = plugin.entrypoints?.includes("notifier") ? plugin.plugin_instance_id : null;
  const [notifier, setNotifier] = useState<NotifierOption | null>(null);
  const load = useCallback(async () => {
    if (!instance) return;
    try {
      const all = await listNotifiers();
      setNotifier(all.find((n) => n.plugin_instance_id === instance) ?? null);
    } catch {
      // The page's own reads report a server that cannot be reached.
    }
  }, [instance]);
  useLoad(load);
  if (!notifier) return null;
  return (
    <Group title="Messages">
      <Row label="Sent messages" sub="Notifications only; mail to patrons is under Signing in">
        <NotifierDeliveryLog notifier={notifier} onSessionExpired={onSessionExpired} />
      </Row>
    </Group>
  );
}

/** One page of the account-mail log, as list entries. */
async function readAccountMail(cursor: string | null): Promise<LogPage> {
  const page = await fetchAccountMailLog(cursor);
  return {
    entries: page.messages.map((mail) => ({
      id: mail.mail_id,
      title: accountMailName(mail.kind),
      to: mail.user_name,
      at: mail.created_at,
      outcome: outcomeWords(mail),
      recipients: [],
    })),
    next: page.next_cursor,
  };
}

/**
 * The account mail that went out, for Mail to patrons.
 *
 * @param props - Account mail's settings and the notifiers it can use.
 */
export function AccountMailLog({
  status,
  notifiers,
}: {
  status: AccountMailStatus;
  notifiers: NotifierOption[];
}) {
  const chosen = notifiers.find((n) => n.plugin_instance_id === status.plugin_instance_id);
  return <PagedLog read={readAccountMail} reports={(chosen?.delivery_reports.length ?? 0) > 0} />;
}
