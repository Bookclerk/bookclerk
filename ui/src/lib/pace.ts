/**
 * Display helpers for a store account's download pace on the Accounts page.
 *
 * @module
 */
import type { PortalPace } from "@/lib/api";

/**
 * A time as the reader's local clock shows it ("14:05"), or with the date
 * when it is not today.
 *
 * @param iso - An RFC 3339 time.
 * @param now - The current time (today's date decides the format).
 * @returns The time for display.
 */
export function shortTime(iso: string, now: Date = new Date()): string {
  const at = new Date(iso);
  const sameDay = at.toDateString() === now.toDateString();
  return sameDay
    ? at.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })
    : at.toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
}

/**
 * What an account downloaded lately, a person's own downloads included, and
 * when its automatic ones go on. The gap between two downloads is left to the
 * form that sets it.
 *
 * @param pace - The account's pace.
 * @param now - The current time.
 * @returns The line.
 */
export function paceSummary(pace: PortalPace, now: Date = new Date()): string {
  const { downloads_last_day: done, downloads_per_day: most } = pace;
  const downloads = (most ?? done) === 1 ? "download" : "downloads";
  const counted =
    most === null
      ? `${done} ${downloads} in the last 24 hours, with no daily limit.`
      : `${done} of ${most} ${downloads} in the last 24 hours.`;
  if (pace.cooldown_until) {
    return `${counted} Paused by the store until ${shortTime(pace.cooldown_until, now)}.`;
  }
  if (pace.next_automatic_at) {
    return `${counted} Next automatic one at ${shortTime(pace.next_automatic_at, now)}.`;
  }
  return counted;
}
