/**
 * The classic theme's email values.
 *
 * Generated from crates/bookclerk-theme/src/classic.json. Do not edit; run
 * `UPDATE_THEME=1 cargo test -p bookclerk-theme`.
 *
 * @module
 */

/** Classic email colours, fonts and corner radius. */
export const CLASSIC = {
  page: "#fbf7ee",
  card: "#fffdf7",
  panel: "#f3e5c6",
  text: "#0b3553",
  mutedText: "#4a5d6b",
  accent: "#c84a34",
  line: "#e7d3ac",
  buttonBackground: "#0b3553",
  buttonText: "#fbf7ee",
  headingFont: "Literata, Georgia, 'Times New Roman', serif",
  bodyFont:
    "'Source Sans 3', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif",
  cornerRadiusPx: 6,
} as const;
