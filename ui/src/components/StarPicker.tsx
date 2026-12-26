import { Star, StarHalf } from "lucide-react";
import { halfStars, nextRating, starFill } from "@/lib/halfStars";
import { cn } from "@/lib/utils";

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
export function StarPicker({ label, value, disabled, onChange }: StarPickerProps) {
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
            className="inline-flex h-10 w-9 items-center justify-center rounded-sm text-ink/70 hover:text-teal-text focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50"
          >
            {fill === "half" ? (
              <StarHalf className="h-6 w-6 stroke-[2.25] fill-teal text-teal-text" />
            ) : (
              <Star
                className={cn(
                  "h-6 w-6 stroke-[2.25]",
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
