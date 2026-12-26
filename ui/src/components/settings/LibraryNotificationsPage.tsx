import { useCallback, useEffect, useState, type FormEvent } from "react";
import { PausedNote } from "@/components/settings/PausedNote";
import {
  Actions,
  Field,
  Fields,
  Group,
  Note,
  PageMessages,
  PickField,
  Row,
  SettingsTitle,
  Tick,
} from "@/components/settings/rows";
import { useSettingsWrite, type SettingsWrite } from "@/components/settings/useSettingsWrite";
import { Button } from "@/components/ui/button";
import { isApiError } from "@/lib/api";
import { useKeyChanged, useLatest, useLoad, useStoredDraft } from "@/lib/hooks";
import type { NotificationSeverity } from "@/lib/notifications";
import {
  IN_APP,
  SEVERITIES,
  addChannel,
  channelKinds,
  namesInShort,
  patronKinds,
  readDeliveries,
  readLibraryNotifications,
  removeChannel,
  renameChannel,
  resumeChannel,
  rolesFor,
  saveOffers,
  saveRoutes,
  testChannel,
  type Delivery,
  type Destination,
  type LibraryNotifications,
  type NotificationKind,
  type NotificationOffer,
  type NotificationRoute,
  type Notifier,
  type OfferRole,
} from "@/lib/notificationSettings";

/** What the staff's bell is called among the channels. */
const IN_APP_LABEL = "The bell of Owners and Administrators";

/** How many of the newest sends to channels the page lists. */
const RECENT = 10;

/** How many sends it reads to find them among those to patrons. */
const READ_SENDS = 50;

/** How often the page looks for the end of a test. */
const TEST_POLL_MS = 2_000;

/** How long it looks before it stops waiting. */
const TEST_LIMIT_MS = 60_000;

/** How the page names the end of a send. */
const STATES: Record<Delivery["state"], string> = {
  pending: "On its way",
  delivered: "Sent",
  failed: "Failed",
  dropped: "Not sent",
};

/**
 * A plugin's reason for something, as a sentence.
 *
 * @param reason - The reason, if it gave one.
 * @returns The sentence.
 */
function because(reason: string | null): string {
  if (!reason) return "";
  return ` ${reason.charAt(0).toUpperCase()}${reason.slice(1).replace(/\.+$/, "")}.`;
}

/**
 * The form that makes a channel.
 *
 * @param props - The notifiers that can carry one, and the page's changes.
 */
function AddChannelRow({ notifiers, page }: { notifiers: Notifier[]; page: SettingsWrite }) {
  const [picked, setPicked] = useState("");
  const [label, setLabel] = useState("");
  const notifier = notifiers.find((n) => n.plugin_instance_id === picked) ?? notifiers[0];
  if (!notifier) return null;

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (!notifier) return;
    const added = await page.write(
      () => addChannel(notifier.plugin_instance_id, label.trim() || notifier.name),
      "Added. Send it a test, then choose below what goes there.",
      "Could not add the channel",
    );
    if (added) setLabel("");
  }

  return (
    <Row
      label="Add a channel"
      id="add-channel"
      sub="Where it posts is set on the plugin's own page"
    >
      <form
        aria-label="Add a channel"
        className="flex flex-col gap-3.5"
        onSubmit={(e) => void onSubmit(e)}
      >
        <fieldset disabled={page.busy} className="contents">
          <Fields>
            <PickField
              label="Through"
              name="notifier"
              value={notifier.plugin_instance_id}
              onChange={(e) => setPicked(e.target.value)}
            >
              {notifiers.map((n) => (
                <option key={n.plugin_instance_id} value={n.plugin_instance_id}>
                  {n.name}
                </option>
              ))}
            </PickField>
            <Field
              label="Name (optional)"
              name="label"
              maxLength={80}
              autoComplete="off"
              placeholder={notifier.name}
              value={label}
              onChange={(e) => setLabel(e.target.value)}
            />
          </Fields>
          <Actions>
            <Button type="submit" variant="secondary">
              Add
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}

/**
 * One channel: its state, its name, a test, and the button that removes it.
 *
 * @param props - The channel, its notifier (none once the plugin is gone),
 *   the page's changes, and `onTest`, which sends the test. `testing` is
 *   true while any test is on its way.
 */
function ChannelRow({
  channel,
  notifier,
  page,
  testing,
  onTest,
}: {
  channel: Destination;
  notifier: Notifier | undefined;
  page: SettingsWrite;
  testing: boolean;
  onTest: () => void;
}) {
  const [label, setLabel] = useStoredDraft(channel.label);
  const paused = channel.paused_at !== null;

  async function onRename(event: FormEvent) {
    event.preventDefault();
    await page.write(
      () => renameChannel(channel.id, label.trim()),
      "Name saved.",
      "Could not rename the channel",
    );
  }

  return (
    <Row
      label={channel.label}
      sub={notifier?.name}
      value={paused ? "Paused" : notifier ? "On" : "Plugin missing"}
    >
      <PausedNote
        destination={channel}
        busy={page.busy}
        onResume={() =>
          void page.write(
            () => resumeChannel(channel.id),
            `${channel.label} gets notifications again.`,
            "Could not resume the channel",
          )
        }
      />
      <form className="flex flex-col gap-3.5" onSubmit={(e) => void onRename(e)}>
        <Fields>
          <Field
            label="Name"
            name="label"
            required
            maxLength={80}
            autoComplete="off"
            disabled={page.busy}
            value={label}
            onChange={(e) => setLabel(e.target.value)}
          />
        </Fields>
        <Actions>
          <Button
            type="submit"
            variant="secondary"
            disabled={page.busy || label.trim() === "" || label.trim() === channel.label}
          >
            Save name
          </Button>
          <Button
            type="button"
            variant="secondary"
            disabled={page.busy || testing || paused || !notifier}
            onClick={onTest}
          >
            Send a test
          </Button>
          <Button
            type="button"
            variant="danger"
            disabled={page.busy}
            aria-label={`Remove ${channel.label}`}
            onClick={() =>
              void page.write(
                () => removeChannel(channel.id),
                `${channel.label} was removed.`,
                "Could not remove the channel",
              )
            }
          >
            Remove
          </Button>
        </Actions>
      </form>
    </Row>
  );
}

/**
 * One kind of notification for channels: which get it, and how urgent it
 * must be.
 *
 * @param props - The kind, its stored rules, the channels, and the page's
 *   changes.
 */
function RouteRow({
  kind,
  routes,
  channels,
  page,
}: {
  kind: NotificationKind;
  routes: NotificationRoute[];
  channels: Destination[];
  page: SettingsWrite;
}) {
  const places = [
    { id: IN_APP, label: IN_APP_LABEL },
    ...channels.map((c) => ({ id: c.id, label: c.label })),
  ];
  const [draft, setDraft] = useState(routes);
  if (useKeyChanged(JSON.stringify(routes))) setDraft(routes);
  const names = places
    .filter((place) => routes.some((route) => route.destination_id === place.id))
    .map((place) => (place.id === IN_APP ? "The bell" : place.label));

  function setPlace(id: string, severity: NotificationSeverity | null): void {
    setDraft((current) => {
      if (severity === null) return current.filter((route) => route.destination_id !== id);
      const next = { destination_id: id, min_severity: severity };
      return current.some((route) => route.destination_id === id)
        ? current.map((route) => (route.destination_id === id ? next : route))
        : [...current, next];
    });
  }

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    await page.write(() => saveRoutes(kind.id, draft), "Saved.", "Could not save where it goes");
  }

  return (
    <Row label={kind.title} value={namesInShort(names, "Nowhere")}>
      <form
        aria-label={kind.title}
        className="flex flex-col gap-3.5"
        onSubmit={(e) => void onSubmit(e)}
      >
        <fieldset disabled={page.busy} className="flex flex-col gap-3">
          <legend className="mb-2 text-ink/70">Send it to</legend>
          {places.map((place) => {
            const route = draft.find((r) => r.destination_id === place.id);
            return (
              <div key={place.id} className="flex flex-col gap-2">
                <Tick
                  label={place.label}
                  checked={route !== undefined}
                  onChange={(on) => setPlace(place.id, on ? "info" : null)}
                />
                {route ? (
                  <div className="max-w-72 pl-7">
                    <PickField
                      label={`How urgent, for ${place.id === IN_APP ? "the bell" : place.label}`}
                      value={route.min_severity}
                      onChange={(e) => setPlace(place.id, e.target.value as NotificationSeverity)}
                    >
                      {SEVERITIES.map(({ severity, label }) => (
                        <option key={severity} value={severity}>
                          {label}
                        </option>
                      ))}
                    </PickField>
                  </div>
                ) : null}
              </div>
            );
          })}
        </fieldset>
        <Actions>
          <Button
            type="submit"
            variant="secondary"
            disabled={page.busy || JSON.stringify(draft) === JSON.stringify(routes)}
          >
            Save
          </Button>
        </Actions>
      </form>
    </Row>
  );
}

/**
 * One kind of notification patrons may have sent to an address of their own:
 * through which plugins, for which roles, and whether it starts on.
 *
 * @param props - The kind, its stored offers, the notifiers that send to
 *   patrons, and the page's changes.
 */
function OfferRow({
  kind,
  offers,
  notifiers,
  page,
}: {
  kind: NotificationKind;
  offers: NotificationOffer[];
  notifiers: Notifier[];
  page: SettingsWrite;
}) {
  const [draft, setDraft] = useState(offers);
  if (useKeyChanged(JSON.stringify(offers))) setDraft(offers);
  const roles = rolesFor(kind);
  const names = notifiers
    .filter((n) => offers.some((offer) => offer.plugin_instance_id === n.plugin_instance_id))
    .map((n) => n.name);

  function setOffer(id: string, change: Partial<NotificationOffer> | null): void {
    setDraft((current) => {
      const others = current.filter((offer) => offer.plugin_instance_id !== id);
      if (change === null) return others;
      const old = current.find((offer) => offer.plugin_instance_id === id) ?? {
        plugin_instance_id: id,
        default_on: false,
        min_role: roles[0]?.role ?? "owner",
      };
      return [...others, { ...old, ...change }];
    });
  }

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    // An offer whose plugin is gone cannot be kept: the server refuses it.
    const installed = new Set(notifiers.map((n) => n.plugin_instance_id));
    await page.write(
      () =>
        saveOffers(
          kind.id,
          draft.filter((offer) => installed.has(offer.plugin_instance_id)),
        ),
      "Saved.",
      "Could not save what patrons may have sent",
    );
  }

  return (
    <Row label={kind.title} value={namesInShort(names, "Not offered")}>
      <form
        aria-label={kind.title}
        className="flex flex-col gap-3.5"
        onSubmit={(e) => void onSubmit(e)}
      >
        <fieldset disabled={page.busy} className="flex flex-col gap-3.5">
          <legend className="mb-2 text-ink/70">Patrons may have it sent through</legend>
          {notifiers.map((n) => {
            const id = n.plugin_instance_id;
            const offer = draft.find((o) => o.plugin_instance_id === id);
            return (
              <div key={id} className="flex flex-col gap-2.5">
                <Tick
                  label={n.name}
                  checked={offer !== undefined}
                  onChange={(on) => setOffer(id, on ? {} : null)}
                />
                {offer ? (
                  <div className="flex max-w-96 flex-col gap-2.5 pl-7">
                    <PickField
                      label={`Who may, for ${n.name}`}
                      value={offer.min_role}
                      onChange={(e) => setOffer(id, { min_role: e.target.value as OfferRole })}
                    >
                      {roles.map(({ role, label }) => (
                        <option key={role} value={role}>
                          {label}
                        </option>
                      ))}
                    </PickField>
                    <Tick
                      label="On from the start"
                      sub="Goes to an address as soon as a patron adds one, unless they choose otherwise"
                      checked={offer.default_on}
                      onChange={(on) => setOffer(id, { default_on: on })}
                    />
                  </div>
                ) : null}
              </div>
            );
          })}
        </fieldset>
        <Actions>
          <Button
            type="submit"
            variant="secondary"
            disabled={page.busy || JSON.stringify(draft) === JSON.stringify(offers)}
          >
            Save
          </Button>
        </Actions>
      </form>
    </Row>
  );
}

/**
 * Settings, Library notifications: the channels Bookclerk posts in, which
 * kinds of notification go to each, what patrons may have sent to an address
 * of their own, by role, and the newest sends.
 */
export function LibraryNotificationsPage() {
  const [stored, setStored] = useState<LibraryNotifications | null>(null);
  const [recent, setRecent] = useState<Delivery[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  // The test on its way, while there is one.
  const [test, setTest] = useState<{ channel: Destination; delivery: string } | null>(null);
  const load = useCallback(async () => {
    try {
      const [next, deliveries] = await Promise.all([
        readLibraryNotifications(),
        readDeliveries(READ_SENDS),
      ]);
      setStored(next);
      // What a patron has sent to themselves is theirs, so it is not listed.
      const channels = new Set(next.channels.map((channel) => channel.id));
      setRecent(deliveries.filter((d) => channels.has(d.destination_id)).slice(0, RECENT));
      setLoadError(null);
    } catch (err) {
      setLoadError(isApiError(err) ? err.message : "Notifications could not be loaded");
    }
  }, []);
  useLoad(load);
  const page = useSettingsWrite(load);
  const report = useLatest(page.report);

  async function onTest(channel: Destination) {
    let delivery = "";
    const sent = await page.write(
      async () => {
        delivery = await testChannel(channel.id);
      },
      `Test on its way to ${channel.label}.`,
      "Could not send a test",
    );
    if (sent) setTest({ channel, delivery });
  }

  // Follows a test in the delivery log until it ends or the wait is over.
  useEffect(() => {
    if (test === null) return;
    let done = false;
    const finish = (result: { error?: string; notice?: string }) => {
      done = true;
      setTest(null);
      report.current(result);
      void load();
    };
    const look = async () => {
      let found: Delivery | undefined;
      try {
        const sends = await readDeliveries(RECENT, test.channel.id);
        found = sends.find((delivery) => delivery.id === test.delivery);
      } catch {
        // Read again on the next tick.
      }
      if (done || !found || found.state === "pending") return;
      finish(
        found.state === "delivered"
          ? { notice: `The test reached ${test.channel.label}.` }
          : { error: `The test did not reach ${test.channel.label}.${because(found.reason)}` },
      );
    };
    const timer = window.setInterval(() => void look(), TEST_POLL_MS);
    const deadline = window.setTimeout(() => {
      if (!done) finish({ notice: "The test is still on its way. See Newest sends below." });
    }, TEST_LIMIT_MS);
    return () => {
      done = true;
      window.clearInterval(timer);
      window.clearTimeout(deadline);
    };
  }, [test, load, report]);

  const channelNotifiers = stored?.notifiers.filter((n) => n.channel) ?? [];
  const patronNotifiers = stored?.notifiers.filter((n) => n.personal) ?? [];

  return (
    <>
      <SettingsTitle title="Library notifications">
        Where Bookclerk tells people things outside the app, and what patrons may have sent to
        themselves.
      </SettingsTitle>
      <PageMessages error={page.error ?? loadError} notice={page.notice} />
      {stored === null && loadError === null ? (
        <p className="text-ink/70" role="status">
          Loading…
        </p>
      ) : null}
      {stored !== null ? (
        <>
          {stored.notifiers.length === 0 ? (
            <Note>
              Install a plugin that sends notifications, such as Discord webhook or Email, to post
              outside the app.
            </Note>
          ) : null}
          {channelNotifiers.length > 0 || stored.channels.length > 0 ? (
            <Group title="Channels" sub="Shared places, such as a Discord channel.">
              {stored.channels.map((channel) => (
                <ChannelRow
                  key={channel.id}
                  channel={channel}
                  notifier={stored.notifiers.find(
                    (n) => n.plugin_instance_id === channel.plugin_instance_id,
                  )}
                  page={page}
                  testing={test !== null}
                  onTest={() => void onTest(channel)}
                />
              ))}
              <AddChannelRow notifiers={channelNotifiers} page={page} />
            </Group>
          ) : null}
          <Group
            title="What goes where"
            sub="Everyone who can read a channel sees what is posted there."
          >
            {channelKinds(stored.types).map((kind) => (
              <RouteRow
                key={kind.id}
                kind={kind}
                routes={stored.routes[kind.id] ?? []}
                channels={stored.channels}
                page={page}
              />
            ))}
          </Group>
          {patronNotifiers.length > 0 ? (
            <Group
              title="What patrons may have sent"
              sub="To an address of their own, which each adds under Your notifications."
            >
              {patronKinds(stored.types).map((kind) => (
                <OfferRow
                  key={kind.id}
                  kind={kind}
                  offers={stored.offers[kind.id] ?? []}
                  notifiers={patronNotifiers}
                  page={page}
                />
              ))}
            </Group>
          ) : null}
          {recent.length > 0 ? (
            <Group title="Newest sends">
              {recent.map((delivery) => (
                <Row
                  key={delivery.id}
                  label={delivery.title}
                  sub={
                    <>
                      {stored.channels.find((c) => c.id === delivery.destination_id)?.label},{" "}
                      {new Date(delivery.created_at).toLocaleString()}
                      {delivery.state === "delivered" ? "" : `.${because(delivery.reason)}`}
                    </>
                  }
                  value={STATES[delivery.state]}
                />
              ))}
            </Group>
          ) : null}
        </>
      ) : null}
    </>
  );
}
