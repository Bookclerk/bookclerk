import { useState } from "react";
import { putWorkState, type WorkState, type WorkStateEdit } from "@/lib/api";

/** A state with nothing recorded, for a work the patron has not touched. */
const EMPTY: WorkState = {
  is_finished: false,
  rating_overall: null,
  rating_performance: null,
  rating_story: null,
  tags: null,
};

/** The patron's own state of a held work, and how the page changes it. */
export interface OwnState {
  /** The library's id for the work. */
  workId: string;
  /** What is stored. */
  stored: WorkState;
  /** Whether a change is being saved. */
  saving: boolean;
  /** What went wrong with the last save. */
  failed: string | null;
  /** Saves a change; resolves with whether it was stored. */
  save: (edit: WorkStateEdit) => Promise<boolean>;
}

/**
 * Saves changes to the signed-in patron's own finished flag, shelf, dates,
 * ratings, tags and review of a held work.
 *
 * @param workId - The work.
 * @param state - The stored state, or null when they recorded none.
 * @param onSaved - Called with the stored state after each save.
 * @returns The state and its save.
 */
export function useOwnState(
  workId: string,
  state: WorkState | null,
  onSaved: (state: WorkState) => void,
): OwnState {
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  return {
    workId,
    stored: state ?? EMPTY,
    saving,
    failed,
    save: async (edit) => {
      setSaving(true);
      setFailed(null);
      try {
        onSaved(await putWorkState(workId, edit));
        return true;
      } catch (e) {
        setFailed(e instanceof Error ? e.message : "Could not save");
        return false;
      } finally {
        setSaving(false);
      }
    },
  };
}
