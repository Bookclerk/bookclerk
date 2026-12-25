/**
 * The looks the players' buttons and rows share, as class names.
 */
import { cn } from "@/lib/utils";

/** The ring around whatever the keyboard is on, on the players' dark ground. */
export const playerFocus =
  "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-player-text";

/** A button of the players that says what it does in words. */
export const playerButton = cn(
  "inline-flex min-h-11 items-center justify-center gap-2 rounded-lg px-3.5 font-semibold whitespace-nowrap text-player-text transition-colors hover:bg-player-text/10 disabled:opacity-40",
  playerFocus,
);

/** The same button, filled in so it stands out. */
export const playerButtonLit =
  "bg-player-text text-player-panel hover:bg-player-text/85 hover:text-player-panel";

/** The line between two rows of a list. */
export const playerLine = "border-t border-player-text/15";
