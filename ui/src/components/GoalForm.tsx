import { useId, useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { GoalKind } from "@/lib/stats";

/** What a goal form gives back: a goal, or `null` for none. */
export type GoalChoice = { kind: GoalKind; target: number } | null;

/** The most a patron may aim for in a year: the hours a leap year has. */
export const MOST_OWN = 8784;

/** The most hours a library may aim for together. */
export const MOST_SHARED = 1_000_000;

/**
 * Sets a goal for the year: books or hours for one patron, hours for the
 * library.
 *
 * @param props - The goal in force, the most it may be, whether it can
 *   count books, and handlers. `onSave` rejects when it was not saved.
 */
export function GoalForm({
  goal,
  most,
  books,
  onSave,
  onClose,
}: {
  goal: GoalChoice;
  most: number;
  books: boolean;
  onSave: (goal: GoalChoice) => Promise<void>;
  onClose: () => void;
}) {
  const targetId = useId();
  const kindId = useId();
  const errorId = useId();
  const [kind, setKind] = useState<GoalKind>(goal?.kind ?? (books ? "books" : "hours"));
  const [target, setTarget] = useState(goal ? String(goal.target) : "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  /** Saves a goal and closes the form, or says why it was not saved. */
  async function save(next: GoalChoice) {
    setBusy(true);
    setError(null);
    try {
      await onSave(next);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save the goal");
      setBusy(false);
    }
  }

  function onSubmit(event: FormEvent) {
    event.preventDefault();
    const wanted = Number(target);
    if (!Number.isInteger(wanted) || wanted < 1 || wanted > most) {
      setError(`Enter a whole number from 1 to ${most.toLocaleString("en")}.`);
      return;
    }
    void save({ kind, target: wanted });
  }

  return (
    <form className="space-y-3" noValidate onSubmit={onSubmit}>
      <div className="flex flex-wrap items-end gap-3">
        <div className="space-y-1">
          <label htmlFor={targetId} className="block text-sm font-medium text-ink">
            {books ? "Aim for" : "Hours in a year"}
          </label>
          <Input
            id={targetId}
            type="number"
            inputMode="numeric"
            min={1}
            max={most}
            step={1}
            className="w-28"
            value={target}
            autoFocus
            aria-invalid={error !== null}
            aria-describedby={error ? errorId : undefined}
            onChange={(event) => setTarget(event.target.value)}
          />
        </div>
        {books ? (
          <div className="space-y-1">
            <label htmlFor={kindId} className="block text-sm font-medium text-ink">
              Of
            </label>
            <select
              id={kindId}
              className="h-10 rounded-md border border-ink/15 bg-card-strong px-3 text-sm text-ink focus-visible:outline-2 focus-visible:outline-teal"
              value={kind}
              onChange={(event) => setKind(event.target.value === "hours" ? "hours" : "books")}
            >
              <option value="books">Books</option>
              <option value="hours">Hours</option>
            </select>
          </div>
        ) : null}
      </div>
      {error ? (
        <p id={errorId} className="text-sm text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={busy}>
          Save
        </Button>
        <Button type="button" variant="ghost" disabled={busy} onClick={onClose}>
          Cancel
        </Button>
        {goal ? (
          <Button type="button" variant="ghost" disabled={busy} onClick={() => void save(null)}>
            No goal
          </Button>
        ) : null}
      </div>
    </form>
  );
}
