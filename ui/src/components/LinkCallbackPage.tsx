import { useCallback, useEffect, useRef, useState } from "react";
import { JoinShell } from "@/components/JoinShell";
import { Button } from "@/components/ui/button";
import { ApiError } from "@/lib/api";
import { clerkCallbackRetryable } from "@/lib/clerk";
import {
  finishLibraryLink,
  linkErrorMessage,
  parseLinkCallback,
  type LinkCallback,
} from "@/lib/linkedLibraries";

type Phase =
  | { kind: "working" }
  | { kind: "linked"; library: string }
  /**
   * `retry`: the request got no answer, so the same code may be sent again.
   * `unknown`: an earlier try got no answer, so the link may exist.
   */
  | { kind: "failed"; message: string; retry: boolean; unknown?: boolean };

/** Props for {@link LinkCallbackPage}. */
export interface LinkCallbackPageProps {
  /** Opens Settings → Account (where the linked libraries are listed). */
  onOpenAccount: () => void;
}

/**
 * `/linked-libraries/callback` on a branch: relays the library's `code`
 * and `state` to this branch's daemon, which redeems them with the
 * verifier only it holds and starts keeping the patron's state in step.
 *
 * The query is removed from the address bar before the request, so the
 * code is not kept in history. It stays in memory only so a request that
 * got no answer can offer Try again; any answer ends the pending link.
 */
export function LinkCallbackPage({ onOpenAccount }: LinkCallbackPageProps) {
  const [phase, setPhase] = useState<Phase>({ kind: "working" });
  // One redeem per page load (StrictMode runs effects twice).
  const sent = useRef(false);
  // The callback, kept for Try again.
  const pending = useRef<LinkCallback | null>(null);
  // Set once a try got no answer: the daemon may have linked it then.
  const unanswered = useRef(false);

  const redeem = useCallback((callback: LinkCallback) => {
    setPhase({ kind: "working" });
    void finishLibraryLink(callback)
      .then((library) => setPhase({ kind: "linked", library: library.name }))
      .catch((err: unknown) => {
        const retry = clerkCallbackRetryable(err);
        // A try whose answer was lost may have linked the library and
        // used the code, so a later "already used" is no sign it failed.
        const unknown = unanswered.current && !retry;
        if (!(err instanceof ApiError)) unanswered.current = true;
        setPhase({
          kind: "failed",
          message: unknown
            ? "The library may already be linked: an earlier try got no answer. Check Linked libraries in Settings → Account before starting again."
            : linkErrorMessage(err, "Could not link the library."),
          retry,
          unknown,
        });
      });
  }, []);

  useEffect(() => {
    if (sent.current) return;
    sent.current = true;
    const callback = parseLinkCallback(window.location.search);
    window.history.replaceState(null, "", window.location.pathname);
    if (!callback) {
      setPhase({
        kind: "failed",
        message:
          "This page has nothing to finish. Start again from Linked libraries in Settings → Account.",
        retry: false,
      });
      return;
    }
    pending.current = callback;
    redeem(callback);
  }, [redeem]);

  if (phase.kind === "working") {
    return (
      <JoinShell title="Linking…" lead="Finishing the link with the library.">
        <p className="text-sm text-ink/70">One moment.</p>
      </JoinShell>
    );
  }

  if (phase.kind === "failed") {
    return (
      <JoinShell
        title={phase.unknown ? "The link may already be made" : "Could not link the library"}
        lead={phase.message}
      >
        <div className="flex gap-2">
          {phase.retry && pending.current ? (
            <Button
              type="button"
              onClick={() => {
                if (pending.current) redeem(pending.current);
              }}
            >
              Try again
            </Button>
          ) : null}
          <Button
            type="button"
            variant={phase.retry ? "secondary" : "primary"}
            onClick={onOpenAccount}
          >
            Back to Settings → Account
          </Button>
        </div>
      </JoinShell>
    );
  }

  return (
    <JoinShell
      title={`Linked to ${phase.library}`}
      lead={
        <>
          Your listening positions, ratings, taste and follows now stay in step with your account on{" "}
          <strong>{phase.library}</strong>, within a minute of a change on either side.
        </>
      }
    >
      <div className="flex gap-2">
        <Button type="button" onClick={() => window.location.assign("/library")}>
          Open your books
        </Button>
        <Button type="button" variant="secondary" onClick={onOpenAccount}>
          Settings → Account
        </Button>
      </div>
    </JoinShell>
  );
}
