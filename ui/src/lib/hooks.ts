/**
 * Small React hooks shared by the panels: an editable draft of a stored
 * value, the latest value of a prop for timers and listeners, and a panel's
 * first read.
 *
 * Each one keeps state updates out of an effect's synchronous body, which
 * would start a second render before the first one is painted.
 */
import {
  type Dispatch,
  type SetStateAction,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

/**
 * An editable copy of a stored value that starts again from the stored value
 * whenever that value changes, and only then.
 *
 * A poll that hands back the same value (even in a new object) keeps an edit
 * in progress; a different stored value replaces it. The reset happens while
 * rendering, so the stale draft is never painted.
 *
 * @param stored - The value as last read from the server. Compared with
 *   `Object.is`, so pass a primitive (or a stable key) rather than an object
 *   that each read rebuilds.
 * @returns The draft and its setter, like `useState`.
 */
export function useStoredDraft<T>(stored: T): [T, Dispatch<SetStateAction<T>>] {
  const [draft, setDraft] = useState(stored);
  const [seen, setSeen] = useState(stored);
  if (!Object.is(seen, stored)) {
    setSeen(stored);
    setDraft(stored);
  }
  return [draft, setDraft];
}

/**
 * Reports when `key` changes between renders, so a component can reset its
 * own state while rendering instead of in an effect.
 *
 * Call setters inside `if (useKeyChanged(key)) { ... }` only: React re-renders
 * at once with the new state and never paints the old one.
 *
 * @param key - What the state belongs to; compared with `Object.is`.
 * @returns `true` on the first render after `key` changed, else `false`.
 */
export function useKeyChanged(key: unknown): boolean {
  const [seen, setSeen] = useState(key);
  if (Object.is(seen, key)) return false;
  setSeen(key);
  return true;
}

/**
 * A ref that always holds the latest `value`, for timers, sockets and
 * listeners that outlive a render and must not restart when a parent passes a
 * new callback.
 *
 * The ref is updated after each commit, never during render; read it only in
 * effects and event handlers.
 *
 * @param value - The value to track, usually a callback prop.
 * @returns A stable ref whose `current` is the last committed `value`.
 */
export function useLatest<T>(value: T): { readonly current: T } {
  const ref = useRef(value);
  useLayoutEffect(() => {
    ref.current = value;
  });
  return ref;
}

/**
 * Tells a panel's reads apart when they can overlap, so an older answer
 * that arrives last does not replace a newer one.
 *
 * @returns A stable call that starts a read; what it returns says whether
 *   that read is still the newest.
 */
export function useNewestRead(): () => () => boolean {
  const reads = useRef(0);
  return useCallback(() => {
    const read = ++reads.current;
    return () => read === reads.current;
  }, []);
}

/**
 * Runs a panel's read after it mounts, and again whenever `load` changes
 * identity (a `useCallback` whose inputs changed).
 *
 * Write `load` so its state updates come after its first `await`, with the
 * panel's initial state already showing a read in progress: an update made
 * before that runs inside the effect and renders the panel once more before
 * it is painted.
 *
 * @param load - Reads the panel's routes and stores the answer.
 */
export function useLoad(load: () => Promise<unknown>): void {
  useEffect(() => {
    void load();
  }, [load]);
}

/**
 * Runs a panel's read after it mounts and again whenever `key` changes, for a
 * read written as a plain function that sees the latest props and state.
 *
 * As with {@link useLoad}, state updates belong after the first `await`.
 *
 * @param key - What the read depends on (a role, an id); compared with
 *   `Object.is`. Pass `null` to read on mount only.
 * @param load - Reads the panel's routes and stores the answer.
 */
export function useLoadOn(key: unknown, load: () => Promise<unknown>): void {
  const latest = useLatest(load);
  useEffect(() => {
    void latest.current();
  }, [key, latest]);
}
