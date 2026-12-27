import { afterEach, describe, expect, it, vi } from "vitest";
import { formatDate } from "@/lib/libraryFilters";

/**
 * What {@link formatDate} should write for a UTC day, in this locale.
 *
 * @param iso - A moment of that day.
 * @returns The day.
 */
function day(iso: string): string {
  return new Date(iso).toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });
}

describe("formatDate", () => {
  afterEach(() => vi.unstubAllEnvs());

  it("keeps a day without a time on that day, west and east of UTC", () => {
    const may2 = day("2023-05-02T12:00:00Z");
    for (const zone of ["America/Los_Angeles", "UTC", "Pacific/Auckland"]) {
      vi.stubEnv("TZ", zone);
      for (const iso of ["2023-05-02", "2023-05-02T00:00:00Z", "2023-05-02T00:00:00.000+00:00"]) {
        expect(formatDate(iso), `${iso} in ${zone}`).toBe(may2);
      }
    }
  });

  it("shows a moment in the reader's zone", () => {
    vi.stubEnv("TZ", "America/Los_Angeles");
    expect(formatDate("2023-05-02T03:00:00Z")).toBe(day("2023-05-01T12:00:00Z"));
  });

  it("says when there is no date, and keeps what is none", () => {
    expect(formatDate(null)).toBe("—");
    expect(formatDate("soon")).toBe("soon");
  });
});
