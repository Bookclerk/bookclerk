import { useState, type FormEvent } from "react";
import {
  Actions,
  CopyBox,
  Field,
  Fields,
  Note,
  Row,
  TextField,
  Tick,
} from "@/components/settings/rows";
import { appDraft, appWrite, type AppDraft } from "@/components/settings/signInDrafts";
import { Button } from "@/components/ui/button";
import type { OidcAsClient, OidcAsClientWrite } from "@/lib/api";

/**
 * One app patrons sign in to with their Bookclerk account, such as a player.
 *
 * @param props - `app` is the app as stored, or `null` to add one; `secret`
 *   is its client secret while it can still be shown. `onSave` answers with
 *   the app as now stored, or `null` when it was refused.
 */
export function SignInAppRow({
  app,
  secret,
  busy,
  canChange,
  onSave,
  onNewSecret,
  onRemove,
}: {
  app: OidcAsClient | null;
  secret?: string;
  busy: boolean;
  canChange: boolean;
  onSave: (write: OidcAsClientWrite) => Promise<OidcAsClient | null>;
  onNewSecret?: () => void;
  onRemove?: () => void;
}) {
  const [draft, setDraft] = useState<AppDraft>(() => appDraft(app));
  // A plugin's own app: its addresses come from the plugin's settings.
  const fromPlugin = Boolean(app?.plugin_id?.trim());

  function edit(change: Partial<AppDraft>) {
    setDraft((current) => ({ ...current, ...change }));
  }

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    const stored = await onSave(appWrite(draft));
    if (stored) setDraft(appDraft(app ? stored : null));
  }

  return (
    <Row
      label={app ? app.name?.trim() || app.client_id : "Add an app"}
      sub={fromPlugin ? "From a plugin" : undefined}
      value={app ? (app.enabled ? "On" : "Off") : undefined}
      defaultOpen={secret !== undefined}
    >
      {secret ? (
        <Note tone="good">
          <CopyBox label="Client secret" value={secret} />
          <p className="pt-1.5 text-ink/70">Copy it now. It will not be shown again.</p>
        </Note>
      ) : null}
      <form className="flex flex-col gap-3.5" onSubmit={(e) => void onSubmit(e)}>
        <fieldset disabled={!canChange || busy} className="contents">
          {app ? (
            <Tick
              label="Patrons can sign in to it"
              checked={draft.enabled}
              onChange={(enabled) => edit({ enabled })}
            />
          ) : null}
          <Fields>
            <Field
              label="Name"
              value={draft.name}
              placeholder="Audiobook player"
              onChange={(e) => edit({ name: e.target.value })}
            />
            <Field
              label="Client ID"
              required
              autoComplete="off"
              value={draft.clientId}
              placeholder="player"
              disabled={app !== null}
              onChange={(e) => edit({ clientId: e.target.value })}
            />
            <TextField
              label="Return addresses"
              value={draft.redirects}
              placeholder="https://player.example/callback"
              readOnly={fromPlugin}
              hint={
                fromPlugin
                  ? "These follow the server address in the plugin's settings."
                  : "The app's own addresses, one on each line."
              }
              onChange={(redirects) => edit({ redirects })}
            />
          </Fields>
          <Tick
            label="Has a client secret"
            sub={
              !draft.confidential
                ? "Without one the app proves itself with PKCE"
                : app?.has_secret
                  ? "Stored, and cannot be shown again"
                  : "Made when you save, and shown once"
            }
            checked={draft.confidential}
            onChange={(confidential) => edit({ confidential })}
          />
          <Tick
            label="Keeps patrons signed in with refresh tokens"
            checked={draft.refresh}
            onChange={(refresh) => edit({ refresh })}
          />
          <Tick
            label="Learns a patron's name and picture"
            checked={draft.profile}
            onChange={(profile) => edit({ profile })}
          />
          <Tick
            label="Learns a patron's email"
            checked={draft.email}
            onChange={(email) => edit({ email })}
          />
          <Actions>
            <Button type="submit" variant="secondary">
              {app ? "Save" : "Add"}
            </Button>
            {app?.has_secret && onNewSecret ? (
              <Button type="button" variant="ghost" onClick={onNewSecret}>
                Make a new secret
              </Button>
            ) : null}
            {app && !fromPlugin && onRemove ? (
              <Button type="button" variant="ghost" onClick={onRemove}>
                Remove
              </Button>
            ) : null}
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}
