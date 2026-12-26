import { useCallback, useEffect, useState } from "react";
import { Actions, CopyBox, Field, Fields, Group, Note, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { joinErrorMessage } from "@/lib/join";
import {
  createPlayerPassword,
  deletePlayerPassword,
  listPlayerPasswords,
  type NewPlayerPassword,
  type PlayerPasswordView,
} from "@/lib/playerApps";
import { useServerCan } from "@/lib/serverCan";

/**
 * A date as the list shows it.
 *
 * @param iso - An RFC 3339 time, if any.
 * @returns The local date and time, or "never".
 */
function when(iso: string | null | undefined): string {
  if (!iso) return "never";
  const date = new Date(iso);
  return Number.isNaN(date.getTime())
    ? iso
    : date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/**
 * Devices and apps: passwords for audiobook player apps.
 *
 * An app written for an Audiobookshelf server signs in at this library's
 * address plus `/player` with the user's sign-in name and one of these
 * passwords (never the account password), or through the app's browser
 * sign-in. Each password is shown once. A server with no storage has
 * nothing for an app to play, so it says that in place of the form; the
 * passwords made before are still listed, to remove.
 */
export function PlayerAppsGroup() {
  const canPlay = useServerCan().play;
  const [passwords, setPasswords] = useState<PlayerPasswordView[]>([]);
  const [label, setLabel] = useState("");
  const [made, setMade] = useState<NewPlayerPassword | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setPasswords(await listPlayerPasswords());
    } catch (err) {
      setError(joinErrorMessage(err, "Could not read your player passwords."));
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    listPlayerPasswords()
      .then((list) => {
        if (!cancelled) setPasswords(list);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(joinErrorMessage(err, "Could not read your player passwords."));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function create() {
    setBusy(true);
    setError(null);
    try {
      const fresh = await createPlayerPassword(label.trim() || "Player app");
      setMade(fresh);
      setLabel("");
      await refresh();
    } catch (err) {
      setError(joinErrorMessage(err, "Could not make a player password."));
    } finally {
      setBusy(false);
    }
  }

  async function remove(id: string) {
    setBusy(true);
    setError(null);
    try {
      await deletePlayerPassword(id);
      if (made?.password.id === id) setMade(null);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not remove the player password.");
    } finally {
      setBusy(false);
    }
  }

  const server = `${window.location.origin}/player`;

  return (
    <Group title="Player apps">
      {error ? (
        <p className="py-3 font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {passwords.map((password) => (
        <Row
          key={password.id}
          label={password.label}
          sub={`Password made ${when(password.created_at)}. ${
            password.last_used_at ? `Used ${when(password.last_used_at)}` : "Not used yet"
          }`}
          action={
            <Button
              type="button"
              variant="ghost"
              disabled={busy}
              aria-label={`Remove ${password.label}`}
              onClick={() => void remove(password.id)}
            >
              Remove
            </Button>
          }
        />
      ))}
      {canPlay ? (
        <Row label="Add a player app" id="player-app" defaultOpen={passwords.length === 0}>
          <p className="max-w-[75ch] text-ink/70">
            Apps made for Audiobookshelf can play from this library. Sign in there with this
            address, your sign-in name, and a password made here. Your account password never works
            in an app.
          </p>
          <CopyBox label="Server address for the app" value={server} />
          <form
            className="flex flex-col gap-3.5"
            onSubmit={(event) => {
              event.preventDefault();
              void create();
            }}
          >
            <Fields>
              <Field
                label="Name"
                value={label}
                maxLength={64}
                placeholder="Phone"
                onChange={(event) => setLabel(event.target.value)}
              />
            </Fields>
            <Actions>
              <Button type="submit" variant="secondary" disabled={busy}>
                Make a password
              </Button>
            </Actions>
          </form>
          {made ? (
            <Note tone="good">
              <div role="status">
                <p>
                  The password for <strong>{made.password.label}</strong>. Copy it now: it will not
                  be shown again.
                </p>
                <p className="mt-1 font-mono text-lg tracking-wider">{made.secret}</p>
              </div>
            </Note>
          ) : null}
        </Row>
      ) : (
        <Row
          label="Add a player app"
          id="player-app"
          sub="There is nothing for an app to play here: this server has no storage to keep books in."
        />
      )}
    </Group>
  );
}
