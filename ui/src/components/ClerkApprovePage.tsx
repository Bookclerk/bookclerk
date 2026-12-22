import { useEffect, useState } from "react";
import { JoinShell } from "@/components/JoinShell";
import { Button } from "@/components/ui/button";
import { SIGN_OUT_FAILED } from "@/lib/api";
import {
  answerClerkConsent,
  fetchClerkConsent,
  isConsentRedirect,
  joinErrorMessage,
  type ClerkConsentView,
} from "@/lib/join";

/** Props for {@link ClerkApprovePage}. */
export interface ClerkApprovePageProps {
  /** Signs out (to sign in with another account). */
  onSignOut: () => void | Promise<void>;
}

/**
 * `/clerk/approve` on the library: "Give <clerk> a library card for <library>?"
 *
 * `/oidc/authorize` sends a clerk's sign-in here once its request is
 * well formed. A clerk shows a person's books from this library without
 * joining it as a branch. The signed-in user allows or denies; the daemon
 * then answers where to send the browser (the clerk's callback with a
 * single-use code, or `error=access_denied`), and this page goes there only
 * when it is the request's own redirect URI.
 */
export function ClerkApprovePage({ onSignOut }: ClerkApprovePageProps) {
  const [search] = useState(() => window.location.search);
  const [view, setView] = useState<ClerkConsentView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void fetchClerkConsent(search)
      .then((body) => {
        if (!cancelled) setView(body);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setError(
            joinErrorMessage(
              err,
              "This sign-in request is not valid. Start again from the clerk that asked.",
            ),
          );
        }
      });
    return () => {
      cancelled = true;
    };
  }, [search]);

  async function answer(approve: boolean) {
    setBusy(true);
    setError(null);
    try {
      const { redirect } = await answerClerkConsent(search, approve);
      if (!isConsentRedirect(redirect, search)) {
        setError("The answer pointed somewhere unexpected; nothing was sent.");
        setBusy(false);
        return;
      }
      window.location.assign(redirect);
    } catch (err) {
      setError(joinErrorMessage(err, "Could not answer the request."));
      setBusy(false);
    }
  }

  /** Signs out with every control disabled, so Allow can't race it. */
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
      <JoinShell title="Library card" lead={error ?? "Loading the request…"}>
        {error ? (
          <Button type="button" variant="ghost" onClick={() => void signOut()}>
            Sign in with another account
          </Button>
        ) : null}
      </JoinShell>
    );
  }

  const who = view.user.display_name?.trim() || `user #${view.user.id}`;
  const link = view.scope === "person_sync";

  return (
    <JoinShell
      title={
        link
          ? `Link your account on ${view.clerk_name} to ${view.library_name}?`
          : `Give ${view.clerk_name} a library card for ${view.library_name}?`
      }
      lead={
        <>
          Signed in as <strong>{who}</strong>. The {link ? "branch" : "app"} asking is at{" "}
          <span className="font-mono text-xs">{view.redirect_origin}</span>.
        </>
      }
    >
      {link ? (
        <div className="space-y-2 text-sm text-ink/75">
          <p>
            Linking keeps your listening, bookmarks, finished books, reading status and dates,
            ratings, reviews, tags, follows, wishes, the books you left out of your taste and which
            books your store accounts hold in step between this library and {view.clerk_name}, and
            trades your Discover picks between them. Whoever runs each server can read them there.
          </p>
          <p>
            It can't show your books from this library, take copies of them, or change anything else
            here.
          </p>
          <p>
            You can unlink at any time, here from your sessions in Settings or on {view.clerk_name}.
            Unlinking deletes from {view.clerk_name} what crossed from here; this library keeps your
            own state. The link also stops working after 90 days unused.
          </p>
        </div>
      ) : (
        <div className="space-y-2 text-sm text-ink/75">
          <p>With a library card, that clerk can, as you:</p>
          <ul className="list-disc space-y-1 pl-5">
            <li>Show your books, Discover and your wishlist from this library.</li>
            <li>Change your own preferences and profile here.</li>
            <li>
              Keep your listening, bookmarks, finished books, reading status and dates, ratings,
              reviews, tags, follows, wishes, the books you left out of your taste and the books on
              your linked store accounts in step between this library and that clerk, and trade your
              Discover picks with it, until the card is signed out. Whoever runs each server can
              read them there.
            </li>
          </ul>
          <p>It can't change this library's settings, and this library sends it no work.</p>
          <p>
            You can take the card back at any time: sign it out from your sessions in Settings. It
            also stops working after 90 days unused.
          </p>
        </div>
      )}
      {error ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2">
        <Button type="button" disabled={busy} onClick={() => void answer(true)}>
          Allow
        </Button>
        <Button
          type="button"
          variant="secondary"
          disabled={busy}
          onClick={() => void answer(false)}
        >
          Deny
        </Button>
        <Button type="button" variant="ghost" disabled={busy} onClick={() => void signOut()}>
          Not you? Sign out
        </Button>
      </div>
    </JoinShell>
  );
}
