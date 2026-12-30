/**
 * Sample answers for the library's look: the classic one, and the two
 * example themes of `examples/plugins-theme-*` as the server would serve
 * them. `themes.generated.json` is written by `bookclerk-theme`'s tests, so
 * a page is drawn with the style sheet the server really makes.
 */
import { readFileSync } from "node:fs";
import path from "node:path";
import type { Answer } from "./fixtures.ts";

/** One theme as `themes.generated.json` holds it. */
type Sample = {
  /** Digest of the frozen theme. */
  revision: string;
  /** Every value of the theme. */
  document: Record<string, unknown> & {
    /** The theme's name. */
    name: string;
    /** Its logo's digests and words, if it has one. */
    logos?: { alt: string };
  };
  /** The style sheet served for it. */
  css: string;
};

/** The themes a page can be drawn with. */
type SampleName = "classic" | "harbor" | "readingRoom";

/** Every sample theme. */
const SAMPLES = JSON.parse(
  readFileSync(path.join(import.meta.dirname, "themes.generated.json"), "utf8"),
) as Record<SampleName, Sample>;

/** The example packages the library has installed. */
const PACKAGES = {
  harbor: {
    folder: "plugins-theme-harbor",
    description: "Cool blues in a sans-serif, with round corners and a little more room.",
  },
  readingRoom: {
    folder: "plugins-theme-reading-room",
    description: "Green baize, oak and brass, with a logo and square corners.",
  },
} as const;

/** Answers by `METHOD /path`. */
type ThemeAnswers = Record<string, () => Answer>;

/**
 * Reads the Reading Room example's logo.
 *
 * @param slot - Which one.
 * @returns The PNG.
 */
function logoFile(slot: "light" | "dark"): Buffer {
  const file = slot === "light" ? "logo.png" : "logo-dark.png";
  const folder = path.join(import.meta.dirname, "../../../examples/plugins-theme-reading-room");
  return readFileSync(path.join(folder, "assets", file));
}

/**
 * A logo as `GET /api/theme` describes it.
 *
 * @param revision - The theme's digest.
 * @param slot - Which logo.
 * @returns Its address and size, read from the PNG header.
 */
function logo(revision: string, slot: "light" | "dark") {
  const png = logoFile(slot);
  return {
    url: `/api/theme/logos/${revision}/${slot}`,
    width: png.readUInt32BE(16),
    height: png.readUInt32BE(20),
  };
}

/**
 * What every page asks for: the look, its style sheet and its logos.
 *
 * @param name - The look on show.
 * @returns The answers.
 */
function lookAnswers(name: SampleName): ThemeAnswers {
  const { revision, document, css } = SAMPLES[name];
  const logos = document.logos
    ? {
        alt: document.logos.alt,
        light: logo(revision, "light"),
        dark: logo(revision, "dark"),
      }
    : null;
  const sheet = `:root {\n  --library-theme: "${revision}";\n}\n${css}`;
  const answers: ThemeAnswers = {
    "GET /api/theme": () => ({
      json: { name: document.name, revision, classic: name === "classic", logos, document },
    }),
    "GET /api/theme.css": () => ({ body: { contentType: "text/css; charset=utf-8", text: sheet } }),
  };
  if (logos) {
    for (const slot of ["light", "dark"] as const) {
      answers[`GET ${logos[slot].url}`] = () => ({
        body: { contentType: "image/png", text: logoFile(slot) },
      });
    }
  }
  return answers;
}

/**
 * The Look page's list, with both example themes installed.
 *
 * @param selected - The theme in use; `null` for the classic look.
 * @returns The answers.
 */
export function themeListAnswers(selected: keyof typeof PACKAGES | null): ThemeAnswers {
  const key = (name: keyof typeof PACKAGES) => `path:/plugins#${PACKAGES[name].folder}`;
  const themes = (["harbor", "readingRoom"] as const).map((name) => ({
    key: key(name),
    name: SAMPLES[name].document.name,
    description: PACKAGES[name].description,
    version: "1.0.0",
    in_use: name === selected,
    problem: null,
    document: SAMPLES[name].document,
    logo: SAMPLES[name].document.logos
      ? `data:image/png;base64,${logoFile("light").toString("base64")}`
      : null,
  }));
  return {
    "GET /api/config/themes": () => ({
      json: {
        selected: selected && {
          key: key(selected),
          name: SAMPLES[selected].document.name,
          version: "1.0.0",
          unavailable: false,
        },
        classic: SAMPLES.classic.document,
        themes,
      },
    }),
  };
}

/** The classic look, which every page has unless its scenario says otherwise. */
export const plainThemeAnswers: ThemeAnswers = lookAnswers("classic");

/**
 * A library that uses one of the example themes.
 *
 * @param name - Which one.
 * @returns The answers.
 */
export function chosenThemeAnswers(name: keyof typeof PACKAGES): ThemeAnswers {
  return { ...lookAnswers(name), ...themeListAnswers(name) };
}
