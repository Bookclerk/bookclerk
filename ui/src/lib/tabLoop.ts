/**
 * Keeps the Tab key going round a dialog instead of leaving it.
 *
 * @module
 */

/** What can take the keyboard, before asking whether Tab stops there. */
const CONTROLS =
  "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href]";

/**
 * Where a press of Tab has to be sent to stay inside a dialog.
 *
 * Tab stops at neither a control taken out of its order (all tabs of a
 * list but the chosen one) nor one a small screen leaves out, which has no
 * box, so neither counts as the first or the last.
 *
 * @param dialog - The dialog.
 * @param back - Whether Shift is held.
 * @returns What takes the keyboard; `null` to let the browser move it.
 */
export function tabLoopTarget(dialog: HTMLElement, back: boolean): HTMLElement | null {
  const stops = [...dialog.querySelectorAll<HTMLElement>(CONTROLS)].filter(
    (control) => control.tabIndex >= 0 && control.getClientRects().length > 0,
  );
  const first = stops[0];
  const last = stops[stops.length - 1];
  const active = document.activeElement;
  if (!first || !last) return dialog;
  if (!dialog.contains(active)) return first;
  if (back) return active === first || active === dialog ? last : null;
  return active === last ? first : null;
}
