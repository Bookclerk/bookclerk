import { ChevronDown } from "lucide-react";
import { useState, type FormEvent } from "react";
import {
  Actions,
  Field,
  Fields,
  PickField,
  Row,
  TextField,
  Tick,
} from "@/components/settings/rows";
import {
  newProviderDraft,
  providerDraft,
  providerStatus,
  providerUpdate,
  PROVISIONS,
  secretHint,
  type ProviderDraft,
  type SocialPreset,
} from "@/components/settings/signInDrafts";
import { SsoProviderMark } from "@/components/SsoProviderMark";
import { Button } from "@/components/ui/button";
import type {
  OidcProviderConfigUpdate,
  OidcProviderConfigView,
  OidcProvisionMode,
} from "@/lib/api";

/**
 * What a provider tells Bookclerk about a person.
 *
 * @param preset - The built-in kind, or `null` for a company's own.
 */
function whatItSends(preset: SocialPreset | null): string {
  if (preset === null) return "It sends what your provider puts in its profile and email scopes.";
  return preset === "apple"
    ? "It sends a verified email, a name the first time only, and no picture."
    : "It sends a verified email, a name and a picture.";
}

/**
 * One account patrons can sign in with, such as Google: its keys, who may
 * use it, and the rest under More. It saves on its own.
 *
 * @param props - `view` is the provider as stored, or `null` for one about
 *   to be added, of the kind `preset`. `onSave` answers with the provider as
 *   now stored, or `null` when it was refused.
 */
export function ProviderRow({
  view,
  preset,
  taken,
  busy,
  canChange,
  onSave,
  onRemove,
}: {
  view: OidcProviderConfigView | null;
  preset: SocialPreset | null;
  taken: readonly string[];
  busy: boolean;
  canChange: boolean;
  onSave: (update: OidcProviderConfigUpdate) => Promise<OidcProviderConfigView | null>;
  onRemove: () => void;
}) {
  const [draft, setDraft] = useState<ProviderDraft>(() =>
    view ? providerDraft(view) : newProviderDraft(preset, taken),
  );
  const company = draft.preset === null;
  const mapsGroups = draft.provision === "mapped_role" || draft.roleMap.trim() !== "";
  const limitsPeople = draft.provision === "allowlist" || Boolean(draft.domains || draft.emails);
  const title = view?.name || draft.name || "Company account";

  function edit(change: Partial<ProviderDraft>) {
    setDraft((current) => ({ ...current, ...change }));
  }

  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    const stored = await onSave(providerUpdate(draft));
    if (stored) setDraft(providerDraft(stored));
  }

  return (
    <Row
      label={
        <span className="flex items-center gap-2.5">
          <SsoProviderMark preset={draft.preset} title={title} />
          {title}
        </span>
      }
      value={view ? providerStatus(view) : "New"}
      defaultOpen={view === null}
    >
      <form className="flex flex-col gap-3.5" onSubmit={(e) => void onSubmit(e)}>
        <fieldset disabled={!canChange || busy} className="contents">
          <p className="text-ink/70">{whatItSends(draft.preset)}</p>
          <Fields>
            {company ? (
              <>
                <Field
                  label="Name on the button"
                  value={draft.name}
                  placeholder="Company account"
                  onChange={(e) => edit({ name: e.target.value })}
                />
                <Field
                  label="Issuer address"
                  type="url"
                  required
                  value={draft.issuer}
                  placeholder="https://idp.example.com/realms/corp"
                  onChange={(e) => edit({ issuer: e.target.value })}
                />
              </>
            ) : null}
            <Field
              label="Client ID"
              required
              autoComplete="off"
              value={draft.clientId}
              onChange={(e) => edit({ clientId: e.target.value })}
            />
            <Field
              label="Client secret"
              type="password"
              autoComplete="new-password"
              value={draft.clientSecret}
              disabled={draft.clearSecret}
              hint={
                draft.preset === "apple" && !view?.has_client_secret
                  ? "Usually empty: it is made from the three values below."
                  : secretHint(view?.secret_source ?? "none", view?.has_client_secret ?? false)
              }
              onChange={(e) => edit({ clientSecret: e.target.value })}
            />
            {draft.preset === "apple" ? (
              <>
                <Field
                  label="Apple team ID"
                  value={draft.appleTeamId}
                  placeholder="AB12CDEF34"
                  onChange={(e) => edit({ appleTeamId: e.target.value })}
                />
                <Field
                  label="Apple key ID"
                  value={draft.appleKeyId}
                  placeholder="WXYZ123456"
                  onChange={(e) => edit({ appleKeyId: e.target.value })}
                />
                <Field
                  label="Apple private key (.p8)"
                  type="password"
                  autoComplete="new-password"
                  value={draft.appleKey}
                  disabled={draft.clearAppleKey}
                  hint={secretHint(
                    view?.has_apple_private_key ? "store" : "none",
                    view?.has_apple_private_key ?? false,
                  )}
                  onChange={(e) => edit({ appleKey: e.target.value })}
                />
              </>
            ) : null}
            <PickField
              label="Who can sign in"
              value={draft.provision}
              onChange={(e) => edit({ provision: e.target.value as OidcProvisionMode })}
            >
              {PROVISIONS.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </PickField>
            {draft.provision === "invite_only" ? null : (
              <PickField
                label="Role for new patrons"
                value={draft.defaultRole}
                onChange={(e) => edit({ defaultRole: e.target.value })}
              >
                <option value="member">Member</option>
                <option value="administrator">Administrator</option>
                <option value="owner">Owner</option>
              </PickField>
            )}
            {limitsPeople ? (
              <>
                <Field
                  label="Allowed email domains"
                  value={draft.domains}
                  placeholder="family.example"
                  onChange={(e) => edit({ domains: e.target.value })}
                />
                <Field
                  label="Allowed emails"
                  value={draft.emails}
                  placeholder="you@example.com"
                  onChange={(e) => edit({ emails: e.target.value })}
                />
              </>
            ) : null}
            {mapsGroups ? (
              <>
                <Field
                  label="Claim that names the groups"
                  value={draft.roleClaim}
                  placeholder="groups"
                  onChange={(e) => edit({ roleClaim: e.target.value })}
                />
                <TextField
                  label="Role for each group"
                  value={draft.roleMap}
                  placeholder={"bookclerk-owners = owner\nbookclerk-admins = administrator"}
                  hint="One group = role on each line: owner, administrator or member."
                  onChange={(roleMap) => edit({ roleMap })}
                />
              </>
            ) : null}
          </Fields>
          <Tick
            label="Match patrons by confirmed email"
            sub="Signs in the patron who has the same address here. Leave it off for a provider that does not check addresses"
            checked={draft.linkByEmail}
            onChange={(linkByEmail) => edit({ linkByEmail })}
          />
          <details className="group/more">
            <summary className="inline-flex min-h-10 cursor-pointer list-none items-center gap-1.5 rounded-sm font-semibold text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal [&::-webkit-details-marker]:hidden">
              More
              <ChevronDown
                className="h-4 w-4 transition-transform group-open/more:rotate-180 motion-reduce:transition-none"
                aria-hidden
              />
            </summary>
            <div className="flex flex-col gap-3.5 pt-2">
              <Fields>
                {company ? null : (
                  <Field
                    label="Name on the button"
                    value={draft.name}
                    onChange={(e) => edit({ name: e.target.value })}
                  />
                )}
                <Field
                  label="Short name"
                  required
                  value={draft.id}
                  hint="Part of every sign-in made with it, so patrons must link again after a change."
                  onChange={(e) => edit({ id: e.target.value })}
                />
                <Field
                  label="Scopes"
                  value={draft.scopes}
                  onChange={(e) => edit({ scopes: e.target.value })}
                />
                <Field
                  label="Allowed subject IDs"
                  value={draft.subjects}
                  onChange={(e) => edit({ subjects: e.target.value })}
                />
              </Fields>
              {view?.has_client_secret ? (
                <Tick
                  label="Remove the stored client secret"
                  checked={draft.clearSecret}
                  onChange={(clearSecret) =>
                    edit({ clearSecret, clientSecret: clearSecret ? "" : draft.clientSecret })
                  }
                />
              ) : null}
              {view?.has_apple_private_key ? (
                <Tick
                  label="Remove the stored Apple private key"
                  checked={draft.clearAppleKey}
                  onChange={(clearAppleKey) =>
                    edit({ clearAppleKey, appleKey: clearAppleKey ? "" : draft.appleKey })
                  }
                />
              ) : null}
            </div>
          </details>
          <Actions>
            <Button type="submit" variant="secondary">
              {view ? "Save" : "Add"}
            </Button>
            <Button type="button" variant="ghost" onClick={onRemove}>
              {view ? "Remove" : "Cancel"}
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}
