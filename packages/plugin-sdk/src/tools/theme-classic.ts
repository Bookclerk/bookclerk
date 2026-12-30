/**
 * The classic theme, which fills what a theme leaves out.
 *
 * Generated from crates/bookclerk-theme/src/classic.json. Do not edit; run
 * `UPDATE_THEME=1 cargo test -p bookclerk-theme`.
 */

/** The classic theme's colors by section and role; other keys are not listed. */
export const CLASSIC_THEME = JSON.parse(`{
  "schemaVersion": 1,
  "light": {
    "page": "#fbf7ee",
    "bar": "#fffefa",
    "card": "#fffefa",
    "cardInset": "#f6f1e4",
    "control": "#fffefa",
    "panel": "#f3e5c6",
    "panelStrong": "#e7d3ac",
    "text": "#0b3553",
    "textSoft": "#1a4a6b",
    "accent": "#3d7f7a",
    "accentText": "#2a635e",
    "attention": "#c84a34",
    "attentionText": "#a33b28",
    "attentionOnText": "#ec8a6f",
    "scrim": "#0b3553",
    "scrimOpacity": 40
  },
  "dark": {
    "page": "#121c26",
    "bar": "#182430",
    "card": "#1f2d3a",
    "cardInset": "#283746",
    "control": "#2b3a49",
    "panel": "#1a2834",
    "panelStrong": "#243240",
    "text": "#f3e5c6",
    "textSoft": "#d4c4a0",
    "accent": "#5aa8a2",
    "accentText": "#7cc4be",
    "attention": "#e06a52",
    "attentionText": "#ec8a75",
    "attentionOnText": "#a33b28",
    "scrim": "#000000",
    "scrimOpacity": 72
  },
  "player": {
    "page": "#0d1620",
    "bar": "#17222d",
    "panel": "#1d2a37",
    "text": "#fbf7ee",
    "textSoft": "#d9d3c4",
    "accent": "#ec8a6f",
    "mark": "#f4c95d"
  },
  "typography": {
    "heading": ["Literata", "Iowan Old Style", "Palatino Linotype", "Palatino", "serif"],
    "body": ["Source Sans 3", "Segoe UI", "Candara", "sans-serif"]
  },
  "corners": "rounded",
  "spacing": "comfortable",
  "email": {
    "page": "#fbf7ee",
    "card": "#fffdf7",
    "panel": "#f3e5c6",
    "text": "#0b3553",
    "mutedText": "#4a5d6b",
    "accent": "#c84a34",
    "line": "#e7d3ac",
    "buttonBackground": "#0b3553",
    "buttonText": "#fbf7ee",
    "heading": ["Literata", "Georgia", "Times New Roman", "serif"],
    "body": [
      "Source Sans 3",
      "-apple-system",
      "BlinkMacSystemFont",
      "Segoe UI",
      "Roboto",
      "Helvetica",
      "Arial",
      "sans-serif"
    ]
  }
}
`) as Record<
  "light" | "dark" | "player" | "email",
  Readonly<Record<string, string>>
>;
