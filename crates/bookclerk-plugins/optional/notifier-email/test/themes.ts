/**
 * Looks as the host sends them with a message, for the tests.
 *
 * @module
 */

import type { MessageTheme } from "@bookclerk/plugin-sdk/workerd";
import { CLASSIC_THEME } from "@bookclerk/email/theme";

/** No theme: every value unset, as the wire carries it. */
export const NO_THEME: MessageTheme = {
  revision: "",
  name: "",
  page: "",
  card: "",
  panel: "",
  text: "",
  mutedText: "",
  accent: "",
  line: "",
  buttonBackground: "",
  buttonText: "",
  headingFont: "",
  bodyFont: "",
  cornerRadiusPx: 0,
  logo: { png: new Uint8Array(), width: 0, height: 0, alt: "" },
};

/** The classic theme, which the host sends while no other is chosen. */
export const CLASSIC: MessageTheme = {
  ...NO_THEME,
  revision: "0c".repeat(32),
  name: "Bookclerk classic",
  page: CLASSIC_THEME.page,
  card: CLASSIC_THEME.card,
  panel: CLASSIC_THEME.panel,
  text: CLASSIC_THEME.text,
  mutedText: CLASSIC_THEME.mutedText,
  accent: CLASSIC_THEME.accent,
  line: CLASSIC_THEME.line,
  buttonBackground: CLASSIC_THEME.buttonBackground,
  buttonText: CLASSIC_THEME.buttonText,
  headingFont: CLASSIC_THEME.headingFont,
  bodyFont: CLASSIC_THEME.bodyFont,
  cornerRadiusPx: CLASSIC_THEME.cornerRadiusPx,
};

/** A theme that changes every value and has a logo. */
export const READING_ROOM: MessageTheme = {
  revision: "1f".repeat(32),
  name: "Reading room",
  page: "#eef3ee",
  card: "#ffffff",
  panel: "#d9e6da",
  text: "#1d2b21",
  mutedText: "#4c5f52",
  accent: "#2f7d4f",
  line: "#c5d3c7",
  buttonBackground: "#24603c",
  buttonText: "#f6fbf6",
  headingFont: "'Palatino Linotype', Palatino, Georgia, serif",
  bodyFont: "Verdana, Arial, sans-serif",
  cornerRadiusPx: 0,
  logo: { png: Uint8Array.of(0x89, 0x50, 0x4e, 0x47), width: 400, height: 100, alt: "Elm Street" },
};
