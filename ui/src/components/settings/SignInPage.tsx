import { useCallback, useEffect, useState, type FormEvent } from "react";
import { AccountMailGroup } from "@/components/settings/AccountMailGroup";
import { LostSecondFactorRow } from "@/components/settings/LostSecondFactorRow";
import { ProviderRow } from "@/components/settings/ProviderRow";
import {
  Actions,
  CopyBox,
  Field,
  Fields,
  Group,
  Note,
  PageMessages,
  Row,
  SettingsTitle,
  SwitchRow,
} from "@/components/settings/rows";
import {
  plainOrigin,
  signInUpdate,
  SOCIAL_KINDS,
  SOCIAL_PRESETS,
  splitList,
  type SignInChange,
  type SocialPreset,
} from "@/components/settings/signInDrafts";
import { SignInAppRow } from "@/components/settings/SignInAppRow";
import { Button } from "@/components/ui/button";
import {
  createOidcClient,
  deleteOidcClient,
  fetchMfaPolicy,
  fetchOidcConfig,
  listOidcClients,
  putMfaPolicy,
  putOidcConfig,
  rotateOidcClientSecret,
  updateOidcClient,
  type OidcAsClient,
  type OidcBrokerConfigView,
} from "@/lib/api";
import { useStoredDraft } from "@/lib/hooks";
import type { SettingsAccess } from "@/lib/settingsPages";

/**
 * A row with one line of text and its own Save.
 *
 * @param props - The value as stored; `shown` is what the closed row says.
 */
function TextRow({
  label,
  shown,
  id,
  field,
  hint,
  placeholder,
  stored,
  disabled,
  onSave,
}: {
  label: string;
  shown: string;
  id?: string;
  field: string;
  hint?: string;
  placeholder?: string;
  stored: string;
  disabled: boolean;
  onSave: (value: string) => void;
}) {
  const [value, setValue] = useStoredDraft(stored);
  function onSubmit(event: FormEvent) {
    event.preventDefault();
    onSave(value);
  }
  return (
    <Row label={label} value={shown} id={id}>
      <form className="flex flex-col gap-3.5" onSubmit={onSubmit}>
        <fieldset disabled={disabled} className="contents">
          <Fields>
            <Field
              label={field}
              hint={hint}
              placeholder={placeholder}
              value={value}
              onChange={(e) => setValue(e.target.value)}
            />
          </Fields>
          <Actions>
            <Button type="submit" variant="secondary" disabled={value === stored}>
              Save
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}

/** What the page reads to begin with. */
interface SignInState {
  /** Whether a password alone is not enough. */
  secondFactor: boolean;
  /** The accounts patrons sign in with, and the library's address. */
  config: OidcBrokerConfigView;
  /** The apps that sign in with Bookclerk. */
  apps: OidcAsClient[];
}

/**
 * How patrons sign in, for an Owner or the operator. Only the operator (or
 * an Owner with operator access on) changes it, since each setting decides
 * who gets in; an Owner's everyday session reads it.
 *
 * @param props - `canChange` is the operator's.
 */
function SignInSettings({ canChange }: { canChange: boolean }) {
  const [state, setState] = useState<SignInState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [adding, setAdding] = useState<SocialPreset | "company" | null>(null);
  // Client secrets made while the page is open, the only time they show.
  const [secrets, setSecrets] = useState<Record<string, string>>({});

  const load = useCallback(async (): Promise<SignInState> => {
    const [config, mfa, apps] = await Promise.all([
      fetchOidcConfig(),
      fetchMfaPolicy(),
      listOidcClients(),
    ]);
    return { config, apps, secondFactor: mfa.require_second_factor };
  }, []);

  useEffect(() => {
    let live = true;
    load()
      .then((next) => {
        if (live) setState(next);
      })
      .catch((err: unknown) => {
        if (live) {
          setError(err instanceof Error ? err.message : "Sign-in settings could not be read.");
        }
      });
    return () => {
      live = false;
    };
  }, [load]);

  if (!state) {
    return error ? <PageMessages error={error} /> : <p className="text-ink/70">Loading…</p>;
  }
  const { config, apps, secondFactor } = state;
  const locked = busy || !canChange;

  /**
   * Runs one save with the page's messages around it.
   *
   * @param work - The save.
   * @param said - What to say once it worked.
   * @returns What the save answered, or `null` when it failed.
   */
  async function run<T>(work: () => Promise<T>, said: string): Promise<T | null> {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const answer = await work();
      setNotice(said);
      return answer;
    } catch (err) {
      setError(err instanceof Error ? err.message : "The change could not be saved.");
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function saveConfig(change: SignInChange, said: string) {
    const saved = await run(() => putOidcConfig(signInUpdate(config, change)), said);
    if (saved) setState((current) => current && { ...current, config: saved });
    return saved;
  }

  /**
   * Shows an app as just stored, with its secret when one was made.
   *
   * @param stored - The server's answer.
   */
  function keepApp(stored: OidcAsClient) {
    const { client_secret: secret, ...app } = stored;
    if (secret) setSecrets((current) => ({ ...current, [app.client_id]: secret }));
    setState(
      (current) =>
        current && {
          ...current,
          apps: current.apps.some((a) => a.client_id === app.client_id)
            ? current.apps.map((a) => (a.client_id === app.client_id ? app : a))
            : [...current.apps, app],
        },
    );
  }

  const pinned = plainOrigin(config.public_origin ?? "");
  const issuer = pinned || plainOrigin(config.detected_origin || window.location.origin);
  const taken = config.providers.map((p) => p.id);

  return (
    <>
      <PageMessages error={error} notice={notice} />
      {canChange ? null : (
        <Note>
          Only the operator can change these, because each one decides who gets in. Turn on operator
          access in Your account first.
        </Note>
      )}

      <Group title="Security">
        <SwitchRow
          label="Ask for a passkey or authenticator"
          sub="A password alone is not enough. Patrons without one set it up at their next sign-in"
          checked={secondFactor}
          disabled={locked}
          onChange={(wanted) =>
            void run(() => putMfaPolicy(wanted), "Saved.").then((saved) => {
              if (saved) {
                setState(
                  (current) => current && { ...current, secondFactor: saved.require_second_factor },
                );
              }
            })
          }
        />
        <LostSecondFactorRow />
      </Group>

      <Group title="Sign in with another account">
        <SwitchRow
          label="Show these buttons on the sign-in page"
          checked={config.enabled}
          disabled={locked}
          onChange={(enabled) => void saveConfig({ enabled }, "Saved.")}
        />
        {config.providers.map((provider, index) => (
          <ProviderRow
            key={provider.id}
            view={provider}
            preset={null}
            taken={taken}
            busy={busy}
            canChange={canChange}
            onSave={async (update) => {
              const saved = await saveConfig({ provider: { index, update } }, "Saved.");
              return saved?.providers[index] ?? null;
            }}
            onRemove={() => {
              if (
                window.confirm(
                  `Remove ${provider.name}? Patrons who sign in only with it will need another way in.`,
                )
              ) {
                void saveConfig({ removeProvider: index }, `Removed ${provider.name}.`);
              }
            }}
          />
        ))}
        {adding ? (
          <ProviderRow
            key={`new-${adding}`}
            view={null}
            preset={adding === "company" ? null : adding}
            taken={taken}
            busy={busy}
            canChange={canChange}
            onSave={async (update) => {
              const saved = await saveConfig(
                { provider: { index: null, update } },
                `Added ${update.name}.`,
              );
              if (saved) setAdding(null);
              return null;
            }}
            onRemove={() => setAdding(null)}
          />
        ) : null}
        {canChange && !adding ? (
          <Row label="Add an account to sign in with" defaultOpen={config.providers.length === 0}>
            <Actions>
              {SOCIAL_KINDS.map((kind) => (
                <Button
                  key={kind}
                  type="button"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => setAdding(kind)}
                >
                  {SOCIAL_PRESETS[kind].name}
                </Button>
              ))}
              <Button
                type="button"
                variant="secondary"
                disabled={busy}
                onClick={() => setAdding("company")}
              >
                Company
              </Button>
            </Actions>
          </Row>
        ) : null}
        <TextRow
          label="Email domains allowed everywhere"
          shown={config.allowed_email_domains.join(", ") || "Any"}
          field="Domains"
          hint="Asked of every account above, beside its own rules."
          placeholder="family.example, corp.example"
          stored={config.allowed_email_domains.join(", ")}
          disabled={locked}
          onSave={(text) => void saveConfig({ domains: splitList(text) }, "Saved.")}
        />
        <Row label="Address to give the provider">
          <CopyBox label="Return address" value={`${issuer}/api/auth/oidc/callback`} />
        </Row>
      </Group>

      <Group
        title="Apps that sign in with Bookclerk"
        sub="A player or another app can let patrons in with their account here. Player plugins add theirs, off until you turn it on."
      >
        {apps.map((app) => (
          <SignInAppRow
            key={app.client_id}
            app={app}
            secret={secrets[app.client_id]}
            busy={busy}
            canChange={canChange}
            onSave={async (write) => {
              const saved = await run(() => updateOidcClient(app.client_id, write), "Saved.");
              if (saved) keepApp(saved);
              return saved;
            }}
            onNewSecret={() =>
              void run(() => rotateOidcClientSecret(app.client_id), "Made a new secret.").then(
                (saved) => {
                  if (saved) keepApp(saved);
                },
              )
            }
            onRemove={() => {
              const name = app.name?.trim() || app.client_id;
              if (
                !window.confirm(`Remove ${name}? Nobody can sign in to it with Bookclerk then.`)
              ) {
                return;
              }
              void run(async () => {
                await deleteOidcClient(app.client_id);
                setState(
                  (current) =>
                    current && {
                      ...current,
                      apps: current.apps.filter((a) => a.client_id !== app.client_id),
                    },
                );
              }, `Removed ${name}.`);
            }}
          />
        ))}
        {canChange ? (
          <SignInAppRow
            app={null}
            busy={busy}
            canChange={canChange}
            onSave={async (write) => {
              const saved = await run(() => createOidcClient(write), "Added.");
              if (saved) keepApp(saved);
              return saved;
            }}
          />
        ) : null}
        <TextRow
          label="This library's public address"
          id="public-address"
          shown={pinned || "Not set"}
          field="Address"
          hint="Where people reach this library, starting with https. Links in mail and invitations use it too. Empty uses the address of this computer."
          placeholder={plainOrigin(config.detected_origin || window.location.origin)}
          stored={config.public_origin?.trim() ?? ""}
          disabled={locked}
          onSave={(text) => void saveConfig({ publicOrigin: text.trim() }, "Saved.")}
        />
        <Row label="Addresses for the app's setup" value="5">
          <CopyBox label="Issuer" value={issuer} />
          <CopyBox label="Discovery" value={`${issuer}/.well-known/openid-configuration`} />
          <CopyBox label="Authorization" value={`${issuer}/oidc/authorize`} />
          <CopyBox label="Token" value={`${issuer}/oidc/token`} />
          <CopyBox label="User info" value={`${issuer}/oidc/userinfo`} />
        </Row>
      </Group>
    </>
  );
}

/**
 * Settings, Signing in: the second factor, the accounts and apps patrons
 * sign in with, and the mail that brings invitations. An Administrator sees
 * the mail alone.
 *
 * @param props - What the session may reach.
 */
export function SignInPage({ access }: { access: SettingsAccess }) {
  return (
    <>
      <SettingsTitle title="Signing in">How patrons prove who they are here.</SettingsTitle>
      {access.ownsLibrary ? <SignInSettings canChange={access.operator} /> : null}
      <AccountMailGroup />
    </>
  );
}
