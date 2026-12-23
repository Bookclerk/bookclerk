import { useState } from "react";
import { Check, Star, StarHalf } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { putWorkState, type ReadingStatus, type WorkState, type WorkStateEdit } from "@/lib/api";
import { isSavableDay } from "@/lib/days";
import { halfStars, nextRating, starFill } from "@/lib/halfStars";
import { cn } from "@/lib/utils";

/** The shelves a patron picks from, with their labels. */
const SHELVES: ReadonlyArray<readonly [ReadingStatus, string]> = [
  ["want_to_read", "Want to read"],
  ["reading", "Reading"],
  ["read", "Read"],
  ["did_not_finish", "Did not finish"],
];

/** The rating fields a patron sets, with their labels. */
const RATINGS = [
  ["rating_overall", "Overall"],
  ["rating_story", "Story"],
  ["rating_performance", "Narration"],
] as const;

/** A state with nothing recorded, for a work the patron has not touched. */
const EMPTY: WorkState = {
  is_finished: false,
  rating_overall: null,
  rating_performance: null,
  rating_story: null,
  tags: null,
};

/** Props for {@link StarPicker}. */
type StarPickerProps = {
  /** What the stars rate, for the accessible names. */
  label: string;
  /** Current rating in stars (half stars allowed), or null when unrated. */
  value: number | null;
  /** Whether a save is in flight. */
  disabled: boolean;
  /** Called with the new rating, or null to clear it. */
  onChange: (value: number | null) => void;
};

/**
 * Five star buttons in half stars: a click sets whole stars, a second
 * click on the same star makes it a half star, and a third clears it.
 *
 * @param props - Label, value, disabled flag and change handler.
 */
function StarPicker({ label, value, disabled, onChange }: StarPickerProps) {
  const current = halfStars(value);
  return (
    <span className="inline-flex items-center" role="group" aria-label={`${label} rating`}>
      {[1, 2, 3, 4, 5].map((n) => {
        const next = nextRating(current, n);
        const fill = starFill(current, n);
        return (
          <button
            key={n}
            type="button"
            disabled={disabled}
            aria-pressed={current === n || current === n - 0.5}
            aria-label={next == null ? `Clear ${label} rating` : `${label}: ${next} of 5`}
            onClick={() => onChange(next)}
            className="rounded p-1 text-ink/70 hover:text-teal-text focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50"
          >
            {fill === "half" ? (
              <StarHalf className="h-4 w-4 stroke-[2.25] fill-teal text-teal-text" />
            ) : (
              <Star
                className={cn(
                  "h-4 w-4 stroke-[2.25]",
                  fill === "full" ? "fill-teal text-teal-text" : "fill-transparent",
                )}
              />
            )}
          </button>
        );
      })}
    </span>
  );
}

/** Props for {@link WorkStateEditor}. */
export type WorkStateEditorProps = {
  /** The library work. */
  workId: string;
  /** The patron's stored state, or null when they recorded none. */
  state: WorkState | null;
  /** Called with the stored state after each save. */
  onSaved: (state: WorkState) => void;
  /**
   * The store a ticked review is also posted on (its display name), when
   * the work is held on one; the tick then names it.
   */
  postStore?: string;
};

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
      className="rounded-md border border-ink/20 bg-card px-2 py-1 text-sm text-ink focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50"
    />
  );
}

/** Longest review headline the server keeps, in UTF-8 bytes. */
const MAX_REVIEW_TITLE_BYTES = 256;

/** Longest review text the server keeps, in UTF-8 bytes. */
const MAX_REVIEW_TEXT_BYTES = 8192;

/**
 * The length of `text` in UTF-8 bytes, the unit the server's limits use.
 *
 * @param text - The text.
 * @returns Its UTF-8 length.
 */
function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

/**
 * The signed-in patron's own finished flag, shelf, reading dates, ratings,
 * tags and review for a library work, saved as each control changes (tags and the review on
 * their Save). A review is posted on the store only when its tick is on. Give it a `key` of
 * the work id so it starts over for another work.
 *
 * @param props - Work id, stored state and save callback.
 */
export function WorkStateEditor({ workId, state, onSaved, postStore }: WorkStateEditorProps) {
  const stored = state ?? EMPTY;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [tags, setTags] = useState(stored.tags ?? "");
  const [reviewTitle, setReviewTitle] = useState(stored.review?.title ?? "");
  const [reviewText, setReviewText] = useState(stored.review?.text ?? "");
  const [postReview, setPostReview] = useState(stored.review?.post_to_store ?? false);

  const save = async (edit: WorkStateEdit) => {
    setBusy(true);
    setError(null);
    try {
      const saved = await putWorkState(workId, edit);
      if (edit.tags !== undefined) setTags(saved.tags ?? "");
      if (edit.review !== undefined) {
        setReviewTitle(saved.review?.title ?? "");
        setReviewText(saved.review?.text ?? "");
        setPostReview(saved.review?.post_to_store ?? false);
      }
      onSaved(saved);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not save");
    } finally {
      setBusy(false);
    }
  };

  const tagsChanged = tags.trim().split(/\s+/).join(" ") !== (stored.tags ?? "");
  const reviewChanged =
    reviewText.trim() !== (stored.review?.text ?? "") ||
    reviewTitle.trim() !== (stored.review?.title ?? "") ||
    postReview !== (stored.review?.post_to_store ?? false);
  const postLabel = postStore ? `Also post on ${postStore}` : "Also post on my store account";
  // The server's limits count UTF-8 bytes, which `maxLength` does not.
  const reviewLimit =
    utf8Bytes(reviewTitle.trim()) > MAX_REVIEW_TITLE_BYTES
      ? `The headline is too long (at most ${MAX_REVIEW_TITLE_BYTES} bytes).`
      : utf8Bytes(reviewText.trim()) > MAX_REVIEW_TEXT_BYTES
        ? `The review is too long (at most ${MAX_REVIEW_TEXT_BYTES} bytes).`
        : null;

  return (
    <div className="mt-5 space-y-3 border-t border-ink/10 pt-4">
      <p className="text-xs font-semibold uppercase tracking-wide text-ink/70">Your copy</p>
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
        <Button
          type="button"
          variant={stored.is_finished ? "secondary" : "ghost"}
          disabled={busy}
          aria-pressed={stored.is_finished}
          onClick={() => void save({ is_finished: !stored.is_finished })}
        >
          <Check className="h-4 w-4" />
          {stored.is_finished ? "Finished" : "Mark finished"}
        </Button>
        {RATINGS.map(([field, label]) => (
          <span key={field} className="inline-flex items-center gap-2 text-sm text-ink/70">
            {label}
            <StarPicker
              label={label}
              value={stored[field]}
              disabled={busy}
              onChange={(value) => void save({ [field]: value })}
            />
          </span>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm text-ink/70">
        <label className="inline-flex items-center gap-2">
          Shelf
          <select
            value={stored.reading_status ?? ""}
            disabled={busy}
            aria-label="Your shelf"
            onChange={(e) =>
              void save({
                reading_status: e.target.value === "" ? null : (e.target.value as ReadingStatus),
              })
            }
            className="rounded-md border border-ink/20 bg-card px-2 py-1 text-sm text-ink focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50"
          >
            <option value="">None</option>
            {SHELVES.map(([status, label]) => (
              <option key={status} value={status}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label className="inline-flex items-center gap-2">
          Started
          <DayInput
            key={stored.started_on ?? ""}
            label="The day you started"
            value={stored.started_on ?? null}
            disabled={busy}
            onCommit={(day) => void save({ started_on: day })}
          />
        </label>
        <label className="inline-flex items-center gap-2">
          Finished
          <DayInput
            key={stored.finished_on ?? ""}
            label="The day you finished"
            value={stored.finished_on ?? null}
            disabled={busy}
            onCommit={(day) => void save({ finished_on: day })}
          />
        </label>
      </div>
      <form
        className="flex items-center gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          const trimmed = tags.trim();
          void save({ tags: trimmed === "" ? null : trimmed });
        }}
      >
        <Input
          value={tags}
          onChange={(e) => setTags(e.target.value)}
          placeholder="Tags, separated by spaces"
          aria-label="Your tags"
          maxLength={1024}
          disabled={busy}
        />
        <Button type="submit" variant="secondary" disabled={busy || !tagsChanged}>
          Save
        </Button>
      </form>
      <form
        className="space-y-2"
        onSubmit={(e) => {
          e.preventDefault();
          const text = reviewText.trim();
          const title = reviewTitle.trim();
          void save({
            review:
              text === ""
                ? null
                : { title: title === "" ? null : title, text, post_to_store: postReview },
          });
        }}
      >
        <Input
          value={reviewTitle}
          onChange={(e) => setReviewTitle(e.target.value)}
          placeholder="Review headline (optional)"
          aria-label="Your review headline"
          maxLength={MAX_REVIEW_TITLE_BYTES}
          disabled={busy}
        />
        <textarea
          value={reviewText}
          onChange={(e) => setReviewText(e.target.value)}
          placeholder="Your review"
          aria-label="Your review"
          maxLength={MAX_REVIEW_TEXT_BYTES}
          rows={3}
          disabled={busy}
          className="w-full rounded-md border border-ink/20 bg-card px-3 py-2 text-sm text-ink placeholder:text-ink/70 focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50"
        />
        <div className="flex flex-wrap items-center justify-between gap-2">
          <label className="flex items-center gap-2 text-sm text-ink/70">
            <input
              type="checkbox"
              checked={postReview}
              disabled={busy}
              onChange={(e) => setPostReview(e.target.checked)}
            />
            {postLabel}
          </label>
          <Button
            type="submit"
            variant="secondary"
            disabled={busy || !reviewChanged || reviewLimit !== null}
          >
            Save review
          </Button>
        </div>
      </form>
      {reviewLimit ? <p className="text-sm text-brick-text">{reviewLimit}</p> : null}
      {error ? <p className="text-sm text-brick-text">{error}</p> : null}
    </div>
  );
}
