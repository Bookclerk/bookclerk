import { useState } from "react";
import type { OwnState } from "@/components/useOwnState";
import type { ReadingStatus } from "@/lib/api";
import { isSavableDay } from "@/lib/days";
import { SHELVES } from "@/lib/ownShelf";
import { cn } from "@/lib/utils";

/** Classes of a date field. */
const FIELD =
  "min-h-10 rounded-md border border-ink/20 bg-card px-2.5 py-1 text-ink focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50";

/** Props for {@link DayInput}. */
interface DayInputProps {
  /** Accessible name of the field. */
  label: string;
  /** The stored day, `YYYY-MM-DD`, or `null` when unset. */
  value: string | null;
  /** True while a save is in flight. */
  disabled: boolean;
  /** Saves a new day, or `null` to clear it. */
  onCommit: (day: string | null) => void;
}

/**
 * A date field that saves when the patron leaves it or presses Enter, not
 * on every keystroke, so typing a year never saves a partial one. Give it
 * the stored day as `key` so a saved change resets the draft.
 */
function DayInput({ label, value, disabled, onCommit }: DayInputProps) {
  const [draft, setDraft] = useState(value ?? "");
  const commit = () => {
    if (draft === (value ?? "")) return;
    if (!isSavableDay(draft)) {
      setDraft(value ?? "");
      return;
    }
    onCommit(draft === "" ? null : draft);
  };
  return (
    <input
      type="date"
      value={draft}
      disabled={disabled}
      aria-label={label}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
      }}
      className={FIELD}
    />
  );
}

/**
 * The patron's shelf for a book and the days they started and finished it,
 * opened by the page's "Add to shelf".
 *
 * @param props - `id` ties the panel to its button; `own` is the patron's
 *   state.
 */
export function BookShelfPanel({ id, own }: { id: string; own: OwnState }) {
  const { stored, saving, save } = own;
  const shelf = stored.reading_status ?? null;
  const choices: readonly (readonly [ReadingStatus | null, string])[] = [
    ...SHELVES,
    [null, "No shelf"],
  ];
  return (
    <div id={id} className="space-y-3 rounded-xl bg-card p-4 shadow-sm ring-1 ring-ink/10">
      <div role="group" aria-label="Your shelf" className="flex flex-wrap gap-2">
        {choices.map(([status, label]) => (
          <button
            key={label}
            type="button"
            disabled={saving}
            aria-pressed={shelf === status}
            onClick={() => void save({ reading_status: status })}
            className={cn(
              "min-h-10 rounded-full border px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal disabled:opacity-50",
              shelf === status
                ? "border-ink bg-ink text-paper"
                : "border-ink/20 text-ink hover:border-ink/40",
            )}
          >
            {label}
          </button>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm text-ink/80">
        <label className="inline-flex items-center gap-2">
          Started
          <DayInput
            key={stored.started_on ?? ""}
            label="The day you started"
            value={stored.started_on ?? null}
            disabled={saving}
            onCommit={(day) => void save({ started_on: day })}
          />
        </label>
        <label className="inline-flex items-center gap-2">
          Finished
          <DayInput
            key={`f${stored.finished_on ?? ""}`}
            label="The day you finished"
            value={stored.finished_on ?? null}
            disabled={saving}
            onCommit={(day) => void save({ finished_on: day })}
          />
        </label>
      </div>
    </div>
  );
}
