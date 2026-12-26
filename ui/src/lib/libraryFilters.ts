/**
 * Formats runtime minutes as `Xh Ym` (or `—` when unknown).
 *
 * @param minutes - Length in minutes, or `null`.
 * @returns Human-readable duration.
 */
export function formatDuration(minutes: number | null): string {
  if (minutes == null || minutes <= 0) return "—";
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  if (h === 0) return `${m}m`;
  if (m === 0) return `${h}h`;
  return `${h}h ${m}m`;
}

/** A date with no time, or with midnight UTC for one. */
const DAY_ONLY = /^\d{4}-\d{2}-\d{2}(?:[T ]00:00(?::00(?:\.0+)?)?(?:Z|\+00:00))?$/;

/**
 * Formats an ISO date for library tables. A day without a time
 * (`2023-05-02`, or midnight UTC, which is how stores give a publication
 * date) is that day everywhere, not the evening before in zones behind UTC.
 *
 * @param iso - ISO timestamp or date, or `null`.
 * @returns Locale short date, raw string on parse failure, or `—`.
 */
export function formatDate(iso: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    timeZone: DAY_ONLY.test(iso.trim()) ? "UTC" : undefined,
  });
}
