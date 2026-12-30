import { useCallback, useEffect, useRef, useState } from "react";
import { AccountMailLog } from "@/components/DeliveryLog";
import { Group, PageMessages, PickRow, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { useLoad } from "@/lib/hooks";
import {
  getAccountMail,
  isApiError,
  listNotifiers,
  putAccountMail,
  sendAccountMailTest,
  type AccountMailNotReady,
  type AccountMailStatus,
  type NotifierOption,
} from "@/lib/api";

/** What each reason account mail is off means, in the page's words. */
const NOT_READY: Record<AccountMailNotReady, string> = {
  not_configured: "Off. Invitations and reset links are for you to send.",
  notifier_missing: "The chosen plugin is not installed any more. Choose another.",
  no_public_origin:
    "Set the library's public address first; every link in account mail is built from it.",
};

/** How often the page re-reads the status while a test is on its way. */
const TEST_POLL_MS = 3_000;

/** How long it keeps re-reading before it stops waiting for the test. */
const TEST_POLL_LIMIT_MS = 60_000;

/**
 * Settings, Signing in, Mail to patrons: which notifier sends invites
 * and verification links, whether it is ready, and a test to the
 * signed-in administrator's own address.
 */
export function AccountMailGroup() {
  const [status, setStatus] = useState<AccountMailStatus | null>(null);
  const [notifiers, setNotifiers] = useState<NotifierOption[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // The `tested_at` a sent test must replace, while one is on its way.
  const [waitingPast, setWaitingPast] = useState<string | null | undefined>(undefined);
  const mounted = useRef(true);
  // Advanced by each saved notifier choice; a status read that started
  // before a save is discarded so it cannot show the old choice.
  const selection = useRef(0);

  const load = useCallback(async () => {
    try {
      const [next, all] = await Promise.all([getAccountMail(), listNotifiers()]);
      setStatus(next);
      setNotifiers(all.filter((n) => n.account_mail));
    } catch (err) {
      setError(isApiError(err) ? err.message : "Could not read the mail settings");
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useLoad(load);

  // After a test is queued, re-read the status until its delivery shows as
  // a new `tested_at`, or stop at a deadline that does not wait on a
  // request: a read still in flight then is ignored when it settles.
  useEffect(() => {
    if (waitingPast === undefined) return;
    let done = false;
    let inFlight = false;
    const timer = window.setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      void (async () => {
        try {
          const generation = selection.current;
          const next = await getAccountMail();
          if (done || !mounted.current || generation !== selection.current) return;
          setStatus(next);
          if (next.tested_at && next.tested_at !== waitingPast) {
            done = true;
            setWaitingPast(undefined);
            setNotice("The mail service took the test. Check your inbox for it.");
          }
        } catch {
          // A failed read is retried on the next tick.
        } finally {
          inFlight = false;
        }
      })();
    }, TEST_POLL_MS);
    const deadline = window.setTimeout(() => {
      if (done || !mounted.current) return;
      done = true;
      setWaitingPast(undefined);
      setNotice("The test has not been sent yet. Check the plugin, then try again.");
    }, TEST_POLL_LIMIT_MS);
    return () => {
      done = true;
      window.clearInterval(timer);
      window.clearTimeout(deadline);
    };
  }, [waitingPast]);

  async function choose(id: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const next = await putAccountMail(id === "" ? null : id);
      selection.current += 1;
      setStatus(next);
    } catch (err) {
      setError(isApiError(err) ? err.message : "Could not save");
    } finally {
      setBusy(false);
    }
  }

  async function test() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await sendAccountMailTest();
      setNotice(
        "A test is on its way to your address. This page shows when the mail service takes it.",
      );
      setWaitingPast(status?.tested_at ?? null);
    } catch (err) {
      setError(isApiError(err) ? err.message : "Could not send a test");
    } finally {
      setBusy(false);
    }
  }

  const chosen = status?.plugin_instance_id ?? "";
  const testedAt = status?.tested_at ? new Date(status.tested_at).toLocaleString() : null;

  return (
    <Group title="Mail to patrons" sub="Invitations, reset links and email checks go through it.">
      {error || notice ? (
        <div className="py-3">
          <PageMessages error={error} notice={notice} />
        </div>
      ) : null}
      <PickRow
        label="Send through"
        sub={
          notifiers.length === 0 && status
            ? "Install a plugin that can send mail, such as Email, to turn this on"
            : undefined
        }
        value={chosen}
        disabled={busy || status === null}
        onChange={(e) => void choose(e.target.value)}
      >
        <option value="">None</option>
        {notifiers.map((n) => (
          <option key={n.plugin_instance_id} value={n.plugin_instance_id}>
            {n.name}
          </option>
        ))}
        {chosen && !notifiers.some((n) => n.plugin_instance_id === chosen) ? (
          <option value={chosen}>Missing plugin</option>
        ) : null}
      </PickRow>
      {status ? (
        <Row
          label={status.ready ? "Mail is on" : "Mail is not sent"}
          sub={
            <span role="status">
              {status.ready ? "" : NOT_READY[status.not_ready ?? "not_configured"]}
              {testedAt
                ? ` The mail service last took a test ${testedAt}.`
                : chosen
                  ? " No test has been sent yet."
                  : ""}
            </span>
          }
          action={
            <Button
              type="button"
              variant="secondary"
              disabled={
                busy ||
                waitingPast !== undefined ||
                !chosen ||
                status.not_ready === "notifier_missing"
              }
              onClick={() => void test()}
            >
              Send a test
            </Button>
          }
        />
      ) : null}
      {status && chosen ? (
        <Row label="Sent mail" sub="What became of each message in the last 30 days">
          <AccountMailLog
            key={`${chosen}-${testedAt ?? ""}`}
            status={status}
            notifiers={notifiers}
          />
        </Row>
      ) : null}
    </Group>
  );
}
