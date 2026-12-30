/**
 * The look of Bookclerk's mail. The library chooses a theme and the host
 * hands its email colours, fonts and logo to the notifier with each message;
 * without one, mail uses the classic look: a library index card on paper,
 * ink text, a brick rule across the card's top and an ink button. Fonts are
 * stacks a mail client already has; no web font is fetched.
 *
 * Every value goes into inline styles, never into a style sheet or a CSS
 * variable, which mail clients drop.
 *
 * @module
 */

import { CLASSIC } from "./classic.generated.ts";

/** A theme's logo, drawn in place of the mark and the name. */
export interface EmailLogo {
  /** Width in pixels as drawn. */
  readonly width: number;
  /** Height in pixels as drawn. */
  readonly height: number;
  /** What it says. */
  readonly alt: string;
}

/** The values the layout is drawn with. Colours are `#rrggbb`. */
export interface EmailTheme {
  /** Behind everything. */
  readonly page: string;
  /** Behind the message. */
  readonly card: string;
  /** Behind the introduction. */
  readonly panel: string;
  /** Body text and headings. */
  readonly text: string;
  /** Secondary text and the footer. */
  readonly mutedText: string;
  /** The rule across the card's top. */
  readonly accent: string;
  /** Hairlines between fields. */
  readonly line: string;
  /** The button's fill. */
  readonly buttonBackground: string;
  /** The button's label. */
  readonly buttonText: string;
  /** `font-family` of headings. */
  readonly headingFont: string;
  /** `font-family` of everything else. */
  readonly bodyFont: string;
  /** Corner radius of cards and buttons, in pixels. */
  readonly cornerRadiusPx: number;
  /** The logo; the Bookclerk mark and name when absent. */
  readonly logo?: EmailLogo | undefined;
}

/** Bookclerk's own look, used when the host names no theme. */
export const CLASSIC_THEME: EmailTheme = CLASSIC;

/** Height the header draws the mark or a theme's logo at, in pixels. */
export const LOGO_HEIGHT = 30;

/** Width of the largest logo the header has room for, in pixels. */
const LOGO_MAX_WIDTH = 240;

/**
 * The size a logo is drawn at: {@link LOGO_HEIGHT} high, or lower when it
 * would be too wide for the header.
 *
 * @param width - The image's width in pixels.
 * @param height - The image's height in pixels.
 * @returns The drawn size, in whole pixels.
 */
export function logoSize(width: number, height: number): { width: number; height: number } {
  const scale = Math.min(LOGO_HEIGHT / height, LOGO_MAX_WIDTH / width);
  return { width: Math.round(width * scale), height: Math.round(height * scale) };
}

/** Width of the message column, in pixels. */
export const CONTENT_WIDTH = 560;

/** Bookclerk's own site, linked from every footer. */
export const BOOKCLERK_SITE = "https://bookclerk.app";
