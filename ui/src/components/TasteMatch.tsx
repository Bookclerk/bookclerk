import { useContext } from "react";
import { PreferencesContext } from "@/components/preferencesContext";
import { shownMatch, type MatchProgress } from "@/lib/tasteMatch";
import { cn } from "@/lib/utils";

/** The mark's icon: a small taste radar, as large as the text beside it. */
export function RadarIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" className="h-[1em] w-[1em] shrink-0">
      <path
        d="M12 2l8.7 5v10L12 22l-8.7-5V7z"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinejoin="round"
      />
      <path d="M12 6.5l5.4 2.6-.6 5.6L12 17l-3.4-3.2L7 9.4z" fill="currentColor" />
    </svg>
  );
}

/** What {@link TasteMatch} shows. */
export type TasteMatchProps = {
  /** The match, 0 to 100; nothing is drawn without one. */
  match: number | null | undefined;
  /** Where the viewer is in the book; nothing is drawn once they started it. */
  progress?: MatchProgress | null;
  /** Writes "83% match with your taste" out instead of "83%". */
  words?: boolean;
  /** Set over a cover's shade or another always dark ground. */
  onDark?: boolean;
  /** Makes the mark a button, such as one that goes to the taste radar. */
  onOpen?: () => void;
  /** For a series or a person: the match is the average of their books. */
  of?: "books";
  /** Classes for the mark. */
  className?: string;
};

/**
 * How well a book matches the viewer's taste: a small radar and a
 * percentage, in the size of the text around it. Nothing is drawn for a book
 * whose match is not known, for one the viewer has started, and for a viewer
 * who turned the mark off in Preferences.
 *
 * @param props - The match, and how to show it.
 */
export function TasteMatch({
  match,
  progress,
  words = false,
  onDark = false,
  onOpen,
  of,
  className,
}: TasteMatchProps) {
  const hidden = useContext(PreferencesContext)?.tasteMatchShown === false;
  const percent = shownMatch(match, progress);
  if (hidden || percent === null) return null;
  const meaning = of === "books" ? "average match with your taste" : "match with your taste";
  const content = (
    <>
      <RadarIcon />
      {percent}%{/* A real space, or a screen reader runs the number and words together. */}
      {words ? ` ${meaning}` : <span className="sr-only"> {meaning}</span>}
    </>
  );
  const looks = cn(
    // Positioned, so that the words for screen readers stay in the mark: in
    // a sideways shelf they would otherwise widen the page.
    "relative inline-flex shrink-0 items-center gap-[0.3em] font-semibold tabular-nums",
    onDark ? "text-[#a8dcd6]" : "text-teal-text",
    className,
  );
  return onOpen ? (
    <button
      type="button"
      onClick={onOpen}
      className={cn(
        looks,
        "rounded-md hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-current pointer-coarse:min-h-11",
      )}
    >
      {content}
    </button>
  ) : (
    <span className={looks} title={words ? undefined : `${percent}% ${meaning}`}>
      {content}
    </span>
  );
}
