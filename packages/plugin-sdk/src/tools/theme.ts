/**
 * Checks a theme package's `theme.json` and logos with the host's rules and
 * messages (`theme-cases.json`; the host's own check is the `bookclerk-theme`
 * crate).
 */

import fs from "node:fs";
import path from "node:path";
import { CLASSIC_THEME } from "./theme-classic.js";
import { isPackageFile, type Manifest } from "./validate.js";

/** Longest `theme.json`, in bytes. */
const MAX_THEME_BYTES = 16 * 1024;
/** Largest logo file, in bytes. */
const MAX_LOGO_BYTES = 32 * 1024;
/** Smallest logo height, in pixels. */
const MIN_LOGO_HEIGHT = 30;
/** Largest logo width or height, in pixels. */
const MAX_LOGO_SIDE = 1024;
/** Most times wider than high a logo may be. */
const MAX_LOGO_ASPECT = 6;
/** Most font names in a stack. */
const MAX_FAMILIES = 8;
/** Longest font name. */
const MAX_FAMILY_LEN = 48;

/** A parsed JSON object. */
type Json = Record<string, unknown>;
/** A colour's red, green and blue, 0 to 255. */
type Rgb = readonly [number, number, number];

/** The `light` / `dark` colour roles. */
const COLOR_ROLES = [
  "page",
  "bar",
  "card",
  "cardInset",
  "control",
  "panel",
  "panelStrong",
  "text",
  "textSoft",
  "accent",
  "accentText",
  "attention",
  "attentionText",
  "attentionOnText",
  "scrim",
] as const;

/** The `player` colour roles. */
const PLAYER_ROLES = ["page", "bar", "panel", "text", "textSoft", "accent", "mark"] as const;

/** Each `email` colour role, with the `light` role it follows when left out. */
const EMAIL_ROLES = {
  page: "page",
  card: "card",
  panel: "panel",
  text: "text",
  mutedText: "textSoft",
  accent: "attention",
  line: "panelStrong",
  buttonBackground: "text",
  buttonText: "page",
} as const;

/** Font names CSS reads as keywords. */
const FONT_KEYWORDS: ReadonlySet<string> = new Set([
  "serif",
  "sans-serif",
  "monospace",
  "system-ui",
  "ui-serif",
  "ui-sans-serif",
  "ui-rounded",
  "ui-monospace",
  "-apple-system",
  "BlinkMacSystemFont",
]);

/** Words that mean something else in `font-family`. */
const FONT_RESERVED: ReadonlySet<string> = new Set([
  "inherit",
  "initial",
  "unset",
  "revert",
  "revert-layer",
  "default",
  "none",
]);

/**
 * Builds the error for one value.
 *
 * @param at - Dotted path of the value; empty for the whole document.
 * @param problem - The broken rule.
 * @returns The error to throw.
 */
function refuse(at: string, problem: string): Error {
  return new Error(at === "" ? problem : `${at}: ${problem}`);
}

/**
 * Whether a value is a JSON object.
 *
 * @param value - Any JSON value.
 * @returns True for an object that is not an array.
 */
function isObject(value: unknown): value is Json {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Refuses half of a surrogate pair while `JSON.parse` reads a file. It is no
 * character, and the host refuses the file.
 *
 * @param key - A value's key.
 * @param value - The value.
 * @returns The value as it is.
 * @throws {Error} When the key or the text holds one.
 */
function wholeText(key: string, value: unknown): unknown {
  const half = /[\ud800-\udfff]/u;
  if (half.test(key) || (typeof value === "string" && half.test(value))) {
    throw new Error("half of a surrogate pair");
  }
  return value;
}

/**
 * Reads an optional section.
 *
 * @param document - The object holding it.
 * @param key - Its key, also its path.
 * @param known - Keys it may have.
 * @returns The section, empty when absent.
 * @throws {Error} When it is not an object or has an unknown key.
 */
function section(document: Json, key: string, known: readonly string[]): Json {
  const value = Object.hasOwn(document, key) ? document[key] : {};
  if (!isObject(value)) throw refuse(key, "must be an object");
  refuseUnknown(value, key, known);
  return value;
}

/**
 * Refuses keys the format does not have.
 *
 * @param object - The object to look at.
 * @param at - Its path.
 * @param known - Keys it may have.
 * @throws {Error} When it has another key.
 */
function refuseUnknown(object: Json, at: string, known: readonly string[]): void {
  const other = Object.keys(object)
    .sort()
    .find((key) => !known.includes(key));
  if (other !== undefined) throw refuse(at === "" ? other : `${at}.${other}`, "unknown key");
}

/**
 * Reads a text value.
 *
 * @param value - The value.
 * @param at - Its path.
 * @returns The text.
 * @throws {Error} When it is not text.
 */
function text(value: unknown, at: string): string {
  if (typeof value !== "string") throw refuse(at, "must be text");
  return value;
}

/**
 * Reads the listed colours of a section, filling gaps.
 *
 * @param object - The section.
 * @param at - Its path.
 * @param roles - Roles to read.
 * @param fallback - Gives a role's colour when the section leaves it out.
 * @returns The colours by role, lower case.
 * @throws {Error} When a value is not `#rrggbb`.
 */
function colors<R extends string>(
  object: Json,
  at: string,
  roles: readonly R[],
  fallback: (role: R) => string,
): Record<R, string> {
  const out = {} as Record<R, string>;
  for (const role of roles) {
    if (!Object.hasOwn(object, role)) {
      out[role] = fallback(role);
      continue;
    }
    const value = text(object[role], `${at}.${role}`);
    if (!/^#[0-9a-fA-F]{6}$/.test(value) || value.length !== 7) {
      throw refuse(`${at}.${role}`, "must be a color written #rrggbb");
    }
    out[role] = value.toLowerCase();
  }
  return out;
}

/**
 * Checks a font stack.
 *
 * @param object - The section that may hold it.
 * @param at - The section's path.
 * @param key - The stack's key.
 * @throws {Error} When it is not a list of plain names ending in a generic
 *   family.
 */
function checkFonts(object: Json, at: string, key: string): void {
  if (!Object.hasOwn(object, key)) return;
  const value = object[key];
  const where = `${at}.${key}`;
  if (!Array.isArray(value)) throw refuse(where, "must be a list of font names");
  const names = value.map((name) => text(name, where));
  if (names.length === 0 || names.length > MAX_FAMILIES) {
    throw refuse(where, `needs 1 to ${MAX_FAMILIES} font names`);
  }
  const plain = names.every(
    (name) =>
      FONT_KEYWORDS.has(name) ||
      (name.length <= MAX_FAMILY_LEN &&
        /^[A-Za-z](?:[A-Za-z0-9 -]*[A-Za-z0-9])?$/.test(name) &&
        !name.includes("\n") &&
        !FONT_RESERVED.has(name.toLowerCase())),
  );
  if (!plain) {
    throw refuse(
      where,
      `font names are 1 to ${MAX_FAMILY_LEN} letters, digits, spaces and hyphens`,
    );
  }
  if (!["serif", "sans-serif", "monospace"].includes(names[names.length - 1] ?? "")) {
    throw refuse(where, "must end with serif, sans-serif or monospace");
  }
}

/**
 * Checks an optional named choice.
 *
 * @param document - The theme document.
 * @param key - The choice's key.
 * @param choices - Names it may have.
 * @param expected - How the message lists them.
 * @throws {Error} When it is another value.
 */
function checkChoice(
  document: Json,
  key: string,
  choices: readonly string[],
  expected: string,
): void {
  if (!Object.hasOwn(document, key)) return;
  if (!choices.includes(text(document[key], key))) throw refuse(key, `must be ${expected}`);
}

/**
 * Checks a name or description people read.
 *
 * @param label - The text.
 * @param at - Its path.
 * @throws {Error} When it is blank, longer than 64 characters or has a
 *   control character or a mark that breaks a line or changes the direction
 *   of text.
 */
function checkLabel(label: string, at: string): void {
  const marks = /[\p{Cc}\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/u;
  if (label.trim() === "" || [...label].length > 64 || marks.test(label)) {
    throw refuse(
      at,
      "must be one line of 1 to 64 characters, without marks that change the direction of text",
    );
  }
}

/**
 * Splits a colour into its channels.
 *
 * @param color - A checked `#rrggbb`.
 * @returns Red, green and blue.
 */
function channels(color: string): Rgb {
  const value = Number.parseInt(color.slice(1), 16);
  return [value >> 16, (value >> 8) & 255, value & 255];
}

/**
 * WCAG relative luminance.
 *
 * @param color - Channels from 0 to 255; they need not be whole.
 * @returns 0 for black to 1 for white.
 */
function luminance(color: Rgb): number {
  const [r, g, b] = color.map((channel) => {
    const value = channel / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/**
 * WCAG contrast of one colour, drawn at part opacity, on another.
 *
 * @param color - The colour on top.
 * @param surface - The colour behind it.
 * @param share - Its opacity, 0 to 1.
 * @returns The ratio, 1 to 21.
 */
function contrast(color: string, surface: string, share = 1): number {
  const under = channels(surface);
  const top = channels(color).map(
    (channel, i) => channel * share + (under[i] ?? 0) * (1 - share),
  ) as unknown as Rgb;
  const [a, b] = [luminance(top), luminance(under)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

/**
 * Refuses a pair of colours that are too close.
 *
 * @param palette - Colours by role.
 * @param at - The palette's path.
 * @param role - The colour on top.
 * @param on - The colour behind it.
 * @param needed - The least contrast.
 * @param share - The top colour's opacity, 0 to 1.
 * @throws {Error} When the contrast is lower.
 */
function checkPair(
  palette: Readonly<Record<string, string>>,
  at: string,
  role: string,
  on: string,
  needed: number,
  share = 1,
): void {
  const found = contrast(palette[role] ?? "", palette[on] ?? "", share);
  if (found >= needed) return;
  const faded = share === 1 ? "" : ` at ${Math.round(share * 100)}% opacity`;
  throw refuse(
    `${at}.${role}`,
    `contrast with ${at}.${on}${faded} is ${found.toFixed(2)}, needs ${needed}`,
  );
}

/**
 * Checks one mode's colours against each other.
 *
 * @param palette - Colours by role.
 * @param at - `light` or `dark`.
 * @throws {Error} When a pair is too close, or the mode is the wrong way
 *   round.
 */
function checkMode(palette: Readonly<Record<string, string>>, at: "light" | "dark"): void {
  const pageIsLighter =
    luminance(channels(palette.page ?? "")) > luminance(channels(palette.text ?? ""));
  if (pageIsLighter !== (at === "light")) {
    throw refuse(`${at}.page`, `must be ${at === "light" ? "lighter" : "darker"} than the text`);
  }
  for (const on of ["page", "bar", "card", "cardInset", "control", "panel"]) {
    checkPair(palette, at, "text", on, 4.5, 0.7);
    checkPair(palette, at, "accentText", on, 4.5);
    checkPair(palette, at, "attentionText", on, 4.5);
    checkPair(palette, at, "accent", on, 3);
    checkPair(palette, at, "attention", on, 3);
  }
  checkPair(palette, at, "text", "panelStrong", 4.5);
  checkPair(palette, at, "textSoft", "page", 4.5);
  checkPair(palette, at, "attentionOnText", "text", 3);
  checkPair(palette, at, "attentionOnText", "textSoft", 3);
}

/**
 * Checks a theme document.
 *
 * Values it leaves out come from the classic theme, and the contrast rules
 * apply to the filled-in colours.
 *
 * @param bytes - The file.
 * @returns The logo files it names, each once, relative to the package.
 * @throws {Error} Naming the first value that breaks a rule.
 *
 * @example
 * ```ts
 * checkThemeDocument(new TextEncoder().encode('{ "schemaVersion": 1 }')); // []
 * ```
 */
export function checkThemeDocument(bytes: Uint8Array): string[] {
  if (bytes.length > MAX_THEME_BYTES) {
    throw refuse("", `the file is larger than ${MAX_THEME_BYTES} bytes`);
  }
  let document: unknown;
  try {
    document = JSON.parse(
      new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes),
      wholeText,
    );
  } catch {
    throw refuse("", "not valid JSON");
  }
  if (!isObject(document)) throw refuse("", "must be an object");
  if (!Object.hasOwn(document, "schemaVersion")) throw refuse("schemaVersion", "missing");
  if (document.schemaVersion !== 1) {
    throw refuse("schemaVersion", "must be 1, the theme format this version of Bookclerk reads");
  }
  refuseUnknown(document, "", [
    "$schema",
    "schemaVersion",
    "light",
    "dark",
    "player",
    "typography",
    "corners",
    "spacing",
    "logos",
    "email",
  ]);
  if (Object.hasOwn(document, "$schema")) text(document.$schema, "$schema");

  const classic = CLASSIC_THEME;
  const mode = (at: "light" | "dark"): Record<(typeof COLOR_ROLES)[number], string> => {
    const object = section(document, at, [...COLOR_ROLES, "scrimOpacity"]);
    const palette = colors(object, at, COLOR_ROLES, (role) => classic[at][role] ?? "");
    const opacity = object.scrimOpacity;
    if (
      Object.hasOwn(object, "scrimOpacity") &&
      !(Number.isInteger(opacity) && Number(opacity) >= 30 && Number(opacity) <= 85)
    ) {
      throw refuse(`${at}.scrimOpacity`, "must be a whole number from 30 to 85");
    }
    return palette;
  };
  const light = mode("light");
  const dark = mode("dark");
  const player = colors(
    section(document, "player", PLAYER_ROLES),
    "player",
    PLAYER_ROLES,
    (role) => classic.player[role] ?? "",
  );
  const typography = section(document, "typography", ["heading", "body"]);
  checkFonts(typography, "typography", "heading");
  checkFonts(typography, "typography", "body");
  checkChoice(
    document,
    "corners",
    ["square", "subtle", "rounded", "round"],
    "square, subtle, rounded or round",
  );
  checkChoice(
    document,
    "spacing",
    ["compact", "comfortable", "roomy"],
    "compact, comfortable or roomy",
  );
  const emailRoles = Object.keys(EMAIL_ROLES) as (keyof typeof EMAIL_ROLES)[];
  const emailSection = section(document, "email", [...emailRoles, "heading", "body"]);
  const email = colors(emailSection, "email", emailRoles, (role) => {
    const own = light[EMAIL_ROLES[role]];
    return own === classic.light[EMAIL_ROLES[role]] ? (classic.email[role] ?? "") : own;
  });
  checkFonts(emailSection, "email", "heading");
  checkFonts(emailSection, "email", "body");

  checkMode(light, "light");
  checkMode(dark, "dark");
  for (const on of ["page", "bar", "panel"]) {
    checkPair(player, "player", "text", on, 4.5);
    checkPair(player, "player", "textSoft", on, 4.5);
    checkPair(player, "player", "accent", on, 4.5);
    checkPair(player, "player", "mark", on, 3);
    // The chapter list fades a chapter's number, and one already heard.
    checkPair(player, "player", "text", on, 4.5, 0.85);
    checkPair(player, "player", "textSoft", on, 4.5, 0.8);
  }
  checkPair(email, "email", "text", "page", 4.5);
  checkPair(email, "email", "text", "card", 4.5);
  checkPair(email, "email", "text", "panel", 4.5);
  checkPair(email, "email", "mutedText", "page", 4.5);
  checkPair(email, "email", "mutedText", "card", 4.5);
  checkPair(email, "email", "buttonText", "buttonBackground", 4.5);
  return logoFiles(document);
}

/**
 * Checks the `logos` section.
 *
 * @param document - The theme document.
 * @returns The files it names, each once.
 * @throws {Error} When a path could leave the package or a key is missing.
 */
function logoFiles(document: Json): string[] {
  if (!Object.hasOwn(document, "logos")) return [];
  const logos = section(document, "logos", ["light", "dark", "alt"]);
  if (!Object.hasOwn(logos, "light")) throw refuse("logos.light", "missing");
  const light = text(logos.light, "logos.light");
  const dark = Object.hasOwn(logos, "dark") ? text(logos.dark, "logos.dark") : light;
  if (!Object.hasOwn(logos, "alt")) throw refuse("logos.alt", "missing");
  checkLabel(text(logos.alt, "logos.alt"), "logos.alt");
  for (const [slot, file] of [
    ["light", light],
    ["dark", dark],
  ] as const) {
    if (!isPackageFile(file, ".png")) {
      throw refuse(`logos.${slot}`, "must be the relative path of a .png file in the package");
    }
  }
  return [...new Set([light, dark])];
}

/**
 * The checksum of a PNG chunk (CRC-32).
 *
 * @param bytes - The chunk's type and data.
 * @returns An unsigned 32-bit number.
 */
function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1));
  }
  return ~crc >>> 0;
}

/**
 * Checks a logo: a small, well-formed, still PNG.
 *
 * @param bytes - The file.
 * @returns What is wrong with it, or `undefined`.
 */
export function logoProblem(bytes: Uint8Array): string | undefined {
  const malformed = "is not a well-formed PNG";
  if (bytes.length > MAX_LOGO_BYTES) return `is larger than ${MAX_LOGO_BYTES} bytes`;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (bytes.length < 8 || view.getUint32(0) !== 0x89504e47 || view.getUint32(4) !== 0x0d0a1a0a) {
    return malformed;
  }
  let at = 8;
  let size: readonly [number, number] | undefined;
  let hasData = false;
  for (;;) {
    if (at + 12 > bytes.length) return malformed;
    const length = view.getUint32(at);
    const end = at + 12 + length;
    if (end > bytes.length) return malformed;
    const checked = bytes.subarray(at + 4, at + 8 + length);
    if (crc32(checked) !== view.getUint32(at + 8 + length)) return malformed;
    const kind = String.fromCharCode(...checked.subarray(0, 4));
    if (size === undefined) {
      size = kind === "IHDR" ? headerSize(checked.subarray(4)) : undefined;
      if (size === undefined) return malformed;
    } else if (kind === "IEND") {
      if (length !== 0 || !hasData || end !== bytes.length) return malformed;
      break;
    } else if (kind === "IDAT") {
      hasData = true;
    } else if (kind === "acTL" || kind === "fcTL" || kind === "fdAT") {
      return "is animated";
    } else if (kind !== "PLTE" && !/^[a-z]/.test(kind)) {
      return malformed;
    }
    at = end;
  }
  const [width, height] = size;
  const fits =
    height >= MIN_LOGO_HEIGHT &&
    height <= MAX_LOGO_SIDE &&
    width >= 1 &&
    width <= MAX_LOGO_SIDE &&
    width <= height * MAX_LOGO_ASPECT;
  return fits
    ? undefined
    : `must be ${MIN_LOGO_HEIGHT} to ${MAX_LOGO_SIDE} pixels high, at most ${MAX_LOGO_SIDE} wide and at most ${MAX_LOGO_ASPECT} times as wide as high`;
}

/**
 * Reads the size out of a PNG header.
 *
 * @param data - The `IHDR` chunk's data.
 * @returns Width and height, or `undefined` when a field has a value the
 *   format does not define.
 */
function headerSize(data: Uint8Array): readonly [number, number] | undefined {
  if (data.length !== 13) return undefined;
  const [depth = 0, color = 0, compression, filter, interlace = 2] = data.subarray(8);
  const depths: Readonly<Record<number, readonly number[]>> = {
    0: [1, 2, 4, 8, 16],
    2: [8, 16],
    3: [1, 2, 4, 8],
    4: [8, 16],
    6: [8, 16],
  };
  if (!depths[color]?.includes(depth) || compression !== 0 || filter !== 0 || interlace > 1) {
    return undefined;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return [view.getUint32(0), view.getUint32(4)];
}

/**
 * Checks everything a theme is made of.
 *
 * @param document - The `theme.json` file.
 * @param name - The plugin's name, which becomes the theme's.
 * @param read - Returns a package file, or `undefined` when it is not there.
 * @returns The logo files the theme uses.
 * @throws {Error} Naming the first value or logo that breaks a rule.
 */
export function checkTheme(
  document: Uint8Array,
  name: string,
  read: (file: string) => Uint8Array | undefined,
): string[] {
  const files = checkThemeDocument(document);
  checkLabel(name, "name");
  for (const [index, file] of files.entries()) {
    const at = index === 0 ? "logos.light" : "logos.dark";
    const bytes = read(file);
    if (bytes === undefined) throw refuse(at, "missing");
    const problem = logoProblem(bytes);
    if (problem !== undefined) throw refuse(at, `the logo ${problem}`);
  }
  return files;
}

/**
 * Checks the theme of a `runtime = "data"` package on disk.
 *
 * @param root - The package's folder.
 * @param m - Its validated manifest.
 * @returns The files the theme is made of, relative to the package.
 * @throws {Error} When a file is missing or a link, or the theme breaks a
 *   rule.
 */
export function packagedTheme(root: string, m: Manifest): string[] {
  const file = m.theme?.file ?? "";
  const readFile = (relative: string): Uint8Array => {
    let current = root;
    for (const part of relative.split("/")) {
      current = path.join(current, part);
      const stat = fs.lstatSync(current, { throwIfNoEntry: false });
      if (stat === undefined) throw new Error(`theme file missing: ${relative}`);
      if (stat.isSymbolicLink()) throw new Error(`refusing symlink in theme: ${relative}`);
    }
    if (!fs.statSync(current).isFile()) throw new Error(`theme file missing: ${relative}`);
    return fs.readFileSync(current);
  };
  const document = readFile(file);
  try {
    return [file, ...checkTheme(document, m.name ?? m.id, readFile)];
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    throw new Error(`${file}: ${message}`, { cause: error });
  }
}
