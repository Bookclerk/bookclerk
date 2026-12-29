/**
 * Where the tabs of a page's heading go, and whether its layouts are named.
 *
 * @module
 */

/** The widths of a heading's parts, in CSS pixels. */
export interface HeadingWidths {
  /** What the heading has for all of them. */
  room: number;
  /** Between two parts. */
  gap: number;
  /** The page's name. */
  name: number;
  /** The tabs. */
  tabs: number;
  /** The buttons, with the layouts named and with their icons alone. */
  actions: { full: number; icons: number };
}

/** How a heading is laid out. */
export interface HeadingFit {
  /** Whether the tabs share the line of the page's name. */
  tabs: "beside" | "below";
  /** Whether the layouts show their names. */
  labels: "full" | "icons";
}

/**
 * Lays a heading out by what fits. The tabs stay beside the name before the
 * layouts keep their names, which their icons also tell.
 *
 * @param widths - What each part needs.
 * @returns The layout.
 */
export function headingFit(widths: HeadingWidths): HeadingFit {
  const { room, gap, name, tabs, actions } = widths;
  const beside = name + tabs + 2 * gap;
  if (beside + actions.full <= room) return { tabs: "beside", labels: "full" };
  if (beside + actions.icons <= room) return { tabs: "beside", labels: "icons" };
  return { tabs: "below", labels: name + gap + actions.full <= room ? "full" : "icons" };
}
