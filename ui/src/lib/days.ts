/**
 * Checks on the reading days a patron types in the work state editor: the
 * server keeps a start or finish day as a `YYYY-MM-DD` date from year 1000 on.
 */

/**
 * Whether `day` is one the server keeps: empty (cleared) or a full
 * `YYYY-MM-DD` date from year 1000 on. A date input reports partial years
 * such as `0002-03-04` while the year is typed.
 *
 * @param day - The input's value.
 * @returns True when the value can be saved.
 */
export function isSavableDay(day: string): boolean {
  return day === "" || (/^\d{4}-\d{2}-\d{2}$/.test(day) && Number(day.slice(0, 4)) >= 1000);
}
