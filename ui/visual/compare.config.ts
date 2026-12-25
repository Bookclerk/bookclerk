/**
 * Playwright configuration that compares recorded screenshots with the
 * approved ones (compare.check.ts), after playwright.config.ts recorded
 * them.
 *
 * It takes everything it can from the recording configuration (viewports,
 * where baselines and results go, the allowed difference), but opens no page,
 * so it starts no page server and no browser.
 */
import { defineConfig } from "@playwright/test";
import recording from "./playwright.config.ts";

/** The parts of the recording configuration that only matter to open pages. */
const {
  webServer: _webServer,
  globalTeardown: _globalTeardown,
  expect: recordingExpect,
  ...shared
} = recording;

export default defineConfig({
  ...shared,
  testMatch: "compare.check.ts",
  // A picture without an approved one fails and is never written beside the
  // approved ones.
  updateSnapshots: "none",
  // Playwright's default of half the cores is for tests that also run a
  // browser; these only read files.
  workers: "100%",
  expect: {
    // The same comparer as `toHaveScreenshot`, with the same limit and the
    // same default per-pixel colour threshold.
    toMatchSnapshot: { maxDiffPixels: recordingExpect?.toHaveScreenshot?.maxDiffPixels },
  },
});
