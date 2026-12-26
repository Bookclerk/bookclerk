import { useEffect, useRef, useState, type FormEvent } from "react";
import { JoinShell } from "@/components/JoinShell";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  checkPasswordReset,
  finishPasswordReset,
  isApiError,
  passwordResetPasskeyBegin,
  startRecovery,
  type ResetFactor,
} from "@/lib/api";
import { assertPasskey, passkeysSupported } from "@/lib/webauthn";

type Phase =
  | { kind: "checking" }
  /**
   * `recovery`: a recovery code may stand in for `factor`. `delayDays`: the
   * days a recovery without a second factor waits, or `null` when only an
   * administrator completes it.
   */
  | { kind: "form"; factor: ResetFactor; recovery: boolean; delayDays: number | null }
  /** `recovered`: a recovery code was used, so the second factors are gone. */
  | { kind: "done"; recovered: boolean }
  /** A recovery started; `completesAt` is when it completes on its own, if it does. */
  | { kind: "recovery"; completesAt: string | null }
  /** `retry`: the check got no answer, so the same link may be tried again. */
  | { kind: "failed"; message: string; retry: boolean };

/** What a link that does not work says, whatever the reason. */
const INVALID_LINK =
  "This link is invalid or has expired. Ask for a new one from the sign-in page with Forgot password.";

/** What a request that got no answer says. */
const NO_ANSWER = "The library did not answer. Check your connection and try again.";

/**
 * `/reset-password?token=…`: uses a mailed password-reset link. The link is
 * the proof, so the page works without a sign-in. The token is removed from
 * the address bar before the first request, so it is not kept in history.
 *
 * The page checks the link, asks for the account's second factor when it
 * has one (an authenticator code or a passkey) or one of its recovery codes
 * in its place, then sets the new password. Every device is signed out
 * afterwards, so the page ends at sign-in. A patron who lost every second
 * factor and code can start a recovery instead, which an administrator
 * approves or which completes after the library's wait.
 */

/** A recovery code's letters and digits once spaces and hyphens are dropped. */
function recoverySymbols(typed: string): string {
  return typed.replace(/[\s-]/g, "");
}

/**
 * How the patron proves the account: its second factor, one of its
 * recovery codes, or neither (a recovery that waits or needs approval).
 */
type Proof = "factor" | "code" | "lost";

/**
 * A recovery's completion time as the page shows it.
 *
 * @param iso - RFC 3339 time.
 * @returns The date and time in the browser's locale.
 */
function whenText(iso: string): string {
  const at = new Date(iso);
  return Number.isNaN(at.getTime())
    ? iso
    : at.toLocaleString(undefined, { dateStyle: "full", timeStyle: "short" });
}
export function ResetPasswordPage() {
  // Read once, before the effect below takes it out of the address bar,
  // and kept in memory only, for Try again.
  const [token] = useState<string | null>(() =>
    new URLSearchParams(window.location.search).get("token"),
  );
  const [phase, setPhase] = useState<Phase>(() =>
    token
      ? { kind: "checking" }
      : {
          kind: "failed",
          message: "This page needs the link from the email. Open it from the message again.",
          retry: false,
        },
  );
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [code, setCode] = useState("");
  const [proof, setProof] = useState<Proof>("factor");
  const [recoveryCode, setRecoveryCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // One check per page load (StrictMode runs effects twice).
  const checked = useRef(false);

  function check(value: string) {
    void checkPasswordReset(value)
      .then((state) =>
        setPhase({
          kind: "form",
          factor: state.second_factor,
          recovery: state.recovery_code,
          delayDays: state.recovery_delay_days,
        }),
      )
      .catch((err: unknown) => {
        setPhase(
          isApiError(err) && err.status === 400
            ? { kind: "failed", message: INVALID_LINK, retry: false }
            : isApiError(err) && err.status === 429
              ? {
                  kind: "failed",
                  message:
                    "Too many attempts from this device. Wait a few minutes, then try again.",
                  retry: true,
                }
              : { kind: "failed", message: NO_ANSWER, retry: true },
        );
      });
  }

  useEffect(() => {
    if (checked.current) return;
    checked.current = true;
    window.history.replaceState(null, "", window.location.pathname);
    if (token) check(token);
  }, [token]);

  async function onSubmit(e: FormEvent, factor: ResetFactor, chosen: Proof) {
    const recovering = chosen === "code";
    e.preventDefault();
    const value = token;
    if (!value) return;
    if (password.length < 8) {
      setError("Password must be at least 8 characters.");
      return;
    }
    if (password !== confirm) {
      setError("The passwords do not match.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      if (chosen === "lost") {
        const started = await startRecovery(value, password);
        setPhase({ kind: "recovery", completesAt: started.completes_at });
        return;
      }
      if (recovering) {
        await finishPasswordReset({ token: value, password, recovery_code: recoveryCode.trim() });
      } else if (factor === "passkey") {
        const begin = await passwordResetPasskeyBegin(value);
        const passkey = await assertPasskey(begin);
        await finishPasswordReset({ token: value, password, passkey });
      } else if (factor === "totp") {
        await finishPasswordReset({ token: value, password, totp_code: code.trim() });
      } else {
        await finishPasswordReset({ token: value, password });
      }
      setPhase({ kind: "done", recovered: recovering });
    } catch (err) {
      if (isApiError(err) && err.code === "invalid_link") {
        setPhase({ kind: "failed", message: INVALID_LINK, retry: false });
      } else if (isApiError(err) && err.status === 401) {
        setError(
          recovering
            ? "That recovery code is not right, or it was already used. Check it and try again."
            : factor === "passkey"
              ? "That passkey did not confirm this account. Try again."
              : "That code is not right. Enter the current code from your authenticator app.",
        );
      } else if (isApiError(err) && err.status === 429) {
        setError("Too many attempts from this device. Wait a few minutes, then try again.");
      } else if (isApiError(err) && err.status === 400) {
        setError(err.message || "Choose a password of at most 1024 characters.");
      } else if (err instanceof Error && err.name === "NotAllowedError") {
        setError("The passkey prompt was closed. Try again.");
      } else {
        setError(NO_ANSWER);
      }
    } finally {
      setBusy(false);
    }
  }

  const toSignIn = (
    <Button type="button" onClick={() => window.location.assign("/")}>
      Sign in
    </Button>
  );

  if (phase.kind === "checking") {
    return (
      <JoinShell title="Checking your link…" lead="Making sure the reset link still works.">
        <p className="text-sm text-ink/70">One moment.</p>
      </JoinShell>
    );
  }

  if (phase.kind === "failed") {
    return (
      <JoinShell title="Could not reset your password" lead={phase.message}>
        <div className="flex gap-2">
          {phase.retry && token ? (
            <Button
              type="button"
              onClick={() => {
                if (token) {
                  setPhase({ kind: "checking" });
                  check(token);
                }
              }}
            >
              Try again
            </Button>
          ) : null}
          <Button
            type="button"
            variant={phase.retry ? "secondary" : "primary"}
            onClick={() => window.location.assign("/")}
          >
            Open Bookclerk
          </Button>
        </div>
      </JoinShell>
    );
  }

  if (phase.kind === "recovery") {
    return (
      <JoinShell
        title="Recovery started"
        lead={
          phase.completesAt
            ? `Your new password and the removal of your second factor take effect on ${whenText(phase.completesAt)}, unless the recovery is cancelled. An administrator can approve it sooner.`
            : "An administrator must approve the recovery. When they do, your new password takes effect and your second factor is removed."
        }
      >
        <p className="text-sm text-ink/70">
          A notice with a link that cancels it was sent to your email, and another follows each day
          until it completes. Signing in to your account also cancels it.
        </p>
        <div className="flex gap-2">
          <Button type="button" variant="secondary" onClick={() => window.location.assign("/")}>
            Open Bookclerk
          </Button>
        </div>
      </JoinShell>
    );
  }

  if (phase.kind === "done") {
    return (
      <JoinShell
        title="Password changed"
        lead={
          phase.recovered
            ? "Every device that was signed in to your account has been signed out, and your authenticator app, passkeys and recovery codes were removed. Sign in with your new password, then set up a new second factor."
            : "Every device that was signed in to your account has been signed out. Sign in with your new password."
        }
      >
        <div className="flex gap-2">{toSignIn}</div>
      </JoinShell>
    );
  }

  const { factor, delayDays } = phase;
  const chosen: Proof =
    factor === "none" ? "factor" : proof === "code" && !phase.recovery ? "factor" : proof;
  const recovering = chosen === "code";
  const lost = chosen === "lost";
  const passkeyBlocked = chosen === "factor" && factor === "passkey" && !passkeysSupported();
  const ready =
    password.length > 0 &&
    confirm.length > 0 &&
    (lost ||
      (recovering
        ? recoverySymbols(recoveryCode).length === 16
        : factor !== "totp" || code.trim().length === 6)) &&
    !passkeyBlocked;
  const switchFactor = (on: boolean) => {
    setProof(on ? "code" : "factor");
    setError(null);
  };
  const lostLink =
    factor === "none" ? null : (
      <button
        type="button"
        className="block text-sm font-semibold text-ink underline underline-offset-2"
        onClick={() => {
          setProof("lost");
          setError(null);
        }}
      >
        {phase.recovery ? "Lost your recovery codes too?" : "Lost your second factor?"}
      </button>
    );

  return (
    <JoinShell
      title="Choose a new password"
      lead="After it is set, every device signed in to your account is signed out."
    >
      <form onSubmit={(e) => void onSubmit(e, factor, chosen)} className="space-y-4">
        {error ? (
          <p className="text-sm font-medium text-brick-text" role="alert">
            {error}
          </p>
        ) : null}
        <div>
          <label className="block text-sm font-semibold" htmlFor="reset-password">
            New password
          </label>
          <Input
            id="reset-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            className="mt-1.5"
            required
          />
        </div>
        <div>
          <label className="block text-sm font-semibold" htmlFor="reset-password-confirm">
            Confirm new password
          </label>
          <Input
            id="reset-password-confirm"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(e) => setConfirm(e.target.value)}
            className="mt-1.5"
            required
          />
        </div>
        {lost ? (
          <div className="space-y-1.5 rounded-md border border-ink/10 bg-card-mid p-3 text-sm text-ink/70">
            <p className="font-semibold text-ink">Recover without a second factor</p>
            <p>
              {delayDays === null
                ? "An administrator of your library must approve the recovery."
                : `The recovery completes in ${delayDays} ${delayDays === 1 ? "day" : "days"}, unless it is cancelled; an administrator can approve it sooner.`}{" "}
              When it completes, this password takes effect and your authenticator app, passkeys and
              recovery codes are removed. Until then nothing changes, a notice with a link that
              cancels it goes to your email each day, and signing in cancels it.
            </p>
            <button
              type="button"
              className="font-semibold text-ink underline underline-offset-2"
              onClick={() => switchFactor(false)}
            >
              {factor === "passkey" ? "Use my passkey instead" : "Use my authenticator app instead"}
            </button>
          </div>
        ) : null}
        {recovering ? (
          <div className="space-y-1.5 rounded-md border border-ink/10 bg-card-mid p-3">
            <label className="block text-sm font-semibold" htmlFor="reset-recovery">
              Recovery code
            </label>
            <p className="text-sm text-ink/70">
              Enter one of the recovery codes you saved when you set up your second factor. It works
              once, and using it removes your authenticator app and passkeys, so set up a new one
              after you sign in.
            </p>
            <Input
              id="reset-recovery"
              autoComplete="off"
              autoCapitalize="characters"
              spellCheck={false}
              placeholder="XXXX-XXXX-XXXX-XXXX"
              value={recoveryCode}
              onChange={(e) => setRecoveryCode(e.target.value)}
              maxLength={40}
            />
            <button
              type="button"
              className="text-sm font-semibold text-ink underline underline-offset-2"
              onClick={() => switchFactor(false)}
            >
              {factor === "passkey" ? "Use my passkey instead" : "Use my authenticator app instead"}
            </button>
            {lostLink}
          </div>
        ) : null}
        {chosen === "factor" && factor === "totp" ? (
          <div className="space-y-1.5 rounded-md border border-ink/10 bg-card-mid p-3">
            <label className="block text-sm font-semibold" htmlFor="reset-totp">
              Authenticator code
            </label>
            <p className="text-sm text-ink/70">
              Your account has an authenticator app. Enter its current 6-digit code.
            </p>
            <Input
              id="reset-totp"
              inputMode="numeric"
              autoComplete="one-time-code"
              value={code}
              onChange={(e) => setCode(e.target.value)}
              maxLength={6}
            />
            {phase.recovery ? (
              <button
                type="button"
                className="text-sm font-semibold text-ink underline underline-offset-2"
                onClick={() => switchFactor(true)}
              >
                Lost your authenticator? Use a recovery code
              </button>
            ) : (
              lostLink
            )}
          </div>
        ) : null}
        {chosen === "factor" && factor === "passkey" ? (
          <div className="space-y-1.5 rounded-md border border-ink/10 bg-card-mid p-3 text-sm text-ink/70">
            <p>
              {passkeyBlocked
                ? "Your account is protected by a passkey, and this browser cannot use passkeys. Open the link in a browser that can."
                : "Your account is protected by a passkey. Your browser asks for it when you save."}
            </p>
            {phase.recovery ? (
              <button
                type="button"
                className="font-semibold text-ink underline underline-offset-2"
                onClick={() => switchFactor(true)}
              >
                Lost your passkey? Use a recovery code
              </button>
            ) : (
              lostLink
            )}
          </div>
        ) : null}
        <Button type="submit" className="w-full" disabled={busy || !ready}>
          {busy
            ? chosen === "factor" && factor === "passkey"
              ? "Waiting for passkey…"
              : "Saving…"
            : lost
              ? "Start the recovery"
              : chosen === "factor" && factor === "passkey"
                ? "Confirm with passkey and save"
                : "Save new password"}
        </Button>
      </form>
    </JoinShell>
  );
}
