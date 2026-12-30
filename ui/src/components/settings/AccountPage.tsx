import { useEffect, useState, type FormEvent } from "react";
import { Fingerprint } from "lucide-react";
import { AvatarPickerDialog } from "@/components/AvatarPickerDialog";
import { RecoveryCodesList } from "@/components/RecoveryCodesList";
import { RecoveryCopyReminder } from "@/components/RecoveryCopy";
import {
  Actions,
  Field,
  Fields,
  Group,
  Note,
  PageMessages,
  Row,
  SettingsTitle,
} from "@/components/settings/rows";
import { EngagementGroup } from "@/components/settings/EngagementGroup";
import { SharingGroup } from "@/components/settings/SharingGroup";
import { SsoSignInButton } from "@/components/SsoProviderMark";
import { TotpSetupHint } from "@/components/TotpSetupHint";
import { UserAvatar } from "@/components/UserAvatar";
import { Button } from "@/components/ui/button";
import {
  deletePasskey,
  deleteProfileAvatar,
  deleteUser,
  disableTotp,
  fetchRecoveryCodeCount,
  elevate,
  endElevate,
  isApiError,
  listOidcIdentities,
  listOidcProviders,
  listPasskeys,
  passkeyElevateBegin,
  passkeyElevateFinish,
  passkeyRegisterBegin,
  passkeyRegisterFinish,
  regenerateRecoveryCodes,
  patchProfile,
  requestEmailVerification,
  setPassword,
  totpEnrollBegin,
  totpEnrollFinish,
  uploadProfileAvatar,
  type AuthSession,
  type LinkedIdentity,
  type ListedPasskey,
  type OidcProvider,
} from "@/lib/api";
import { assertPasskey, createPasskey, passkeysSupported } from "@/lib/webauthn";
import { emailProblemWords } from "@/lib/deliveries";
import { isOptionalEmailValid } from "@/lib/email";
import { announceOnReturn } from "@/lib/sessionSync";
import { minutesUntil } from "@/lib/settingsPages";
import { STEP_UP_PROBLEMS, type StepUpProblem } from "@/lib/stepUp";
import { userDisplayLabel } from "@/lib/userLabel";
import { useStoredDraft } from "@/lib/hooks";
import { CLOCK_MS, useNow } from "@/components/settings/useNow";

/** How a role reads under the person's name. */
const ROLE_LINES: Record<string, string> = {
  owner: "Owner of this library",
  administrator: "Administrator of this library",
  member: "Member of this library",
  operator: "Operator of this library",
};

/**
 * What a provider's identity is called: the name the server gives it, else
 * its id.
 *
 * @param identity - The linked identity.
 * @param providers - The providers offered at sign-in.
 */
function providerName(identity: LinkedIdentity, providers: OidcProvider[]): string {
  const id = identity.provider.replace(/^oidc:/, "");
  return providers.find((p) => p.id === id)?.name.trim() || id;
}

/**
 * Settings, Your account: the profile, how the person signs in, operator
 * access for an Owner, and deleting the account.
 *
 * While someone else is acted as, only their profile shows, read-only: how
 * they sign in is theirs.
 *
 * @param props - The session, when operator access ends, and what to do
 *   after the session or the account changed. `stepUpProblem` says why an
 *   operator sign-in through an identity provider was refused, if one just was.
 */
export function AccountPage({
  session,
  elevatedUntil,
  stepUpProblem = null,
  onSessionChange,
  onDeleted,
}: {
  session: AuthSession | null;
  elevatedUntil: string | null;
  stepUpProblem?: StepUpProblem | null;
  onSessionChange?: () => void | Promise<void>;
  onDeleted?: () => void | Promise<void>;
}) {
  const user = session?.user;
  const isOperatorOnly = session?.role === "operator" && !user;
  const isImpersonating = Boolean(session?.impersonating);
  const canElevate = session?.role === "owner" && !session.impersonating && !session.elevated;
  const showElevationControls =
    (session?.role === "owner" && !session.impersonating) ||
    (session?.elevated === true && !session.impersonating);
  const [password, setPasswordValue] = useState("");
  const [passwordConfirm, setPasswordConfirm] = useState("");
  const [currentPassword, setCurrentPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(
    stepUpProblem ? STEP_UP_PROBLEMS[stepUpProblem] : null,
  );
  const [notice, setNotice] = useState<string | null>(null);
  const [elevatePassword, setElevatePassword] = useState("");
  const [elevateBusy, setElevateBusy] = useState(false);
  const [deleteConfirm, setDeleteConfirm] = useState("");
  const [passkeys, setPasskeys] = useState<ListedPasskey[]>([]);
  const [passkeyName, setPasskeyName] = useState("");
  const [totpEnabled, setTotpEnabled] = useStoredDraft(Boolean(session?.second_factor?.totp));
  const [totpEnroll, setTotpEnroll] = useState<{
    secret: string;
    otpauth_url: string;
    qr_svg: string;
  } | null>(null);
  const [totpCode, setTotpCode] = useState("");
  const [recoveryRemaining, setRecoveryRemaining] = useState<number | null>(null);
  const [shownCodes, setShownCodes] = useState<string[] | null>(null);
  const [identities, setIdentities] = useState<LinkedIdentity[]>([]);
  const [oidcProviders, setOidcProviders] = useState<OidcProvider[]>([]);
  // Each has its own Save, so saving one keeps what is typed in the other.
  const [displayName, setDisplayName] = useStoredDraft(user?.display_name ?? "");
  const [email, setEmail] = useStoredDraft(user?.email ?? "");
  const [avatarKey, setAvatarKey] = useState(0);
  const [pickerOpen, setPickerOpen] = useState(false);
  const now = useNow(CLOCK_MS);
  const canEditProfile = Boolean(user) && !isImpersonating;

  useEffect(() => {
    if (!user?.id || isImpersonating) return;
    let cancelled = false;
    void (async () => {
      try {
        const [keys, ids, oidc, remaining] = await Promise.all([
          listPasskeys(),
          listOidcIdentities(),
          listOidcProviders(),
          fetchRecoveryCodeCount().catch(() => null),
        ]);
        if (cancelled) return;
        setPasskeys(keys);
        setRecoveryRemaining(remaining);
        setIdentities(ids);
        setOidcProviders(oidc.providers);
      } catch {
        if (!cancelled) {
          setPasskeys([]);
          setIdentities([]);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [user?.id, isImpersonating]);

  async function onChangePassword(e: FormEvent) {
    e.preventDefault();
    setError(null);
    setNotice(null);
    if (password.length < 8) {
      setError("Password must be at least 8 characters.");
      return;
    }
    if (password !== passwordConfirm) {
      setError("Passwords do not match.");
      return;
    }
    const needsCurrent = Boolean(user?.has_password);
    if (needsCurrent && !currentPassword) {
      setError("Enter your current password to change it.");
      return;
    }
    setBusy(true);
    try {
      const res = await setPassword({
        password,
        current_password: needsCurrent ? currentPassword : undefined,
      });
      setPasswordValue("");
      setPasswordConfirm("");
      setCurrentPassword("");
      setNotice(
        res.revoked_sessions > 0
          ? `Password updated. ${res.revoked_sessions} other session(s) were signed out.`
          : "Password updated.",
      );
      await onSessionChange?.();
    } catch (err) {
      if (!needsCurrent && isApiError(err) && err.status === 401) {
        setError("To set a first password, sign out, sign in again, and set it within 15 minutes.");
      } else {
        setError(err instanceof Error ? err.message : "Failed to update password");
      }
    } finally {
      setBusy(false);
    }
  }

  async function onDeleteAccount() {
    if (!user) return;
    if (deleteConfirm.trim().toLowerCase() !== "delete") {
      setError('Type "delete" to confirm account deletion.');
      return;
    }
    if (
      !window.confirm(
        "Permanently delete your Bookclerk account? Acquired books stay on the host; your wishlist, sessions, and store links are removed.",
      )
    ) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await deleteUser(user.id);
      await onDeleted?.();
    } catch (err) {
      if (isApiError(err) && err.status === 409) {
        setError("Cannot delete the last active owner.");
      } else {
        setError(err instanceof Error ? err.message : "Failed to delete account");
      }
      setBusy(false);
    }
  }

  async function onElevate(e: FormEvent) {
    e.preventDefault();
    setElevateBusy(true);
    setError(null);
    try {
      await elevate(elevatePassword);
      setElevatePassword("");
      await onSessionChange?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Elevation failed");
    } finally {
      setElevateBusy(false);
    }
  }

  async function onEndElevate() {
    setElevateBusy(true);
    setError(null);
    try {
      await endElevate();
      await onSessionChange?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to end elevation");
    } finally {
      setElevateBusy(false);
    }
  }

  /** Rereads how many recovery codes are left, after a second factor changed. */
  async function refreshRecoveryCount() {
    const remaining = await fetchRecoveryCodeCount().catch(() => null);
    setRecoveryRemaining(remaining);
    // Codes still on screen went with the last second factor.
    if (remaining === 0) setShownCodes(null);
  }

  /** Shows a set of codes a first second factor brought, if any. */
  function showCodes(codes: string[] | undefined) {
    if (codes && codes.length > 0) setShownCodes(codes);
  }

  async function onRegenerateRecoveryCodes() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      setShownCodes(await regenerateRecoveryCodes(currentPassword || undefined));
      await refreshRecoveryCount();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not make new recovery codes");
    } finally {
      setBusy(false);
    }
  }

  async function onRegisterPasskey() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const begin = await passkeyRegisterBegin(
        passkeys.length > 0 ? currentPassword || undefined : undefined,
      );
      const result = await createPasskey(begin);
      showCodes(
        await passkeyRegisterFinish({
          ...result,
          name: passkeyName.trim() || undefined,
        }),
      );
      const [keys] = await Promise.all([
        listPasskeys(),
        onSessionChange?.(),
        refreshRecoveryCount(),
      ]);
      setPasskeys(keys);
      setPasskeyName("");
      setNotice("Passkey registered. You can use it to sign in if SSO is unavailable.");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Passkey registration failed");
    } finally {
      setBusy(false);
    }
  }

  async function onDeletePasskey(id: number) {
    setBusy(true);
    setError(null);
    try {
      await deletePasskey(id, currentPassword || undefined);
      const [keys] = await Promise.all([
        listPasskeys(),
        onSessionChange?.(),
        refreshRecoveryCount(),
      ]);
      setPasskeys(keys);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to remove passkey");
    } finally {
      setBusy(false);
    }
  }

  async function onElevatePasskey() {
    setElevateBusy(true);
    setError(null);
    try {
      const begin = await passkeyElevateBegin();
      const result = await assertPasskey(begin);
      await passkeyElevateFinish(result);
      await onSessionChange?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Passkey elevation failed");
    } finally {
      setElevateBusy(false);
    }
  }

  async function onBeginTotp() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const begin = await totpEnrollBegin(currentPassword || undefined);
      setTotpEnroll(begin);
      setTotpCode("");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to start authenticator setup");
    } finally {
      setBusy(false);
    }
  }

  async function onConfirmTotp(e: FormEvent) {
    e.preventDefault();
    if (!totpEnroll) return;
    setBusy(true);
    setError(null);
    try {
      showCodes(await totpEnrollFinish(totpCode.trim()));
      await refreshRecoveryCount();
      setTotpEnroll(null);
      setTotpCode("");
      setTotpEnabled(true);
      setNotice("Authenticator app enabled. You will need a code when signing in with a password.");
      await onSessionChange?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Invalid authenticator code");
    } finally {
      setBusy(false);
    }
  }

  async function onDisableTotp() {
    setBusy(true);
    setError(null);
    try {
      await disableTotp(currentPassword || undefined);
      await refreshRecoveryCount();
      setTotpEnabled(false);
      setTotpEnroll(null);
      setNotice("Authenticator app disabled.");
      await onSessionChange?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to disable authenticator");
    } finally {
      setBusy(false);
    }
  }

  /** Saves one part of the profile and says so. */
  async function saveProfile(
    event: FormEvent,
    change: { display_name: string } | { email: string },
    saved: string,
  ) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await patchProfile(change);
      await onSessionChange?.();
      setNotice(saved);
    } catch (err) {
      setError(isApiError(err) ? err.message : "Could not save your profile");
    } finally {
      setBusy(false);
    }
  }

  async function sendVerification() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await requestEmailVerification();
      setNotice("Check your inbox for a link that verifies this address.");
    } catch (err) {
      setError(isApiError(err) ? err.message : "Could not send a verification link");
    } finally {
      setBusy(false);
    }
  }

  async function onPickAvatar(file: File | undefined) {
    if (!file || !canEditProfile) return;
    if (file.size > 1_500_000) {
      setError("Choose an image smaller than 1.5 MB.");
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await uploadProfileAvatar(file);
      setAvatarKey(Date.now());
      await onSessionChange?.();
      setNotice("Profile picture updated.");
    } catch (err) {
      setError(isApiError(err) ? err.message : "Failed to update profile picture");
    } finally {
      setBusy(false);
    }
  }

  async function onSelectAvatarSource(source: string) {
    if (!canEditProfile) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await patchProfile({ avatar_source: source });
      await onSessionChange?.();
    } catch (err) {
      setError(isApiError(err) ? err.message : "Failed to update profile picture");
    } finally {
      setBusy(false);
    }
  }

  async function onRemoveAvatar() {
    if (!canEditProfile) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await deleteProfileAvatar();
      setAvatarKey(Date.now());
      await onSessionChange?.();
      setNotice("Profile picture removed.");
    } catch (err) {
      setError(isApiError(err) ? err.message : "Failed to remove profile picture");
    } finally {
      setBusy(false);
    }
  }

  const oidcIdentities = identities.filter((i) => i.provider.startsWith("oidc:"));
  const linkedProviderIds = new Set(oidcIdentities.map((i) => i.provider.replace(/^oidc:/, "")));
  const elevateProviders = oidcProviders.filter(
    (p) => p.can_step_up && linkedProviderIds.has(p.id),
  );
  const showPasskeyBanner = Boolean(user) && oidcIdentities.length > 0 && passkeys.length === 0;
  const canUsePasskeys = passkeysSupported();
  const hasPassword = session?.user?.has_password === true;
  const profileLabel = isOperatorOnly
    ? "Operator"
    : userDisplayLabel({
        display_name: displayName || user?.display_name,
        email: email || user?.email,
        login_name: user?.login_name,
      });

  const roleLine =
    ROLE_LINES[session?.elevated && user ? "owner" : (session?.role ?? "")] ?? "Signed in";
  const storedName = user?.display_name?.trim() ?? "";
  const storedEmail = user?.email?.trim() ?? "";
  const mustEnroll = Boolean(
    user && session?.second_factor?.required && !session.second_factor.enrolled,
  );
  const minutes = minutesUntil(elevatedUntil, now);
  // Changing the password always needs it; changing a passkey, the
  // authenticator or the codes does once the sign-in is 15 minutes old.
  const currentPasswordField = (always: boolean) =>
    hasPassword ? (
      <Fields>
        <Field
          label="Current password"
          hint={always ? undefined : "Needed when you signed in more than 15 minutes ago."}
          type="password"
          autoComplete="current-password"
          value={currentPassword}
          onChange={(e) => setCurrentPassword(e.target.value)}
          disabled={busy}
        />
      </Fields>
    ) : null;

  return (
    <>
      <SettingsTitle title="Your account" />
      <PageMessages error={error} notice={notice} />

      <div className="flex flex-wrap items-center gap-x-4.5 gap-y-3">
        <UserAvatar
          userId={user?.id}
          label={profileLabel}
          hasAvatar={user?.has_avatar}
          avatarSource={user?.avatar_source}
          gravatarHash={user?.gravatar_hash}
          ssoPictures={user?.sso_pictures}
          cacheKey={avatarKey}
          className="h-19 w-19 text-3xl"
        />
        <div className="min-w-0 flex-1 basis-56">
          <p className="truncate font-display text-[1.375rem]/7 font-semibold text-ink">
            {profileLabel}
          </p>
          <p className="text-ink/70">
            {isOperatorOnly ? "Signed in with the operator token" : roleLine}
          </p>
        </div>
        {canEditProfile ? (
          <Button
            type="button"
            variant="secondary"
            disabled={busy}
            onClick={() => setPickerOpen(true)}
          >
            Change picture
          </Button>
        ) : null}
      </div>

      {mustEnroll ? (
        <Note tone="warn">
          This library asks for a passkey or an authenticator app. Add one under How you sign in to
          keep using it.
        </Note>
      ) : null}
      {session?.role === "owner" && !isImpersonating ? (
        <RecoveryCopyReminder canSave={false} />
      ) : null}

      {user ? (
        <Group title="Profile">
          {canEditProfile ? (
            <Row label="Name" id="name" value={storedName || "Not set"}>
              <form
                className="flex flex-col gap-3.5"
                onSubmit={(e) =>
                  void saveProfile(e, { display_name: displayName.trim() }, "Name saved.")
                }
              >
                <Fields>
                  <Field
                    label="Name"
                    value={displayName}
                    maxLength={80}
                    autoComplete="nickname"
                    onChange={(e) => setDisplayName(e.target.value)}
                    disabled={busy}
                  />
                </Fields>
                <Actions>
                  <Button
                    type="submit"
                    variant="secondary"
                    disabled={busy || displayName.trim() === storedName}
                  >
                    Save
                  </Button>
                </Actions>
              </form>
            </Row>
          ) : (
            <Row label="Name" value={storedName || "Not set"} />
          )}
          {user.login_name?.trim() ? (
            <Row label="Sign-in name" value={user.login_name.trim()} />
          ) : null}
          {canEditProfile ? (
            <Row
              label="Email"
              id="email"
              sub={emailProblemWords(user.email_problem)}
              value={
                storedEmail
                  ? `${storedEmail}, ${user.email_verified ? "verified" : "not verified"}`
                  : "Not set"
              }
            >
              <form
                className="flex flex-col gap-3.5"
                onSubmit={(e) => void saveProfile(e, { email: email.trim() }, "Email saved.")}
              >
                <Fields>
                  <Field
                    label="Email"
                    type="email"
                    autoComplete="email"
                    placeholder="you@example.com"
                    value={email}
                    aria-invalid={!isOptionalEmailValid(email)}
                    onChange={(e) => setEmail(e.target.value)}
                    disabled={busy}
                  />
                </Fields>
                <Actions>
                  <Button
                    type="submit"
                    variant="secondary"
                    disabled={busy || email.trim() === storedEmail || !isOptionalEmailValid(email)}
                  >
                    Save
                  </Button>
                  {storedEmail && !user.email_verified ? (
                    <Button
                      type="button"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void sendVerification()}
                    >
                      Send verification link
                    </Button>
                  ) : null}
                </Actions>
              </form>
            </Row>
          ) : (
            <Row label="Email" value={storedEmail || "Not set"} />
          )}
        </Group>
      ) : (
        <Note>
          The operator token has no account of its own. Sign in as an Owner, Administrator or Member
          to have a name, a picture and a password.
        </Note>
      )}

      {user && !isImpersonating ? <SharingGroup whose="me" /> : null}
      {user && !isImpersonating ? <EngagementGroup /> : null}

      {user && !isImpersonating ? (
        <Group title="How you sign in">
          <Row label="Password" id="password" value={hasPassword ? "Set" : "Not set"}>
            <form className="flex flex-col gap-3.5" onSubmit={(e) => void onChangePassword(e)}>
              {currentPasswordField(true)}
              <Fields>
                <Field
                  label="New password"
                  type="password"
                  autoComplete="new-password"
                  value={password}
                  onChange={(e) => setPasswordValue(e.target.value)}
                  disabled={busy}
                />
                <Field
                  label="New password again"
                  type="password"
                  autoComplete="new-password"
                  value={passwordConfirm}
                  onChange={(e) => setPasswordConfirm(e.target.value)}
                  disabled={busy}
                />
              </Fields>
              <Actions>
                <Button type="submit" variant="secondary" disabled={busy || !password}>
                  {hasPassword ? "Change password" : "Set a password"}
                </Button>
              </Actions>
            </form>
          </Row>
          <Row
            label="Passkeys"
            id="passkeys"
            value={passkeys.length === 0 ? "None" : String(passkeys.length)}
            defaultOpen={mustEnroll}
          >
            {showPasskeyBanner ? (
              <p className="text-ink/70">
                Another account signs you in here. Add a passkey so you can still sign in when that
                service is down.
              </p>
            ) : null}
            {passkeys.length > 0 ? (
              <ul className="divide-y divide-ink/10">
                {passkeys.map((pk) => (
                  <li key={pk.id} className="flex items-center justify-between gap-3 py-2">
                    <span className="min-w-0">
                      <span className="block truncate font-semibold text-ink">
                        {pk.name?.trim() || "Passkey"}
                      </span>
                      <span className="block truncate font-mono text-sm text-ink/70">
                        {pk.credential_id.slice(0, 16)}…
                      </span>
                    </span>
                    <Button
                      type="button"
                      variant="ghost"
                      disabled={busy}
                      aria-label={`Remove ${pk.name?.trim() || "passkey"}`}
                      onClick={() => void onDeletePasskey(pk.id)}
                    >
                      Remove
                    </Button>
                  </li>
                ))}
              </ul>
            ) : null}
            {passkeys.length > 0 ? currentPasswordField(false) : null}
            <Fields>
              <Field
                label="Name for a new passkey"
                value={passkeyName}
                onChange={(e) => setPasskeyName(e.target.value)}
                maxLength={80}
                placeholder="Phone, security key"
                disabled={busy}
              />
            </Fields>
            <Actions>
              <Button
                type="button"
                variant="secondary"
                disabled={busy || !canUsePasskeys}
                title={canUsePasskeys ? undefined : "This browser does not support passkeys"}
                onClick={() => void onRegisterPasskey()}
              >
                Add a passkey
              </Button>
            </Actions>
          </Row>
          <Row
            label="Authenticator app"
            id="authenticator"
            value={totpEnabled ? "On" : "Off"}
            defaultOpen={mustEnroll}
          >
            <p className="text-ink/70">
              A code asked for after your password. A passkey does not need it.
            </p>
            {totpEnroll ? (
              <form className="flex flex-col gap-3.5" onSubmit={(e) => void onConfirmTotp(e)}>
                <TotpSetupHint
                  secret={totpEnroll.secret}
                  otpauthUrl={totpEnroll.otpauth_url}
                  qrSvg={totpEnroll.qr_svg}
                />
                <Fields>
                  <Field
                    label="Authenticator code"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    value={totpCode}
                    onChange={(e) => setTotpCode(e.target.value)}
                    maxLength={8}
                    disabled={busy}
                  />
                </Fields>
                <Actions>
                  <Button type="submit" disabled={busy || totpCode.trim().length < 6}>
                    Confirm
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => {
                      setTotpEnroll(null);
                      setTotpCode("");
                    }}
                  >
                    Cancel
                  </Button>
                </Actions>
              </form>
            ) : (
              <>
                {currentPasswordField(false)}
                <Actions>
                  <Button
                    type="button"
                    variant={totpEnabled ? "ghost" : "secondary"}
                    disabled={busy}
                    onClick={() => void (totpEnabled ? onDisableTotp() : onBeginTotp())}
                  >
                    {totpEnabled ? "Turn off" : "Set up"}
                  </Button>
                </Actions>
              </>
            )}
          </Row>
          {shownCodes ? (
            <div className="py-4">
              <h3 className="pb-2 font-semibold text-ink">Your new recovery codes</h3>
              <RecoveryCodesList codes={shownCodes} onDone={() => setShownCodes(null)} />
            </div>
          ) : totpEnabled || passkeys.length > 0 ? (
            <Row
              label="Recovery codes"
              id="recovery-codes"
              value={
                recoveryRemaining === null ? "Could not be read" : `${recoveryRemaining} of 10 left`
              }
            >
              <p className="text-ink/70">
                {recoveryRemaining === 0
                  ? "You have none left. Make new codes and keep them somewhere safe."
                  : "Each code works once, when you have lost your passkeys and authenticator. New codes replace the old ones."}
              </p>
              {currentPasswordField(false)}
              <Actions>
                <Button
                  type="button"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => void onRegenerateRecoveryCodes()}
                >
                  Make new codes
                </Button>
              </Actions>
            </Row>
          ) : null}
          {oidcIdentities.map((identity) => (
            <Row
              key={`${identity.provider}:${identity.external_user_id}`}
              label={providerName(identity, oidcProviders)}
              sub={identity.label?.trim() || undefined}
              value="Connected"
            />
          ))}
        </Group>
      ) : null}

      {user && showElevationControls ? (
        <Group title="Operator access">
          <Row
            label="Change settings and plugins"
            id="operator-access"
            value={
              session?.elevated
                ? minutes === null
                  ? "On"
                  : `On for ${minutes} ${minutes === 1 ? "minute" : "minutes"}`
                : "Off"
            }
          >
            <p className="max-w-[75ch] text-ink/70">
              Unlocks the Server pages and acting as a patron, on this device and for a short time.
              Your role stays the same.
            </p>
            {session?.elevated ? (
              <Actions>
                <Button
                  type="button"
                  variant="secondary"
                  disabled={elevateBusy}
                  onClick={() => void onEndElevate()}
                >
                  End now
                </Button>
              </Actions>
            ) : canElevate ? (
              <>
                {elevateProviders.length > 0 || passkeys.length > 0 ? (
                  <Actions>
                    {passkeys.length > 0 ? (
                      <Button
                        type="button"
                        variant="secondary"
                        disabled={elevateBusy || !canUsePasskeys}
                        title={
                          canUsePasskeys
                            ? undefined
                            : "This browser does not support passkeys. Confirm your password instead"
                        }
                        onClick={() => void onElevatePasskey()}
                      >
                        <Fingerprint className="h-4 w-4" aria-hidden />
                        Turn on with a passkey
                      </Button>
                    ) : null}
                    {elevateProviders.map((p) => (
                      <SsoSignInButton
                        key={p.id}
                        preset={p.preset}
                        name={p.name}
                        disabled={elevateBusy}
                        onClick={() => {
                          announceOnReturn("elevation");
                          window.location.href = `/api/auth/oidc/elevate?provider=${encodeURIComponent(p.id)}`;
                        }}
                      />
                    ))}
                  </Actions>
                ) : null}
                {hasPassword ? (
                  <form
                    // The public demo's banner finds the form by this to fill in its password.
                    data-form="operator-access"
                    className="flex flex-col gap-3.5"
                    onSubmit={(e) => void onElevate(e)}
                  >
                    <Fields>
                      <Field
                        label="Confirm your password"
                        type="password"
                        value={elevatePassword}
                        onChange={(e) => setElevatePassword(e.target.value)}
                        autoComplete="current-password"
                        disabled={elevateBusy}
                      />
                    </Fields>
                    <Actions>
                      <Button
                        type="submit"
                        variant="secondary"
                        disabled={elevateBusy || !elevatePassword}
                      >
                        Turn on
                      </Button>
                    </Actions>
                  </form>
                ) : elevateProviders.length === 0 && passkeys.length === 0 ? (
                  <p className="text-ink/70">
                    Set a password or add a passkey first, or sign in with the operator token on the
                    server itself.
                  </p>
                ) : null}
              </>
            ) : null}
          </Row>
        </Group>
      ) : null}

      {user && !isImpersonating ? (
        <Group label="Delete my account">
          <Row label="Delete my account" id="delete" danger>
            <p className="text-ink/70">
              Removes your wishlist, store accounts and devices. Books already in the library stay.
            </p>
            <Fields>
              <Field
                label="Type delete to confirm"
                value={deleteConfirm}
                onChange={(e) => setDeleteConfirm(e.target.value)}
                disabled={busy}
                autoComplete="off"
              />
            </Fields>
            <Actions>
              <Button
                type="button"
                variant="danger"
                disabled={busy || deleteConfirm.trim().toLowerCase() !== "delete"}
                onClick={() => void onDeleteAccount()}
              >
                Delete my account
              </Button>
            </Actions>
          </Row>
        </Group>
      ) : null}

      {user && canEditProfile ? (
        <AvatarPickerDialog
          open={pickerOpen}
          onOpenChange={setPickerOpen}
          userId={user.id}
          label={profileLabel}
          fields={{
            has_avatar: user.has_avatar,
            avatar_source: user.avatar_source,
            gravatar_hash: user.gravatar_hash,
            sso_pictures: user.sso_pictures,
          }}
          cacheKey={avatarKey}
          busy={busy}
          onSelectSource={onSelectAvatarSource}
          onUpload={(file) => void onPickAvatar(file)}
          onRemoveUpload={() => void onRemoveAvatar()}
        />
      ) : null}
    </>
  );
}
