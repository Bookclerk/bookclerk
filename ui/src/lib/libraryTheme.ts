/**
 * The library's look: the theme an administrator chose for every patron.
 *
 * Its colours, fonts and measures reach the page as the style sheet
 * `/api/theme.css`, linked in `index.html` before the first paint. This
 * module reads what the style sheet cannot say, the name and the logo, and
 * swaps the sheet when the look changes while the page is open. It is
 * separate from a patron's own choice of light or dark (`lib/theme.ts`).
 *
 * @module
 */
import { useEffect, useSyncExternalStore } from "react";
import { useLoadOn } from "@/lib/hooks";
import { request } from "@/lib/join";
import { useLiveRefresh } from "@/lib/live";
import { colorBrowserChrome } from "@/lib/theme";

/** One logo image. */
export interface ThemeLogo {
  /** Where the PNG is, on this server. */
  url: string;
  /** Its width in pixels. */
  width: number;
  /** Its height in pixels. */
  height: number;
}

/** A theme's logo. */
export interface ThemeLogos {
  /** What it says, for those who do not see it. */
  alt: string;
  /** The logo for light surfaces. */
  light: ThemeLogo;
  /** The logo for dark surfaces. */
  dark: ThemeLogo;
}

/** The look on show, as `GET /api/theme` describes it. */
export interface LibraryTheme {
  /** The theme's name. */
  name: string;
  /** Another value means another look. */
  revision: string;
  /** True for the look built into the app. */
  classic: boolean;
  /** The library's logo, or `null` for Bookclerk's. */
  logos: ThemeLogos | null;
}

/** Colours, fonts and measures of a theme, as `theme.json` names them. */
export interface ThemeDocument {
  /** Colours of the light appearance, by role. */
  light: Record<string, string | number>;
  /** Colours of the dark appearance, by role. */
  dark: Record<string, string | number>;
  /** Font families, the first one that exists winning. */
  typography: {
    /** For headings. */
    heading: string[];
    /** For everything else. */
    body: string[];
  };
  /** How round corners are. */
  corners: "square" | "subtle" | "rounded" | "round";
}

/** One installed theme. */
export interface AvailableTheme {
  /** What to choose it by; never shown. */
  key: string;
  /** Its name. */
  name: string;
  /** What the package says about itself. */
  description: string | null;
  /** The package's version. */
  version: string;
  /** Whether the library uses exactly this. */
  in_use: boolean;
  /** Why it can't be used, or `null`. */
  problem: string | null;
  /** Its values, or `null` when it can't be used. */
  document: ThemeDocument | null;
  /** Its logo for light surfaces as a `data:` address, if it has one. */
  logo: string | null;
}

/** The installed themes and the library's choice. */
export interface LibraryThemes {
  /** The theme in use, or `null` for the classic look. */
  selected: {
    /** The package it came from. */
    key: string;
    /** Its name. */
    name: string;
    /** The version it was chosen at. */
    version: string;
    /** The stored theme can't be read, so the classic look shows. */
    unavailable: boolean;
  } | null;
  /** The classic look's values. */
  classic: ThemeDocument;
  /** Every installed theme, by name. */
  themes: AvailableTheme[];
}

/** Where the last look seen is kept, so a reload starts with its logo. */
const STORAGE_KEY = "bookclerk-library-theme";

/** Id of the style sheet's link in `index.html`. */
const SHEET_ID = "library-theme";

/** The look on show; `null` until this browser has seen one. */
let current: LibraryTheme | null = readStored();

/** Who is told when {@link current} changes. */
const listeners = new Set<() => void>();

/**
 * Checks one stored logo.
 *
 * @param value - The stored value.
 * @returns Whether it is a logo at an address this server gives out.
 */
function isLogo(value: unknown): value is ThemeLogo {
  if (typeof value !== "object" || value === null) return false;
  const logo = value as Partial<ThemeLogo>;
  return (
    typeof logo.url === "string" &&
    logo.url.startsWith("/api/theme/logos/") &&
    typeof logo.width === "number" &&
    typeof logo.height === "number"
  );
}

/**
 * Checks a stored look, which another version of the app may have written.
 *
 * @param raw - The stored text, if any.
 * @returns The look, or `null` when it is not one.
 */
export function parseStoredLook(raw: string | null): LibraryTheme | null {
  if (!raw) return null;
  try {
    const value = JSON.parse(raw) as Partial<LibraryTheme>;
    const { name, revision, classic, logos } = value;
    if (typeof name !== "string" || typeof revision !== "string") return null;
    if (typeof classic !== "boolean") return null;
    if (!logos) return { name, revision, classic, logos: null };
    if (typeof logos.alt !== "string" || !isLogo(logos.light) || !isLogo(logos.dark)) return null;
    return { name, revision, classic, logos };
  } catch {
    return null;
  }
}

/**
 * Reads the look this browser saw last.
 *
 * @returns The look, or `null` without one.
 */
function readStored(): LibraryTheme | null {
  try {
    return parseStoredLook(localStorage.getItem(STORAGE_KEY));
  } catch {
    return null;
  }
}

/** The style sheet being loaded and the look it was asked for, if any. */
let loading: { link: HTMLLinkElement; revision: string } | null = null;

/**
 * Loads the look's style sheet again. The old one stays until the new one is
 * ready, so the page never shows without either. A sheet still loading for
 * an earlier change is given up.
 *
 * @param revision - The look to load, to get past any cached copy.
 */
function swapSheet(revision: string): void {
  loading?.link.remove();
  const old = document.getElementById(SHEET_ID);
  const next = document.createElement("link");
  next.rel = "stylesheet";
  next.href = `/api/theme.css?revision=${encodeURIComponent(revision)}`;
  loading = { link: next, revision };
  next.addEventListener("load", () => {
    if (loading?.link !== next) return;
    loading = null;
    old?.remove();
    next.id = SHEET_ID;
    colorBrowserChrome();
  });
  // The look on show stays; the next refresh tries again.
  next.addEventListener("error", () => {
    if (loading?.link === next) loading = null;
    next.remove();
  });
  (old ?? document.head.lastElementChild)?.after(next);
}

/**
 * The look of the style sheet on show, which the sheet names itself: the
 * library's choice can change before the page asks for the rest, and a new
 * sheet can fail to load.
 *
 * @returns Its revision; empty when no sheet loaded.
 */
function sheetOnShow(): string {
  const value = getComputedStyle(document.documentElement).getPropertyValue("--library-theme");
  return value.trim().replace(/^"|"$/g, "");
}

/** Reads of the look started so far. */
let reads = 0;

/** The newest read that was applied; an older answer that comes late is not. */
let applied = 0;

/**
 * Reads the library's look and, when it changed while the page was open,
 * applies it. A failed read keeps the look on show.
 */
export async function refreshLibraryTheme(): Promise<void> {
  const read = ++reads;
  let theme: LibraryTheme;
  try {
    theme = await request<LibraryTheme>("/api/theme");
  } catch {
    return;
  }
  if (read < applied) return;
  applied = read;
  if ((loading?.revision ?? sheetOnShow()) !== theme.revision) swapSheet(theme.revision);
  if (theme.revision === current?.revision) return;
  const { name, revision, classic, logos } = theme;
  current = { name, revision, classic, logos };
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(current));
  } catch {
    // Storage can be full or blocked; the next page reads the look again.
  }
  for (const listener of listeners) listener();
}

/**
 * Watches the look.
 *
 * @param onChange - Told each time it changes.
 * @returns Stops watching.
 */
function subscribe(onChange: () => void): () => void {
  listeners.add(onChange);
  return () => listeners.delete(onChange);
}

/**
 * The library's look.
 *
 * @returns The look, or `null` before the first answer.
 */
export function useLibraryTheme(): LibraryTheme | null {
  return useSyncExternalStore(subscribe, () => current);
}

/** How often a page without a live socket asks for the look. */
const POLL_MS = 5 * 60_000;

/**
 * Asks for the look on a timer: what a page nobody is signed in to does, as
 * it has no live socket to hear of a change from.
 *
 * @returns Stops asking.
 */
export function pollLibraryTheme(): () => void {
  const timer = setInterval(() => void refreshLibraryTheme(), POLL_MS);
  return () => clearInterval(timer);
}

/**
 * Reads the look when the page opens and again at sign-in or sign-out, then
 * applies each change to the open page. The read at sign-in is needed: the
 * live socket says nothing about a change made while the sign-in page showed.
 *
 * @param signedIn - Whether someone is signed in; the live socket needs it.
 */
export function useLiveLibraryTheme(signedIn: boolean): void {
  useLoadOn(signedIn, refreshLibraryTheme);
  useLiveRefresh(["theme"], refreshLibraryTheme, { pollMs: POLL_MS, enabled: signedIn });
  useEffect(() => (signedIn ? undefined : pollLibraryTheme()), [signedIn]);
}

/**
 * Reads the installed themes.
 *
 * @returns The themes and the choice.
 */
export async function listThemes(): Promise<LibraryThemes> {
  return request<LibraryThemes>("/api/config/themes");
}

/**
 * Chooses the library's look.
 *
 * @param theme - The theme, as listed, or `null` for the classic look.
 * @returns The themes and the choice after the change.
 */
export async function chooseTheme(
  theme: Pick<AvailableTheme, "key" | "version"> | null,
): Promise<LibraryThemes> {
  return request<LibraryThemes>("/api/config/themes", {
    method: "PUT",
    body: { theme: theme && { key: theme.key, version: theme.version } },
  });
}
