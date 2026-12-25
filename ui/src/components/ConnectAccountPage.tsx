import { useEffect, useState } from "react";
import { JoinShell } from "@/components/JoinShell";
import { Button } from "@/components/ui/button";
import { SIGN_OUT_FAILED } from "@/lib/api";
import {
  confirmLink,
  fetchPendingLink,
  linkToken,
  type PendingLink,
} from "@/lib/connectedServices";
import { joinErrorMessage } from "@/lib/join";

/** Props for {@link ConnectAccountPage}. */
export interface ConnectAccountPageProps {
  /** Signs out (to sign in with another account). */
  onSignOut: () => void | Promise<void>;
  /** Opens the Settings page where the link is listed. */
  onOpenSettings: () => void;
}

/** What to say about an address that asks for nothing. */
const NOT_VALID = "This address is not valid. Ask for a new one where you got it.";

/**
 * `/connected-services/approve#<token>`: "Link <account> to you?"
 *
 * A plugin that serves people elsewhere, such as a chat bot, hands this
 * address to someone who asked it to act for them here. The signed-in
 * patron links that outside account to themselves, or leaves.
 */
export function ConnectAccountPage(props: ConnectAccountPageProps) {
  const [token, setToken] = useState(() => linkToken(window.location.hash));

  // Another address opened in the same tab changes only the fragment.
  useEffect(() => {
    const read = () => setToken(linkToken(window.location.hash));
    window.addEventListener("hashchange", read);
    return () => window.removeEventListener("hashchange", read);
  }, []);

  return <LinkRequest key={token ?? ""} token={token} {...props} />;
}

/** One address's request, from asking what it is for to the answer. */
function LinkRequest({
  token,
  onSignOut,
  onOpenSettings,
}: ConnectAccountPageProps & {
  /** The address's one-time token; `null` when it carries none. */
  token: string | null;
}) {
  const [view, setView] = useState<PendingLink | null>(null);
  const [error, setError] = useState<string | null>(token ? null : NOT_VALID);
  const [busy, setBusy] = useState(false);
  const [linked, setLinked] = useState(false);

  useEffect(() => {
    if (!token) return;
    let cancelled = false;
    void fetchPendingLink(token)
      .then((body) => {
        if (!cancelled) setView(body);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(joinErrorMessage(err, NOT_VALID));
      });
    return () => {
      cancelled = true;
    };
  }, [token]);

  async function link() {
    if (!token) return;
    setBusy(true);
    setError(null);
    try {
      await confirmLink(token);
      // The address works once: a reload has nothing left to ask.
      window.history.replaceState(null, "", window.location.pathname);
      setLinked(true);
    } catch (err) {
      setError(joinErrorMessage(err, "Could not link the account."));
    } finally {
      setBusy(false);
    }
  }

  /** Signs out with every control disabled, so linking can't race it. */
  async function signOut() {
    setBusy(true);
    setError(null);
    try {
      await onSignOut();
    } catch {
      setError(SIGN_OUT_FAILED);
    } finally {
      setBusy(false);
    }
  }

  if (!view) {
    return (
      <JoinShell title="Link an account" lead={error ?? "Loading the request…"}>
        {error ? (
          <Button type="button" variant="ghost" onClick={onOpenSettings}>
            Open settings
          </Button>
        ) : null}
      </JoinShell>
    );
  }

  if (linked) {
    return (
      <JoinShell
        title={`${view.label} is linked`}
        lead={`${view.plugin_name} now knows this account as you. You can close this page.`}
      >
        <Button type="button" variant="secondary" onClick={onOpenSettings}>
          Open settings
        </Button>
      </JoinShell>
    );
  }

  const who = view.display_name?.trim() || "you";

  return (
    <JoinShell
      title={`Link ${view.label} to you?`}
      lead={
        <>
          {view.plugin_name} asks. Signed in as <strong>{who}</strong>.
        </>
      }
    >
      <div className="space-y-2 text-sm text-ink/75">
        <p>
          Whoever uses <strong>{view.label}</strong> can then ask {view.plugin_name} to act as you,
          within what this library lets the plugin read and change.
        </p>
        <p>
          Link it only if the account is yours and you asked for this address yourself. If someone
          sent it to you, leave this page.
        </p>
        <p>You can remove the link at any time in Settings, under Devices and apps.</p>
      </div>
      {error ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2">
        <Button type="button" disabled={busy} onClick={() => void link()}>
          Link account
        </Button>
        <Button type="button" variant="secondary" disabled={busy} onClick={onOpenSettings}>
          Don't link
        </Button>
        <Button type="button" variant="ghost" disabled={busy} onClick={() => void signOut()}>
          Not you? Sign out
        </Button>
      </div>
    </JoinShell>
  );
}
