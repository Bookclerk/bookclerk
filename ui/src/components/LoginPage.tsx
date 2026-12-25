import { useEffect, useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  authMe,
  fetchSigninMethods,
  isApiError,
  login,
  passkeyLoginBegin,
  passkeyLoginFinish,
  passwordLogin,
  passwordResetAvailable,
  portalLoginIntegration,
  portalRedeem,
  requestPasswordReset,
  totpLogin,
  type AuthSession,
  type OidcProvider,
} from "@/lib/api";
import { KeyRound } from "lucide-react";
import { SsoSignInButton } from "@/components/SsoProviderMark";
import { ThemePreferenceControl } from "@/components/ThemeProvider";
import { useTheme } from "@/components/useTheme";
import { dropTicketUnlessInvitePath, invitationAddress, isInvitePath } from "@/lib/routes";
import { announceOnReturn } from "@/lib/sessionSync";
import { assertPasskey, passkeysSupported } from "@/lib/webauthn";

function ssoErrorMessage(code: string | null): string | null {
  switch (code) {
    case "denied":
      return "Sign-in was cancelled or denied by the identity provider.";
    case "expired":
      return "Sign-in expired. Try again.";
    case "nonce":
      return "Sign-in could not be verified. Try again.";
    case "no_role":
      return "Your account is not allowed to use this sign-in method.";
    case "conflict":
      return "This identity is already linked to another user.";
    case "disabled":
      return "This account is disabled.";
    case "mismatch":
      return "The identity provider account did not match this user.";
    default:
      return code ? "Sign-in failed." : null;
  }
}

/** Claim tickets are honored only on `/invite?ticket=`, never on `/discover`. */
function inviteTicket(): string {
  if (!isInvitePath()) return "";
  return new URLSearchParams(window.location.search).get("ticket") ?? "";
}

/** Prefer a real login error; branded empty 401s used to say "operator token". */
function loginFailureMessage(err: unknown, fallback: string): string {
  if (!(err instanceof Error) || !err.message.trim()) return fallback;
  const message = err.message.trim();
  if (/operator token/i.test(message)) return fallback;
  return message;
}

/**
 * Unauthenticated entry: passkey or password, single sign-on and integration
 * buttons, and invitations (by their link, or the link pasted here).
 *
 * Operator-token paste is offered only before an Owner exists. Tray handoff
 * still signs the operator in without this form.
 *
 * @param props - `onSuccess` is called with the new session after successful
 *   sign-in; `notice` says why the visitor was signed out, when they did not
 *   do it themselves.
 */
export function LoginPage({
  onSuccess,
  notice,
}: {
  onSuccess: (session: AuthSession) => void;
  notice?: string | null;
}) {
  const [ticket] = useState(() => {
    dropTicketUnlessInvitePath();
    return inviteTicket();
  });
  const claimMode = Boolean(ticket.trim());
  const [claimPassword, setClaimPassword] = useState("");
  const [claimPasswordConfirm, setClaimPasswordConfirm] = useState("");
  const [token, setToken] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [totpChallengeId, setTotpChallengeId] = useState<string | null>(null);
  const [totpCode, setTotpCode] = useState("");
  const [integrationId, setIntegrationId] = useState<string | null>(null);
  const [integrationUser, setIntegrationUser] = useState("");
  const [integrationPassword, setIntegrationPassword] = useState("");
  const [error, setError] = useState<string | null>(() =>
    ssoErrorMessage(new URLSearchParams(window.location.search).get("sso_error")),
  );
  const [busy, setBusy] = useState(false);
  const [operatorToken, setOperatorToken] = useState(false);
  const [oidc, setOidc] = useState<OidcProvider[]>([]);
  const [integrations, setIntegrations] = useState<{ id: string; name: string }[]>([]);
  // "Forgot password": offered only once account mail can deliver a link.
  const [resetAvailable, setResetAvailable] = useState(false);
  const [forgotOpen, setForgotOpen] = useState(false);
  const [forgotEmail, setForgotEmail] = useState("");
  const [forgotSent, setForgotSent] = useState(false);
  // "I have an invitation": the pasted link, or null while closed.
  const [invitation, setInvitation] = useState<string | null>(null);
  // A passkey sign-in with no username did not work: say when one helps.
  const [passkeyHint, setPasskeyHint] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const methods = await fetchSigninMethods();
        if (cancelled) return;
        setOperatorToken(methods.operator_token);
        setOidc(methods.oidc);
        setIntegrations(methods.integrations);
      } catch {
        if (!cancelled) {
          setOperatorToken(false);
          setOidc([]);
          setIntegrations([]);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    void passwordResetAvailable()
      .then((available) => {
        if (!cancelled) setResetAvailable(available);
      })
      .catch(() => {
        if (!cancelled) setResetAvailable(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function finishPortal() {
    const session = await authMe();
    if (!session.authenticated) {
      throw new Error("Signed in but session was not established.");
    }
    onSuccess(session);
  }

  async function onOperatorSubmit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const session = await login(token.trim());
      onSuccess(session);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Invalid operator token.");
    } finally {
      setBusy(false);
    }
  }

  async function onClaimSubmit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const nextPassword = claimPassword.trim();
    const confirm = claimPasswordConfirm.trim();
    if (nextPassword && nextPassword !== confirm) {
      setError("Passwords do not match.");
      setBusy(false);
      return;
    }
    try {
      await portalRedeem(ticket.trim(), nextPassword || undefined);
      await finishPortal();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Invalid or expired ticket.");
    } finally {
      setBusy(false);
    }
  }

  async function onPasswordSubmit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      if (totpChallengeId) {
        await totpLogin(totpChallengeId, totpCode.trim());
        await finishPortal();
        return;
      }
      const result = await passwordLogin(username.trim(), password);
      if (result.mfa?.method === "totp" && result.mfa.challenge_id) {
        setTotpChallengeId(result.mfa.challenge_id);
        setTotpCode("");
        return;
      }
      await finishPortal();
    } catch (err) {
      setError(
        loginFailureMessage(
          err,
          totpChallengeId ? "Invalid authenticator code." : "Invalid login or password.",
        ),
      );
    } finally {
      setBusy(false);
    }
  }

  function onInvitationSubmit(e: FormEvent) {
    e.preventDefault();
    const address = invitationAddress(invitation ?? "");
    if (!address) {
      setError("That is not an invitation link. Paste the whole link you were sent.");
      return;
    }
    window.location.assign(address);
  }

  async function onPasskeySubmit() {
    // Without a username the browser offers its own passkeys for this site.
    const named = username.trim();
    setBusy(true);
    setError(null);
    setPasskeyHint(false);
    try {
      const begin = await passkeyLoginBegin(named || undefined);
      const assertion = await assertPasskey(begin);
      await passkeyLoginFinish(assertion);
      await finishPortal();
    } catch (err) {
      if (!named) setPasskeyHint(true);
      setError(
        !named && isApiError(err) && err.status === 401
          ? "This library does not know that passkey."
          : err instanceof Error
            ? err.message
            : "Passkey sign-in failed.",
      );
    } finally {
      setBusy(false);
    }
  }

  async function onForgotSubmit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await requestPasswordReset(forgotEmail.trim());
      setForgotSent(true);
    } catch (err) {
      setError(
        isApiError(err) && err.status === 429
          ? "Too many attempts from this device. Wait a few minutes, then try again."
          : isApiError(err) && err.status === 409
            ? "Password reset by email is not set up. Ask an administrator to reset your password."
            : isApiError(err) && err.status === 400
              ? "Enter a valid email address."
              : "The library did not answer. Check your connection and try again.",
      );
    } finally {
      setBusy(false);
    }
  }

  async function onIntegrationSubmit(e: FormEvent) {
    e.preventDefault();
    if (!integrationId) return;
    setBusy(true);
    setError(null);
    try {
      await portalLoginIntegration({
        provider: integrationId,
        username: integrationUser.trim(),
        password: integrationPassword,
      });
      await finishPortal();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Sign-in failed.");
    } finally {
      setBusy(false);
    }
  }

  const otherMethods = oidc.length > 0 || integrations.length > 0;
  const canUsePasskeys = passkeysSupported();
  const { preference: themePref, setPreference: setThemePreference } = useTheme();

  return (
    <div className="grid min-h-full place-content-center justify-items-center gap-6 px-4 py-8 grid-cols-[minmax(0,28rem)] short:grid-cols-[14rem_minmax(0,28rem)] short:grid-rows-[auto_1fr] short:gap-x-10 short:py-5">
      <header className="max-w-sm text-center short:pt-4">
        <img src="/bookclerk-mark.svg" alt="" className="mx-auto h-20 w-20 short:h-14 short:w-14" />
        <p className="mt-2 font-display text-lg font-semibold text-ink/70">Bookclerk</p>
        <h1 className="mt-1 font-display text-3xl font-bold tracking-tight text-ink short:text-2xl">
          {claimMode ? "Accept your invitation" : "Welcome to the library"}
        </h1>
        {claimMode || operatorToken ? (
          <p className="mt-2 text-sm text-ink/70">
            {claimMode
              ? "Set a password if this account does not have one yet, then continue."
              : "This server has no Owner yet. Paste the operator token to finish setup, or sign in if you already have an account."}
          </p>
        ) : null}
      </header>

      <main className="w-full short:row-span-2 rounded-2xl bg-card px-5 py-6 shadow-sm ring-1 ring-ink/10 sm:px-7">
        {notice ? (
          <p className="mb-4 text-sm font-medium" role="status">
            {notice}
          </p>
        ) : null}

        {error ? (
          <p className="mb-4 text-sm font-medium text-brick-text" role="alert">
            {error}
          </p>
        ) : null}

        {claimMode ? (
          <form onSubmit={onClaimSubmit}>
            <label className="block text-sm font-semibold" htmlFor="claim-password">
              Password <span className="font-normal text-ink/70">(optional)</span>
            </label>
            <Input
              id="claim-password"
              type="password"
              value={claimPassword}
              onChange={(e) => setClaimPassword(e.target.value)}
              className="mt-1.5"
              autoComplete="new-password"
            />
            <label className="mt-4 block text-sm font-semibold" htmlFor="claim-password-confirm">
              Confirm password
            </label>
            <Input
              id="claim-password-confirm"
              type="password"
              value={claimPasswordConfirm}
              onChange={(e) => setClaimPasswordConfirm(e.target.value)}
              className="mt-1.5"
              autoComplete="new-password"
            />
            <Button type="submit" className="mt-5 w-full" disabled={busy || !ticket.trim()}>
              {busy ? "Redeeming…" : "Continue"}
            </Button>
          </form>
        ) : (
          <>
            {operatorToken ? (
              <form onSubmit={onOperatorSubmit}>
                <label className="block text-sm font-semibold" htmlFor="token">
                  Operator token
                </label>
                <Input
                  id="token"
                  type="password"
                  autoComplete="current-password"
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  className="mt-1.5"
                  placeholder="64-character hex token"
                  required
                />
                <Button type="submit" className="mt-5 w-full" disabled={busy || !token}>
                  {busy ? "Signing in…" : "Open library"}
                </Button>
              </form>
            ) : null}

            <form
              onSubmit={onPasswordSubmit}
              className={operatorToken ? "mt-7 border-t border-ink/10 pt-5" : undefined}
            >
              {operatorToken ? (
                <p className="mb-4 text-xs font-semibold uppercase tracking-wide text-ink/70">
                  Already have an account
                </p>
              ) : null}
              <label className="block text-sm font-semibold" htmlFor="local-login">
                Username
              </label>
              <Input
                id="local-login"
                autoComplete="username"
                value={username}
                onChange={(e) => {
                  setUsername(e.target.value);
                  setPasskeyHint(false);
                }}
                className="mt-1.5"
                aria-describedby={passkeyHint ? "local-login-hint" : undefined}
                required
              />
              <p id="local-login-hint" className="text-sm text-ink/70" aria-live="polite">
                {passkeyHint
                  ? "If your browser didn't offer your passkey, enter your username first, then use your passkey."
                  : ""}
              </p>
              <Button
                type="button"
                className="mt-4 w-full"
                disabled={busy || !canUsePasskeys}
                title={
                  canUsePasskeys
                    ? undefined
                    : "This browser does not support passkeys: use a password instead"
                }
                onClick={() => void onPasskeySubmit()}
              >
                <KeyRound className="h-4 w-4" aria-hidden />
                Use a passkey
              </Button>
              <p className="my-4 flex items-center gap-3 text-sm text-ink/70 before:h-px before:flex-1 before:bg-ink/10 after:h-px after:flex-1 after:bg-ink/10">
                or
              </p>
              <label className="block text-sm font-semibold" htmlFor="local-password">
                Password
              </label>
              <Input
                id="local-password"
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="mt-1.5"
                required
              />
              {totpChallengeId ? (
                <div className="mt-4 space-y-3 rounded-md border border-ink/10 bg-card-mid p-3">
                  <p className="text-sm text-ink/70">
                    Enter the 6-digit code from your authenticator app.
                  </p>
                  <label className="block text-sm font-semibold" htmlFor="totp-code">
                    Authenticator code
                  </label>
                  <Input
                    id="totp-code"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    value={totpCode}
                    onChange={(e) => setTotpCode(e.target.value)}
                    maxLength={8}
                    className="mt-1.5"
                  />
                </div>
              ) : null}
              <Button
                type="submit"
                variant={totpChallengeId ? "primary" : "secondary"}
                className="mt-5 w-full"
                disabled={
                  busy || (totpChallengeId ? totpCode.trim().length < 6 : !username || !password)
                }
              >
                {busy
                  ? totpChallengeId
                    ? "Verifying…"
                    : "Signing in…"
                  : totpChallengeId
                    ? "Continue"
                    : "Sign in"}
              </Button>
            </form>

            {resetAvailable ? (
              <div className="mt-2">
                {forgotOpen ? (
                  forgotSent ? (
                    <p
                      className="rounded-md border border-ink/10 bg-card-mid p-3 text-sm text-ink/70"
                      role="status"
                    >
                      If an account has that address verified, a reset link is on its way. It works
                      once, for 30 minutes. Check your inbox and spam folder.
                    </p>
                  ) : (
                    <form
                      onSubmit={onForgotSubmit}
                      className="space-y-3 rounded-md border border-ink/10 bg-card-mid p-3"
                    >
                      <p className="text-sm text-ink/70">
                        Enter the email address on your account. The library mails a link that lets
                        you choose a new password.
                      </p>
                      <label className="block text-sm font-semibold" htmlFor="forgot-email">
                        Email address
                      </label>
                      <Input
                        id="forgot-email"
                        type="email"
                        autoComplete="email"
                        value={forgotEmail}
                        onChange={(e) => setForgotEmail(e.target.value)}
                        required
                      />
                      <Button
                        type="submit"
                        className="w-full"
                        disabled={busy || !forgotEmail.trim()}
                      >
                        {busy ? "Sending…" : "Email me a link"}
                      </Button>
                    </form>
                  )
                ) : (
                  <Button
                    type="button"
                    variant="ghost"
                    className="w-full"
                    onClick={() => {
                      setError(null);
                      setForgotOpen(true);
                    }}
                  >
                    Forgot your password?
                  </Button>
                )}
              </div>
            ) : null}

            {otherMethods ? (
              <div className="mt-4 border-t border-ink/10 pt-4">
                <div className="flex flex-col gap-2">
                  {oidc.map((p) => (
                    <SsoSignInButton
                      key={p.id}
                      preset={p.preset}
                      name={p.name}
                      className="w-full"
                      disabled={busy}
                      onClick={() => {
                        announceOnReturn("identity");
                        window.location.href = `/api/auth/oidc/login?provider=${encodeURIComponent(p.id)}`;
                      }}
                    />
                  ))}
                  {integrations.map((p) => (
                    <Button
                      key={p.id}
                      type="button"
                      variant="secondary"
                      className="w-full"
                      disabled={busy}
                      aria-expanded={integrationId === p.id}
                      onClick={() => {
                        setError(null);
                        setIntegrationId((cur) => (cur === p.id ? null : p.id));
                      }}
                    >
                      Continue with {p.name}
                    </Button>
                  ))}
                </div>
                {integrationId ? (
                  <form onSubmit={onIntegrationSubmit} className="mt-4">
                    <label className="block text-sm font-semibold" htmlFor="integration-username">
                      Username
                    </label>
                    <Input
                      id="integration-username"
                      value={integrationUser}
                      onChange={(e) => setIntegrationUser(e.target.value)}
                      className="mt-1.5"
                      autoComplete="username"
                      required
                    />
                    <label
                      className="mt-3 block text-sm font-semibold"
                      htmlFor="integration-password"
                    >
                      Password
                    </label>
                    <Input
                      id="integration-password"
                      type="password"
                      value={integrationPassword}
                      onChange={(e) => setIntegrationPassword(e.target.value)}
                      className="mt-1.5"
                      autoComplete="current-password"
                      required
                    />
                    <Button
                      type="submit"
                      className="mt-4 w-full"
                      disabled={busy || !integrationUser.trim() || !integrationPassword}
                    >
                      {busy ? "Signing in…" : "Sign in"}
                    </Button>
                  </form>
                ) : null}
              </div>
            ) : null}

            <div className={otherMethods ? "mt-2" : "mt-4 border-t border-ink/10 pt-3"}>
              {invitation === null ? (
                <Button
                  type="button"
                  variant="ghost"
                  className="w-full"
                  onClick={() => {
                    setError(null);
                    setInvitation("");
                  }}
                >
                  I have an invitation
                </Button>
              ) : (
                <form
                  onSubmit={onInvitationSubmit}
                  className="space-y-3 rounded-md border border-ink/10 bg-card-mid p-3"
                >
                  <label className="block text-sm font-semibold" htmlFor="invitation-link">
                    Invitation link
                  </label>
                  <Input
                    id="invitation-link"
                    autoComplete="off"
                    autoFocus
                    value={invitation}
                    onChange={(e) => setInvitation(e.target.value)}
                    aria-describedby="invitation-hint"
                    required
                  />
                  <p id="invitation-hint" className="text-sm text-ink/70">
                    Opening the link you were sent does the same.
                  </p>
                  <Button type="submit" className="w-full" disabled={busy || !invitation.trim()}>
                    Continue
                  </Button>
                </form>
              )}
            </div>
          </>
        )}
      </main>
      <footer>
        <ThemePreferenceControl compact value={themePref} onChange={setThemePreference} />
      </footer>
    </div>
  );
}
