import { useCallback, useRef, useState } from "react";
import {
  fetchSettings,
  isApiError,
  patchSettings,
  type SettingsResponse,
  type SettingsUpdate,
} from "@/lib/api";
import { useKeyChanged, useLatest, useLoadOn } from "@/lib/hooks";
import { announceServerChange } from "@/lib/serverCan";

/** How long the server may take to answer before the page says so. */
const ANSWER_TIMEOUT_MS = 10_000;

/** The server's settings, and the ways a page changes them. */
export interface ServerSettings {
  /** The settings as last read, or `null` before that and after a failed read. */
  settings: SettingsResponse | null;
  /** True during a read the page waits for. */
  loading: boolean;
  /** Why the settings could not be read. */
  loadError: string | null;
  /** True while a change is being saved; the rows are read-only then. */
  busy: boolean;
  /** Why the last change was refused. */
  error: string | null;
  /** What the last change did, when it is worth saying. */
  notice: string | null;
  /** Reads everything again (Refresh, Try again). */
  refresh: () => Promise<void>;
  /**
   * Reads the settings again without a word, for a page that waits for
   * something to change. What is shown stays when the read fails or a
   * change overtakes it.
   */
  reread: () => Promise<void>;
  /**
   * Saves settings of the server.
   *
   * @param values - Each key with its new value. One call holds keys of one
   *   authority only: `output.*` go apart from the rest.
   * @param notice - Said once they are saved.
   * @returns True when they were saved.
   */
  save: (values: Record<string, string>, notice?: string) => Promise<boolean>;
  /**
   * Runs a change made through another route, then reads the settings again.
   *
   * @param action - The change.
   * @param failure - Said when it fails without a reason of its own.
   * @returns True when it worked.
   */
  run: (action: () => Promise<unknown>, failure: string) => Promise<boolean>;
  /** Shows a problem found before anything was sent; `null` clears it. */
  setError: (message: string | null) => void;
}

/**
 * An answer, or an error once the server takes too long, so that a stalled
 * request never leaves the page locked.
 *
 * @param answer - The request.
 * @param late - What the error says.
 * @returns What the request answers.
 */
async function inTime<T>(answer: Promise<T>, late: string): Promise<T> {
  let timer: number | undefined;
  try {
    return await Promise.race([
      answer,
      new Promise<never>((_, reject) => {
        timer = window.setTimeout(() => reject(new Error(late)), ANSWER_TIMEOUT_MS);
      }),
    ]);
  } finally {
    window.clearTimeout(timer);
  }
}

/** The settings, or an error once the server takes too long. */
function readSettings(): Promise<SettingsResponse> {
  return inTime(fetchSettings(), "The server took too long to answer.");
}

/**
 * The server's settings, shared by the operator's pages of Settings. Each
 * row saves itself, and what the server answers replaces what is shown.
 *
 * @param enabled - Whether this session is the operator's; nothing is read
 *   otherwise.
 * @param onSessionExpired - Called on a 401.
 * @returns See {@link ServerSettings}.
 */
export function useServerSettings(enabled: boolean, onSessionExpired: () => void): ServerSettings {
  const [settings, setSettings] = useState<SettingsResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const expired = useLatest(onSessionExpired);
  // Counts reads, and changes both when they start and when they are done. A
  // read that something newer overtook, or that began while a change was
  // being saved, may say what the server had before it, so its answer is
  // dropped.
  const turn = useRef(0);

  const read = useCallback(async () => {
    const mine = ++turn.current;
    try {
      const answer = enabled ? await readSettings() : null;
      if (turn.current === mine) setSettings(answer);
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        expired.current();
        return;
      }
      if (turn.current !== mine) return;
      setSettings(null);
      setLoadError(err instanceof Error ? err.message : "The settings could not be read.");
    } finally {
      setLoading(false);
    }
  }, [enabled, expired]);

  const start = useCallback(() => {
    setLoading(true);
    setLoadError(null);
    setError(null);
    setNotice(null);
  }, []);

  const refresh = useCallback(() => {
    start();
    return read();
  }, [read, start]);

  const reread = useCallback(async () => {
    const seen = turn.current;
    try {
      const answer = await readSettings();
      if (turn.current === seen) setSettings(answer);
    } catch (err) {
      if (isApiError(err) && err.status === 401) expired.current();
    }
  }, [expired]);

  // A session that becomes the operator's reads the settings then.
  const enabledChanged = useKeyChanged(enabled);
  if (enabledChanged) start();
  useLoadOn(enabled, read);

  const change = useCallback(
    async (action: () => Promise<SettingsResponse>, failure: string, done?: string) => {
      turn.current += 1;
      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        const answer = await inTime(
          action(),
          "The server took too long to answer. Refresh to see whether the change was saved.",
        );
        turn.current += 1;
        setSettings(answer);
        setNotice(done ?? null);
        announceServerChange();
        return true;
      } catch (err) {
        if (isApiError(err) && err.status === 401) {
          expired.current();
          return false;
        }
        if (isApiError(err) && err.code === "revision_conflict") {
          // Someone else saved first: show theirs, and let the reader decide.
          try {
            setSettings(await readSettings());
            setError("These settings changed elsewhere, so nothing was saved. This is the latest.");
          } catch (reread) {
            if (isApiError(reread) && reread.status === 401) expired.current();
            else {
              setError(
                "These settings changed elsewhere, so nothing was saved. The latest could not be read: refresh before you change them again.",
              );
            }
          }
          return false;
        }
        setError(err instanceof Error && err.message ? err.message : failure);
        return false;
      } finally {
        setBusy(false);
      }
    },
    [expired],
  );

  const outputRevision = settings?.output_revision;
  const save = useCallback(
    (values: Record<string, string>, done?: string) => {
      const updates: SettingsUpdate[] = Object.entries(values).map(([key, value]) => ({
        key,
        value,
      }));
      const output = updates.some((update) => update.key.startsWith("output."));
      return change(
        () =>
          patchSettings({
            settings: updates,
            ...(output ? { expected_output_revision: outputRevision } : {}),
          }),
        "The change could not be saved.",
        done,
      );
    },
    [change, outputRevision],
  );

  const run = useCallback(
    (action: () => Promise<unknown>, failure: string) =>
      change(async () => {
        await action();
        return fetchSettings();
      }, failure),
    [change],
  );

  return {
    settings,
    loading,
    loadError,
    busy,
    error,
    notice,
    refresh,
    reread,
    save,
    run,
    setError,
  };
}
