/**
 * Whether a bar over a scrolled page is out of the way.
 *
 * @module
 */

/** What a turn of the scroll has to be to count, in CSS pixels. */
const TURN_PX = 8;

/** Where a page was when it last turned, and whether its bar is away. */
export interface Scrolled {
  /** How far the page was scrolled then, in CSS pixels. */
  at: number;
  /** Whether the bar is out of the way. */
  away: boolean;
}

/**
 * Follows a scroll: a bar goes away as the page moves on past it, and comes
 * back as soon as the page moves the other way, or is at its top.
 *
 * @param was - What the scroll before said.
 * @param top - How far the page is scrolled now, in CSS pixels.
 * @param bar - The height of the bar, in CSS pixels.
 * @returns What it says now.
 */
export function scrolledPast(was: Scrolled, top: number, bar: number): Scrolled {
  if (top <= bar) return { at: top, away: false };
  // On in the same direction, the turn is measured from the furthest point.
  if (was.away ? top >= was.at : top <= was.at) return { at: top, away: was.away };
  return Math.abs(top - was.at) < TURN_PX ? was : { at: top, away: !was.away };
}
