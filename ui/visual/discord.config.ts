// Local shortcut without the website, collector, Storybook and Vite servers.
// The normal visual project automatically records the same spec in CI.
import { defineConfig } from "@playwright/test";
import config from "./playwright.config.ts";

export default defineConfig({
  ...config,
  testMatch: "discord.spec.ts",
  webServer: [],
});
