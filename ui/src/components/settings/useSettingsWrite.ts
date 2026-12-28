import { useState } from "react";
import { isApiError } from "@/lib/api";

/** What {@link useSettingsWrite} gives a page. */
export interface SettingsWrite {
  /** Whether a change is on its way. */
  busy: boolean;
  /** Why the last change failed. */
  error: string | null;
  /** What the last change did. */
  notice: string | null;
  /** Says what happened later, such as a test that arrived. */
  report: (result: { error?: string; notice?: string }) => void;
  /**
   * Makes one change, then reads the page again.
   *
   * @param change - The request.
   * @param done - What to say once it is saved.
   * @param failed - What to say when the server gives no reason.
   * @returns Whether it was saved.
   */
  write: (change: () => Promise<unknown>, done: string, failed: string) => Promise<boolean>;
}

/**
 * One page's changes, one at a time, with what they answered.
 *
 * @param reload - Reads the page again after each change.
 * @returns The state and the call that makes a change.
 */
export function useSettingsWrite(reload: () => Promise<unknown>): SettingsWrite {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  function report(result: { error?: string; notice?: string }): void {
    setError(result.error ?? null);
    setNotice(result.notice ?? null);
  }

  async function write(
    change: () => Promise<unknown>,
    done: string,
    failed: string,
  ): Promise<boolean> {
    setBusy(true);
    report({});
    try {
      await change();
      await reload();
      setNotice(done);
      return true;
    } catch (err) {
      setError(isApiError(err) ? err.message : failed);
      return false;
    } finally {
      setBusy(false);
    }
  }

  return { busy, error, notice, report, write };
}
