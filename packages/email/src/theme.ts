/**
 * Bookclerk's mail theme: colours and type from the website's and web app's
 * palette (`tools/site/src/site.css`, `ui/src/index.css`). A library index
 * card on paper, ink text, a brick rule across the card's top and the
 * site's ink primary button. Fonts are stacks every mail client has; no web
 * font is fetched.
 *
 * @module
 */

/** Brand colours. */
export const palette = {
  /** Page background (`--paper`). */
  paper: "#fbf7ee",
  /** Card background (`--index-card`). */
  card: "#fffdf7",
  /** Introduction panel (`--parchment`). */
  parchment: "#f3e5c6",
  /** Body text and the button's fill (`--ink`); paper on ink is 13:1. */
  ink: "#0b3553",
  /** Secondary text on paper, 7:1. */
  muted: "#4a5d6b",
  /** The card's top rule (`--brick`). */
  brick: "#c84a34",
  /** Hairlines (`--fold`). */
  line: "#e7d3ac",
} as const;

/** The serif the website sets headings in (Literata), then serifs every mail client has. */
export const SERIF_STACK = "Literata, Georgia, 'Times New Roman', serif";

/** The website's body face (Source Sans 3), then sans-serifs every mail client has. */
export const FONT_STACK =
  "'Source Sans 3', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif";

/** Width of the message column, in pixels. */
export const CONTENT_WIDTH = 560;

/** Bookclerk's own site, linked from every footer. */
export const BOOKCLERK_SITE = "https://bookclerk.app";
