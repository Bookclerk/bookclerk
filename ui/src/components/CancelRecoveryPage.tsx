import { useEffect, useState } from "react";
import { JoinShell } from "@/components/JoinShell";
import { Button } from "@/components/ui/button";
import { cancelRecovery, isApiError } from "@/lib/api";

type Phase =
  | { kind: "ready" }
  | { kind: "working" }
  | { kind: "done" }
  /** `retry`: the request got no answer, so the same link may be sent again. */
  | { kind: "failed"; message: string; retry: boolean };

/**
 * `/cancel-recovery?token=…`: the link in a recovery notice. The patron
 * confirms with a button, so a mail scanner that opens the link cancels
 * nothing. The link is the proof, so the page works without a sign-in;
 * the token is removed from the address bar on load, so it is not kept in
 * history. The library answers the same whether or not a recovery was
 * pending, so the page does too.
 */
export function CancelRecoveryPage() {
  const [phase, setPhase] = useState<Phase>({ kind: "ready" });
  // The token, read once from the address and then kept in memory only.
  const [token] = useState(() => new URLSearchParams(window.location.search).get("token") ?? "");
  const missing = token === "";

  useEffect(() => {
    window.history.replaceState(null, "", window.location.pathname);
  }, []);

  function send() {
    const value = token;
    if (!value) return;
    setPhase({ kind: "working" });
    void cancelRecovery(value)
      .then(() => setPhase({ kind: "done" }))
      .catch((err: unknown) => {
        setPhase(
          isApiError(err) && err.status === 400
            ? {
                kind: "failed",
                message: "This link is not valid. Open it from the recovery email again.",
                retry: false,
              }
            : isApiError(err) && err.status === 429
              ? {
                  kind: "failed",
                  message: "Too many tries from this device. Wait a minute, then try again.",
                  retry: true,
                }
              : {
                  kind: "failed",
                  message: "The library did not answer. Check your connection and try again.",
                  retry: true,
                },
        );
      });
  }

  const toApp = (
    <Button type="button" variant="secondary" onClick={() => window.location.assign("/")}>
      Open Bookclerk
    </Button>
  );

  if (missing) {
    return (
      <JoinShell
        title="Could not cancel the recovery"
        lead="This page needs the link from the email. Open it from the message again."
      >
        <div className="flex gap-2">{toApp}</div>
      </JoinShell>
    );
  }

  if (phase.kind === "done") {
    return (
      <JoinShell
        title="Recovery cancelled"
        lead="If a recovery of your account was pending, it is cancelled and your account is unchanged. If you did not start it, consider changing your password and telling your library's administrator."
      >
        <div className="flex gap-2">{toApp}</div>
      </JoinShell>
    );
  }

  if (phase.kind === "failed") {
    return (
      <JoinShell title="Could not cancel the recovery" lead={phase.message}>
        <div className="flex gap-2">
          {phase.retry ? (
            <Button type="button" onClick={send}>
              Try again
            </Button>
          ) : null}
          {toApp}
        </div>
      </JoinShell>
    );
  }

  return (
    <JoinShell
      title="Cancel the recovery?"
      lead="Someone started recovering your Bookclerk account without its second factor. If it was not you, cancel it. Your password, authenticator app and passkeys stay as they are."
    >
      <div className="flex gap-2">
        <Button type="button" onClick={send} disabled={phase.kind === "working"}>
          {phase.kind === "working" ? "Cancelling…" : "Cancel the recovery"}
        </Button>
        {toApp}
      </div>
    </JoinShell>
  );
}
