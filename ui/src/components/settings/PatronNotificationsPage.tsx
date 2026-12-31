import { useCallback, useState, type FormEvent } from "react";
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
import { useKeyChanged, useLoad } from "@/lib/hooks";
import {
  addAddress,
  addressesFor,
  addressesInUse,
  clearChoice,
  namesInShort,
  readPatronNotifications,
  removeAddress,
  resumeAddress,
  saveChoice,
  type Destination,
  type Notifier,
  type PatronKind,
  type PatronNotifications,
} from "@/lib/notificationSettings";

/**
 * The form that adds an address, with the fields the notifier asks for.
 *
 * @param props - The notifiers to pick from, and the page's changes.
 */
function AddAddressRow({ notifiers, page }: { notifiers: Notifier[]; page: SettingsWrite }) {
  const [picked, setPicked] = useState("");
  const [address, setAddress] = useState<Record<string, string>>({});
  const [label, setLabel] = useState("");
  const notifier = notifiers.find((n) => n.plugin_instance_id === picked) ?? notifiers[0];
  // What was typed for one notifier means nothing to another.
  if (useKeyChanged(notifier?.plugin_instance_id)) setAddress({});
  if (!notifier) return null;

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (!notifier) return;
    const added = await page.write(
      () => addAddress(notifier.plugin_instance_id, address, label),
      "Added. Choose below what it gets.",
      "Could not add it",
    );
    if (added) {
      setAddress({});
      setLabel("");
    }
  }

  return (
    <Row
      label="Add a place"
      id="add-address"
      sub={`Your own, through ${namesInShort(
        notifiers.map((n) => n.name),
        "",
      )}`}
    >
      <form
        aria-label="Add a place"
        className="flex flex-col gap-3.5"
        onSubmit={(e) => void onSubmit(e)}
      >
        <fieldset disabled={page.busy} className="contents">
          <Fields>
            {notifiers.length > 1 ? (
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
            ) : null}
            {notifier.address_fields.map((field) => (
              <Field
                key={field.key}
                label={field.required ? field.label : `${field.label} (optional)`}
                name={field.key}
                required={field.required}
                type={field.secret ? "password" : "text"}
                // Browsers fill a saved password into a secret despite "off".
                autoComplete={field.secret ? "new-password" : "off"}
                autoCapitalize="none"
                spellCheck={false}
                hint={
                  field.secret
                    ? "Kept encrypted and never shown again. Anyone who has it can use it."
                    : undefined
                }
                value={address[field.key] ?? ""}
                onChange={(e) =>
                  setAddress((current) => ({ ...current, [field.key]: e.target.value }))
                }
              />
            ))}
            <Field
              label="Name (optional)"
              name="label"
              maxLength={80}
              autoComplete="off"
              hint="What this page calls it."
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
 * One address: whether it is in use, and the button that removes it.
 *
 * @param props - The address, its notifier (none when the library no longer
 *   offers it), and the page's changes.
 */
function AddressRow({
  destination,
  notifier,
  page,
}: {
  destination: Destination;
  notifier: Notifier | undefined;
  page: SettingsWrite;
}) {
  return (
    <Row
      label={destination.label}
      sub={notifier?.name}
      value={destination.paused_at !== null ? "Paused" : notifier ? "On" : "Not in use"}
    >
      <PausedNote
        destination={destination}
        busy={page.busy}
        onResume={() =>
          void page.write(
            () => resumeAddress(destination.id),
            `${destination.label} gets notifications again.`,
            "Could not resume it",
          )
        }
      />
      {notifier ? null : (
        <p className="text-ink/70">
          This library no longer lets you have notifications sent this way.
        </p>
      )}
      <p className="text-ink/70">
        The address itself is not shown. To change it, remove this one and add it again.
      </p>
      <Actions>
        <Button
          type="button"
          variant="danger"
          disabled={page.busy}
          aria-label={`Remove ${destination.label}`}
          onClick={() =>
            void page.write(
              () => removeAddress(destination.id),
              `${destination.label} was removed.`,
              "Could not remove it",
            )
          }
        >
          Remove
        </Button>
      </Actions>
    </Row>
  );
}

/**
 * One kind of notification: which of the patron's addresses get it.
 *
 * @param props - The kind, the addresses, and the page's changes.
 */
function KindRow({
  kind,
  destinations,
  page,
}: {
  kind: PatronKind;
  destinations: Destination[];
  page: SettingsWrite;
}) {
  const usable = addressesFor(kind, destinations);
  const stored = addressesInUse(kind, destinations);
  const [draft, setDraft] = useState(stored);
  // Going back to the library's choice drops the edits too, also when it
  // comes to the same.
  const isChosen = String(kind.chosen);
  if (useKeyChanged(`${isChosen} ${stored.join(" ")}`)) setDraft(stored);
  const picked = usable.filter((d) => draft.includes(d.id));
  const names = usable.filter((d) => stored.includes(d.id)).map((d) => d.label);
  // A kind raised on request is off, in the bell too, until it is asked for.
  const [asked, setAsked] = useState(kind.enabled);
  if (useKeyChanged(`${isChosen} ${String(kind.enabled)}`)) setAsked(kind.enabled);
  const changed =
    picked.map((d) => d.id).join(" ") !== stored.join(" ") ||
    (kind.on_request && asked !== kind.enabled);

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    await page.write(
      () =>
        saveChoice(
          kind.id,
          picked.map((d) => d.id),
          kind.on_request ? asked : undefined,
        ),
      "Saved.",
      "Could not save your choice",
    );
  }

  return (
    <Row
      label={kind.title}
      value={
        kind.on_request
          ? kind.enabled
            ? namesInShort(["The bell", ...names], "")
            : "Off"
          : namesInShort(names, "Not sent")
      }
    >
      {usable.length === 0 && !kind.on_request ? (
        <p className="text-ink/70">
          Add a place through{" "}
          {namesInShort(
            kind.offers.map((offer) => offer.name),
            "a plugin",
          )}{" "}
          first.
        </p>
      ) : (
        <form
          aria-label={kind.title}
          className="flex flex-col gap-3.5"
          onSubmit={(e) => void onSubmit(e)}
        >
          <fieldset disabled={page.busy} className="flex flex-col gap-3">
            <legend className="mb-2 text-ink/70">
              {kind.on_request ? "Tell me" : "Send it to"}
            </legend>
            {kind.on_request ? (
              <Tick label="In the bell, once a day at most" checked={asked} onChange={setAsked} />
            ) : null}
            {usable.map((d) => (
              <Tick
                key={d.id}
                label={d.label}
                sub={d.paused_at !== null ? "Paused" : undefined}
                disabled={kind.on_request && !asked}
                checked={draft.includes(d.id)}
                onChange={(on) =>
                  setDraft((current) =>
                    on ? [...current, d.id] : current.filter((id) => id !== d.id),
                  )
                }
              />
            ))}
          </fieldset>
          <Actions>
            <Button type="submit" variant="secondary" disabled={page.busy || !changed}>
              Save
            </Button>
            {kind.chosen && kind.offers.length > 0 ? (
              <Button
                type="button"
                variant="ghost"
                disabled={page.busy}
                onClick={() =>
                  void page.write(
                    () => clearChoice(kind.id),
                    "The library's own choice applies again.",
                    "Could not go back to the library's choice",
                  )
                }
              >
                Use the library's choice
              </Button>
            ) : null}
          </Actions>
        </form>
      )}
    </Row>
  );
}

/**
 * Settings, Your notifications: the patron's own addresses outside the app,
 * such as a Discord webhook, and which kinds of notification each gets.
 * Only what administrators offer to the patron's role is here, and the kinds
 * a patron asks for, which need no address.
 */
export function PatronNotificationsPage() {
  const [settings, setSettings] = useState<PatronNotifications | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const load = useCallback(async () => {
    try {
      setSettings(await readPatronNotifications());
      setLoadError(null);
    } catch (err) {
      setLoadError(isApiError(err) ? err.message : "Your notifications could not be loaded");
    }
  }, []);
  useLoad(load);
  const page = useSettingsWrite(load);
  const nothing =
    settings !== null && settings.notifiers.length === 0 && settings.destinations.length === 0;

  return (
    <>
      <SettingsTitle title="Your notifications">
        Have Bookclerk tell you things outside the app, somewhere of your own.
      </SettingsTitle>
      <PageMessages error={page.error ?? loadError} notice={page.notice} />
      {settings === null && loadError === null ? (
        <p className="text-ink/70" role="status">
          Loading…
        </p>
      ) : null}
      {nothing ? (
        <Note>
          This library does not send notifications outside the app yet. An Administrator can turn it
          on. The bell at the top still shows yours.
        </Note>
      ) : null}
      {settings !== null && !nothing ? (
        <Group title="Where to send them">
          {settings.destinations.map((destination) => (
            <AddressRow
              key={destination.id}
              destination={destination}
              notifier={settings.notifiers.find(
                (n) => n.plugin_instance_id === destination.plugin_instance_id,
              )}
              page={page}
            />
          ))}
          <AddAddressRow notifiers={settings.notifiers} page={page} />
        </Group>
      ) : null}
      {settings !== null && settings.types.length > 0 ? (
        <Group title={nothing ? "What the bell shows" : "What is sent"}>
          {settings.types.map((kind) => (
            <KindRow key={kind.id} kind={kind} destinations={settings.destinations} page={page} />
          ))}
        </Group>
      ) : null}
    </>
  );
}
