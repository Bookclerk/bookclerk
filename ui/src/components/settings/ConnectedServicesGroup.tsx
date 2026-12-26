import { useCallback, useEffect, useRef, useState } from "react";
import { LinkCodeRow } from "@/components/settings/LinkCodeRow";
import { Actions, Group, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import {
  changeLine,
  fetchConnectedServices,
  makeLinkCode,
  newlyLinked,
  nowKnown,
  removeConnectedAccount,
  type ConnectedAccount,
  type ConnectedServices,
  type LinkCodeOffer,
} from "@/lib/connectedServices";
import { joinErrorMessage } from "@/lib/join";

/** How many changes show before "Show all". */
const FEW_CHANGES = 5;

/**
 * A date as the lists show it.
 *
 * @param iso - An RFC 3339 time.
 * @returns The local date.
 */
function when(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime())
    ? iso
    : date.toLocaleDateString(undefined, { dateStyle: "medium" });
}

/**
 * The line that links an account for one plugin by a code.
 *
 * @param props - `watch` looks whether that plugin linked an account.
 */
function PatronCodeRow({
  offer,
  watch,
}: {
  offer: LinkCodeOffer;
  watch: (pluginKey: string) => Promise<boolean>;
}) {
  const onWatch = useCallback(() => watch(offer.plugin_key), [watch, offer.plugin_key]);
  return (
    <LinkCodeRow offer={offer} label={`Link ${offer.name}`} make={makeLinkCode} onWatch={onWatch} />
  );
}

/**
 * Devices and apps: the outside accounts linked to the patron for a plugin,
 * each removable, the plugins that take a code to link one, and what plugins
 * lately changed for them. Hidden when there is nothing to show.
 */
export function ConnectedServicesGroup() {
  const [services, setServices] = useState<ConnectedServices>({
    offers: [],
    accounts: [],
    changes: [],
  });
  // The accounts as last read, to tell which one a code linked.
  const known = useRef<ConnectedAccount[]>([]);
  const [busy, setBusy] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    fetchConnectedServices()
      .then((body) => {
        if (cancelled) return;
        known.current = body.accounts;
        setServices(body);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(joinErrorMessage(err, "Could not read your connected services."));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const watch = useCallback(async (pluginKey: string) => {
    const body = await fetchConnectedServices();
    const linked = newlyLinked(known.current, body.accounts, pluginKey);
    known.current = nowKnown(known.current, body.accounts, pluginKey);
    setServices(body);
    if (linked) setNotice(`${linked.label} is linked to you.`);
    return linked !== undefined;
  }, []);

  async function remove(account: ConnectedAccount) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await removeConnectedAccount(account);
      setServices((now) => ({
        ...now,
        accounts: now.accounts.filter(
          (other) =>
            other.plugin_key !== account.plugin_key || other.external_id !== account.external_id,
        ),
      }));
      setNotice(`${account.label} is no longer linked to you.`);
    } catch (err) {
      setError(joinErrorMessage(err, "Could not remove the link."));
    } finally {
      setBusy(false);
    }
  }

  const { offers, accounts, changes } = services;
  if (!offers.length && !accounts.length && !changes.length && !error && !notice) return null;
  const shown = showAll ? changes : changes.slice(0, FEW_CHANGES);

  return (
    <Group
      title="Connected services"
      sub="Accounts elsewhere that a plugin knows as you, and what plugins changed for you. An Administrator decides what each plugin may read and change."
    >
      {notice ? (
        <p className="py-3 font-semibold text-teal-text" role="status">
          {notice}
        </p>
      ) : null}
      {error ? (
        <p className="py-3 font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {accounts.map((account) => (
        <Row
          key={`${account.plugin_key} ${account.external_id}`}
          label={account.label}
          sub={`${account.plugin_name}, linked ${when(account.linked_at)}`}
          action={
            <Button
              type="button"
              variant="ghost"
              disabled={busy}
              aria-label={`Remove ${account.label}`}
              onClick={() => void remove(account)}
            >
              Remove
            </Button>
          }
        />
      ))}
      {offers.map((offer) => (
        <PatronCodeRow key={offer.plugin_key} offer={offer} watch={watch} />
      ))}
      {changes.length > 0 ? (
        <Row
          label="Changed by plugins"
          sub="In the last 90 days"
          value={String(changes.length)}
          defaultOpen={accounts.length === 0}
        >
          <ul className="space-y-2">
            {shown.map((change) => (
              <li
                key={`${change.plugin_key} ${change.kind} ${change.title} ${change.changed_at}`}
                className="text-ink"
              >
                {changeLine(change)}
                <span className="block text-ink/70">
                  {change.plugin_name}, {when(change.changed_at)}
                </span>
              </li>
            ))}
          </ul>
          {changes.length > shown.length ? (
            <Actions>
              <Button type="button" variant="ghost" onClick={() => setShowAll(true)}>
                Show all {changes.length} changes
              </Button>
            </Actions>
          ) : null}
        </Row>
      ) : null}
    </Group>
  );
}
