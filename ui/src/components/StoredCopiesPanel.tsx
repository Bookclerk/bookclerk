import { useCallback, useState } from "react";
import { getWorkCopies, isApiError, type StoredCopy } from "@/lib/api";
import { useKeyChanged, useLoad, useNewestRead } from "@/lib/hooks";
import { formatDate } from "@/lib/libraryFilters";
import { useLiveRefresh } from "@/lib/live";
import { copyOrigin, storedCopyName } from "@/lib/storedCopies";

/** Props of {@link StoredCopiesPanel}. */
export interface StoredCopiesPanelProps {
  /** The open work. */
  workId: string;
}

/**
 * Lists the copies the library stores of a work and where each came from:
 * its own download, or the branch and person who sent it. Shown to the
 * operator, Owners and Administrators, who can then tell whose word it was
 * that a copy is this book.
 */
export function StoredCopiesPanel({ workId }: StoredCopiesPanelProps) {
  const [copies, setCopies] = useState<StoredCopy[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Another work: its read starts without the last one's answer.
  const workIdChanged = useKeyChanged(workId);
  if (workIdChanged) {
    setCopies(null);
    setError(null);
  }

  const newest = useNewestRead();
  const read = useCallback(async () => {
    const current = newest();
    try {
      const { copies: stored } = await getWorkCopies(workId);
      if (!current()) return;
      setCopies(stored);
      setError(null);
    } catch (err) {
      if (!current()) return;
      setError(isApiError(err) ? err.message : "The stored copies could not be read.");
    }
  }, [workId, newest]);

  useLoad(read);
  // An acquire or a convert that ends may have stored another copy.
  useLiveRefresh(["library", "jobs"], read, { pollMs: 0 });

  return (
    <section className="space-y-2 border-t border-ink/10 pt-3" aria-label="Stored copies">
      <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">Stored copies</p>
      {copies?.length === 0 ? (
        <p className="text-xs text-ink/70">No destination holds a copy.</p>
      ) : null}
      {copies && copies.length > 0 ? (
        <ul className="space-y-2">
          {copies.map((copy) => (
            <li
              key={`${copy.edition_id} ${copy.destination} ${copy.format} ${copy.quality} ${copy.language}`}
              className="text-sm"
            >
              <p>
                <span className="font-medium">{storedCopyName(copy)}</span> on {copy.destination}
                {copy.written_at ? `, ${formatDate(copy.written_at)}` : ""}
              </p>
              <p className="text-xs text-ink/70">{copyOrigin(copy)}</p>
              {copy.storage_key ? (
                <p className="break-all text-xs text-ink/70">{copy.storage_key}</p>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
      {error ? (
        <p role="alert" className="text-xs text-brick-text">
          {error}
        </p>
      ) : null}
    </section>
  );
}
