import { useCallback, useEffect, useRef, useState } from "react";
import { JoinShell } from "@/components/JoinShell";
import { Button } from "@/components/ui/button";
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
  /** `retry`: the request got no answer, so the same code may be sent again. */
  | { kind: "failed"; message: string; retry: boolean };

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

  const redeem = useCallback((callback: LinkCallback) => {
    setPhase({ kind: "working" });
    void finishLibraryLink(callback)
      .then((library) => setPhase({ kind: "linked", library: library.name }))
      .catch((err: unknown) =>
        setPhase({
          kind: "failed",
          message: linkErrorMessage(err, "Could not link the library."),
          retry: clerkCallbackRetryable(err),
        }),
      );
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
      <JoinShell title="Could not link the library" lead={phase.message}>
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
