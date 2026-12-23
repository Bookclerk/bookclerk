import type { MouseEvent } from "react";

/**
 * Makes a link open its page inside the app at once, while a modified or
 * middle click still opens it in a new tab or window.
 *
 * @param open - Opens the page in the app.
 * @returns A click handler for an `<a>`.
 */
export function inAppClick(open: () => void): (e: MouseEvent<HTMLAnchorElement>) => void {
  return (e) => {
    if (e.defaultPrevented || e.button !== 0) return;
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    open();
  };
}
