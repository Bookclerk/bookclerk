import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

/** The app's sources. */
const SRC = join(__dirname, "..");

/** Panels whose first read is made another way than by `useLoad`. */
const READS_OTHERWISE = new Map([
  ["components/DiscoverPage.tsx", "an effect reads the feed with the wishlist"],
  ["components/LibraryPage.tsx", "an effect reads the works with the counts"],
  ["components/settings/usePatronRefresh.ts", "SettingsPage reads the patrons"],
  ["components/settings/usePendingRecoveries.ts", "an effect calls its reload"],
  ["lib/usePlayerExtras.ts", "an effect reads each new book"],
]);

// A socket that opens skips the topics that did not change since the page
// asked who is signed in, so a panel that leaves its first read to
// `useLiveRefresh` would stay empty.
describe("panels that follow live updates", () => {
  const panels = readdirSync(SRC, { recursive: true, encoding: "utf8" })
    .map((file) => file.replaceAll("\\", "/"))
    .filter((file) => /\.tsx?$/.test(file) && !/\.test\.tsx?$/.test(file) && file !== "lib/live.ts")
    .map((file) => ({ file, text: readFileSync(join(SRC, file), "utf8") }))
    .filter(({ text }) => text.includes("useLiveRefresh("));

  it("are found", () => {
    expect(panels.map(({ file }) => file)).toContain("components/NotificationBell.tsx");
    for (const file of READS_OTHERWISE.keys()) {
      expect(panels.map((panel) => panel.file)).toContain(file);
    }
  });

  it.each(panels.filter(({ file }) => !READS_OTHERWISE.has(file)))(
    "$file makes its own first read",
    ({ text }) => {
      expect(text).toMatch(/\buseLoad(On)?\(/);
    },
  );
});
