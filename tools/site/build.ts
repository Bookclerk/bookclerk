// Builds the static bookclerk.app website into dist/.
//
// The site is plain HTML and CSS with no client-side scripts of its own (the
// edge adds Cloudflare's Web Analytics beacon; see SECURITY_HEADERS in
// worker.ts). Its npm packages are markdown-it (render.ts, bundled into the
// Worker) and wrangler. Beside the pages it writes what search engines, link previews and
// agents read: canonical and Open Graph tags, JSON-LD, sitemap.xml,
// robots.txt and llms.txt / llms-full.txt.
//
// Docs pages are not written here: the Worker renders them from the docs
// repository at request time (worker.ts). The build bakes what the Worker
// needs for that into generated/docs-shell.json: src/doc.html rendered for
// this site with the per-page parts left as holes, the sidebar, and the list
// of docs versions.
//
// Release state comes from the environment, set by
// .github/workflows/site-deploy.yml:
//
//   SITE_RELEASE_TAG   newest published release tag (e.g. v0.1.0); empty or
//                      unset means "no release yet", which renders every
//                      pre-release notice
//   SITE_RELEASE_DATE  that release's publish date, YYYY-MM-DD
//   SITE_DOCS_VERSIONS the published release tags that bookclerk-docs has a
//                      tag for, whitespace-separated, newest first; each gets
//                      docs at /docs/v/<tag>/ and the first is also /docs/.
//                      A release whose docs are not published yet is left
//                      out, and with none listed /docs/ stays on main
//   SITE_DOCS_COMMITS  the bookclerk-docs commit each docs version stood at
//                      when the deploy started, as whitespace-separated
//                      `<ref>=<40 hex digits>` pairs for `main` and the
//                      tags above. The Worker reads and caches a version's
//                      pages by its commit; a version left out (a fork with
//                      no docs repository, a local build) is read by its ref
//                      and cached only briefly
//   SITE_DOCS_HISTORY_FILE
//                      a file with the full id of every commit bookclerk-docs
//                      published (reachable from main or a release tag), one a
//                      line. The Worker serves a snapshot
//                      (/docs/v/<commit>/) only at a commit listed here;
//                      empty or unset means no snapshots
//   SITE_COMMIT        commit the site is built from (7-40 hex digits)
//   SITE_BUILT_ON      build date, YYYY-MM-DD (defaults to today, UTC)
//   SITE_ORIGIN        origin the site is served from, for canonical and
//                      preview URLs (default https://bookclerk.app)
//   SITE_DEMO_URL      origin of the hosted demo (tools/demo), e.g.
//                      https://demo.bookclerk.app; empty or unset means the
//                      deployment has no demo, and every demo link is left out
//   SITE_INDEXNOW_KEY  the site's IndexNow key (8-128 letters, digits or -),
//                      written to /<key>.txt for the indexnow workflow; empty
//                      or unset means no key file
//
// Every value is validated before it reaches a template, and every template
// value is HTML-escaped.

import { createHash } from "node:crypto";
import {
  appendFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { docMarkdownUrl, docUrl, GENERATED_TITLES, NAV, renderDocs } from "./docs.ts";
import {
  escapeHtml,
  jsonLd,
  renderDoc,
  SHELL_MARKERS,
  SHELL_VALUES,
  SITEMAP_MARKER,
} from "./render.ts";
import { ORIGIN_RE, parseKey } from "./indexnow.ts";
import { sitemapXml } from "./sitemap.ts";
import { catalogCards } from "./catalog.ts";
import { openAssetHeaders } from "./cross-origin.ts";
import type { DocsShell, DocsVersion } from "./render.ts";
import type { RenderedDocs } from "./docs.ts";

/** Environment variables the build reads (see top); usually `process.env`. */
export type BuildEnv = Readonly<Record<string, string | undefined>>;

/** The release state, validated (see readState). */
export interface ReleaseState {
  /** The newest published release, or null before the first one. */
  release: { tag: string; date: string } | null;
  /** The commit the site is built from, lowercase hex. */
  commit: string;
  /** The build date, YYYY-MM-DD. */
  builtOn: string;
  /** The origin the site is served from. */
  origin: string;
  /** The hosted demo's origin, or null when the deployment has none. */
  demoUrl: string | null;
  /** Release tags with published docs, newest first. */
  docsTags: string[];
  /** The docs repository commit of `main` and of each tag in `docsTags` that the deploy resolved, full lowercase hex, by ref. */
  docsCommits: Record<string, string>;
  /** The IndexNow key served at `/<key>.txt`, or null for none. */
  indexNowKey: string | null;
}

/**
 * What templates can read: `{{name}}` values and `{{#name}}` flags.
 *
 * @typeParam V - The values; SiteValues for the site-wide context.
 * @typeParam F - The flags; SiteFlags for the site-wide context.
 */
export interface TemplateContext<
  V extends Readonly<Record<string, string>> = Readonly<Record<string, string>>,
  F extends Readonly<Record<string, boolean>> = Readonly<Record<string, boolean>>,
> {
  /** Values that fill `{{name}}` holes, unescaped. */
  values: V;
  /** Flags that drive `{{#name}}` and `{{^name}}` sections. */
  flags: F;
}

/**
 * The values every page's template can read (see templateContext). A type
 * alias rather than an interface, so it stays assignable to the plain record
 * render() takes.
 */
export type SiteValues = {
  /** The site's origin. */
  origin: string;
  /** Absolute URL of the link-preview image. */
  socialImage: string;
  /** GitHub URL of the repository. */
  repo: string;
  /** The built commit, abbreviated to seven digits. */
  commit: string;
  /** GitHub URL of the built commit. */
  commitUrl: string;
  /** The build date for display. */
  builtOn: string;
  /** The public contact address. */
  contactEmail: string;
  /** URL path of the docs index. */
  docsUrl: string;
  /** URL path of the getting-started guide. */
  gettingStartedUrl: string;
  /** URL path of the plugins guide. */
  pluginsUrl: string;
  /** URL path of the architecture guide. */
  architectureUrl: string;
  /** GitHub URL prefix for repository files at the docs' ref, ending in `/blob/<ref>/`. */
  blobBase: string;
  /** The default docs version's name. */
  docsVersion: string;
  /** GitHub URL of the releases page. */
  releasesUrl: string;
  /** The newest release tag, or empty before the first release. */
  releaseTag: string;
  /** That release's date for display, or empty. */
  releaseDate: string;
  /** GitHub URL of that release, or empty. */
  releaseUrl: string;
  /** The hosted demo's origin, or empty when there is none. */
  demoUrl: string;
  /** Content-hashed URL of src/site.css (see HASHED_ASSETS). */
  siteCss: string;
  /** Content-hashed URL of src/site.js. */
  siteJs: string;
  /** Content-hashed URL of src/catalog.js. */
  catalogJs: string;
  /** Content-hashed URL of src/docs.js. */
  docsJs: string;
};

/** The flags every page's template can read (see templateContext). */
export type SiteFlags = {
  /** No release yet. */
  prerelease: boolean;
  /** At least one release. */
  released: boolean;
  /** The deployment has a hosted demo. */
  demo: boolean;
  /** A demo and no release: the demo is the main way to try Bookclerk. */
  demolead: boolean;
  /** A demo and a release: the demo follows the download. */
  demofollow: boolean;
  /** No demo and no release. */
  previewlead: boolean;
};

/** The site-wide template context. */
export type SiteContext = TemplateContext<SiteValues, SiteFlags>;

/** One page rendered from src/ (see PAGES). */
export interface Page {
  /** The template under src/ and the file written to dist/. */
  file: string;
  /** The page's URL path. */
  path: string;
  /** Its `<title>`. */
  title: string;
  /** Its description and preview text. */
  description: string;
  /** False for pages search engines should skip. */
  indexable: boolean;
  /** Its Markdown version's URL path, if it has one. */
  markdown?: string;
  /** False when the Markdown version is not advertised with `rel="alternate"`. */
  alternate?: boolean;
  /**
   * A repository Markdown file (path from the repository root) rendered
   * into the template's `<!--source-->` marker; its Markdown version is that
   * file with links rewritten for the site, rather than a template.
   */
  source?: string;
}

/** What the rendered home page shows (see homeFacts). */
export interface HomeFacts {
  /** Each feature card's heading and text, in page order. */
  features: { name: string; text: string }[];
  /** Each FAQ entry's question and answer, in page order. */
  faq: { question: string; answer: string }[];
}

export { escapeHtml, jsonLd };

/** Directory holding this script. */
const HERE = dirname(fileURLToPath(import.meta.url));

/** Repository root (tools/site/../..). */
const REPO_ROOT = join(HERE, "..", "..");

/** GitHub repository the site links to. */
export const REPOSITORY_URL = "https://github.com/Bookclerk/bookclerk";

/** Origin used when SITE_ORIGIN is unset. */
const DEFAULT_ORIGIN = "https://bookclerk.app";

/** Public contact address, as the footer shows it. */
const CONTACT_EMAIL = "contact@bookclerk.app";

/** One-sentence summary of Bookclerk, shared by the home page, JSON-LD and llms.txt. */
const SUMMARY =
  "Bookclerk is an independent, open-source app that gives every reader the freedom to discover, buy, organize and enjoy books across formats, stores and devices, starting with audiobooks.";

/**
 * Pages rendered from src/<file> to dist/<file>.
 *
 * `path` is the page's URL path, `title` and `description` fill its
 * `<title>`, description and preview tags, and `indexable` is false for pages
 * search engines should skip (no canonical link, `noindex`, not in the
 * sitemap). `markdown` is the page's Markdown version, rendered from the
 * template of the same name to the same name in dist/; the Worker serves it
 * to requests that ask for `text/markdown` (worker.ts). `alternate` is false
 * when the page should not advertise it with `rel="alternate"`.
 */
export const PAGES: readonly Page[] = [
  {
    file: "index.html",
    path: "/",
    title: "Bookclerk: your personal book clerk",
    description: SUMMARY,
    indexable: true,
    markdown: "/index.md",
  },
  {
    file: "download.html",
    path: "/download",
    title: "Download Bookclerk",
    description:
      "Get Bookclerk, the free, self-hosted app for discovering, organizing and enjoying your books, starting with audiobooks.",
    indexable: true,
    markdown: "/download.md",
  },
  {
    file: "developers.html",
    path: "/developers",
    title: "Build with Bookclerk: plugins and the HTTP API",
    description:
      "Add a bookstore, storage, a source of book details or an alert to Bookclerk. Write a plugin in TypeScript, Python or Rust and license it as you like.",
    indexable: true,
    markdown: "/developers.md",
  },
  {
    file: "principles.html",
    path: "/principles",
    title: "The Bookclerk principles",
    description:
      "What Bookclerk holds itself to: readers come first, nobody pays for a place in your suggestions, and you choose where you buy and how you read.",
    indexable: true,
    markdown: "/principles.md",
  },
  {
    file: "privacy.html",
    path: "/privacy",
    title: "Privacy · Bookclerk",
    description:
      "What the Bookclerk website and services collect, which cookies they set and why, who else handles it, and how long it is kept.",
    indexable: true,
    markdown: "/privacy.md",
  },
  {
    file: "security.html",
    path: "/security",
    title: "Security policy · Bookclerk",
    description:
      "How to report a security problem in Bookclerk privately, which versions are supported, and how fixes are published.",
    indexable: true,
    markdown: "/security.md",
    source: "SECURITY.md",
  },
  {
    file: "404.html",
    path: "/404",
    title: "Page not found · Bookclerk",
    description: "This page is not on the shelf.",
    indexable: false,
    markdown: "/404.md",
    alternate: false,
  },
];

/**
 * The human-readable sitemap (src/sitemap.html). The Worker renders it at
 * request time from the docs it serves (renderSitemapPage in render.ts), so
 * it is not in PAGES and has no file in dist/.
 */
const SITEMAP_PAGE: Omit<Page, "file"> = {
  path: "/sitemap",
  title: "Sitemap · Bookclerk",
  description: "Every page on the Bookclerk website and in its documentation, grouped by section.",
  indexable: true,
  markdown: "/sitemap.md",
};

/** The Worker and its page and sitemap renderers, whose sources are part of the docs shell's id (see buildDocsShell). */
const RENDER_SOURCES = [
  "render.ts",
  "diagram.ts",
  "highlight.ts",
  "last-updated.ts",
  "sitemap.ts",
  "worker.ts",
];

/**
 * Libraries the renderers run, whose installed versions are part of the docs
 * shell's id too: an update can change the markup of every page.
 */
// beautiful-mermaid's own copy of entities escapes diagram labels; markdown-it
// has another, so it is named by its nested path.
const RENDER_LIBRARIES = [
  "markdown-it",
  "@shikijs/core",
  "@shikijs/engine-javascript",
  "@shikijs/langs",
  "beautiful-mermaid",
  "beautiful-mermaid/node_modules/entities",
  "elkjs",
];

/** Files copied verbatim from src/ to dist/. */
const STATIC_FILES = ["sitemap.css", "_headers", "social-card.png", "link-icon.svg"];

/**
 * Styles and scripts published under /assets/ with a content hash in their
 * names, so `_headers` can let browsers keep them for a year: a change is a
 * new URL. sitemap.css keeps its name because the Worker's sitemap XML names
 * it directly, and social-card.png because link previews cache it by URL.
 */
export const HASHED_ASSETS = ["site.css", "site.js", "catalog.js", "docs.js"] as const;

/**
 * Names one of HASHED_ASSETS by its contents.
 *
 * @param file - The file under src/.
 * @returns Its published path: `/assets/<stem>.<first 12 hex of SHA-256>.<ext>`.
 */
export function assetUrl(file: (typeof HASHED_ASSETS)[number]): string {
  const hash = createHash("sha256")
    .update(readFileSync(join(HERE, "src", file)))
    .digest("hex")
    .slice(0, 12);
  const dot = file.lastIndexOf(".");
  return `/assets/${file.slice(0, dot)}.${hash}${file.slice(dot)}`;
}

/** Web fonts and their licenses copied from src/fonts/ to dist/fonts/ (see src/fonts/README.md). */
const FONT_FILE = /^(?:[a-z0-9-]+\.woff2|OFL-[a-z0-9]+\.txt)$/;

/** Brand assets copied from assets/brand/ (source path, published name). */
const BRAND_FILES: readonly (readonly [string, string])[] = [
  ["svg/bookclerk-mark.svg", "bookclerk-mark.svg"],
  // The scalable favicon is the mark itself, under the name favicon checkers
  // and crawlers look for.
  ["svg/bookclerk-mark.svg", "favicon.svg"],
  ["web/favicon.ico", "favicon.ico"],
  ["web/favicon-16x16.png", "favicon-16x16.png"],
  ["web/favicon-32x32.png", "favicon-32x32.png"],
  ["web/favicon-96x96.png", "favicon-96x96.png"],
  ["web/apple-touch-icon.png", "apple-touch-icon.png"],
  ["web/android-chrome-192x192.png", "android-chrome-192x192.png"],
  ["web/android-chrome-512x512.png", "android-chrome-512x512.png"],
  ["web/site.webmanifest", "site.webmanifest"],
];

/** A release tag: `v` plus a semver version, optional pre-release suffix. */
const TAG_RE = /^v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;

/** A calendar date as GitHub and `date -u +%F` print it. */
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;

/** An abbreviated or full git commit id. */
const COMMIT_RE = /^[0-9a-f]{7,40}$/;

/** Most release tags the docs version picker lists. */
const MAX_DOCS_VERSIONS = 100;

/** The published docs commits' file in dist/, which the Worker reads (worker.ts PUBLISHED_COMMITS_PATH). */
const PUBLISHED_COMMITS_FILE = "docs-commits.txt";

/** Where the build writes the docs shell the Worker imports (see top). */
export const DOCS_SHELL_FILE = join(HERE, "generated", "docs-shell.json");

/** How deep partials may include other partials. */
const MAX_PARTIAL_DEPTH = 3;

/** Month names for human-readable dates. */
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/**
 * Formats a YYYY-MM-DD date as "23 Oct 2026".
 *
 * @param iso - A date already checked against DATE_RE.
 * @returns The date for display.
 */
function displayDate(iso: string): string {
  const [y, m = 1, d] = iso.split("-").map(Number);
  return `${d} ${MONTHS[m - 1]} ${y}`;
}

/** A full commit id, as SITE_DOCS_COMMITS gives one. */
const FULL_COMMIT_RE = /^[0-9a-f]{40}$/;

/**
 * Parses SITE_DOCS_COMMITS: the docs repository commit of each docs version.
 *
 * @param text - Whitespace-separated `<ref>=<commit>` pairs.
 * @returns Each pair, in order.
 * @throws {Error} When a pair is not `main` or a release tag, `=`, and 40
 *   lowercase hex digits, or a ref is listed twice.
 */
export function parseDocsCommits(text: string): [ref: string, commit: string][] {
  const pairs: [string, string][] = [];
  const seen = new Set<string>();
  for (const pair of text.split(/\s+/).filter((p) => p !== "")) {
    const eq = pair.indexOf("=");
    const ref = pair.slice(0, Math.max(eq, 0));
    const commit = pair.slice(eq + 1);
    if (eq < 0 || (ref !== "main" && !TAG_RE.test(ref)) || !FULL_COMMIT_RE.test(commit)) {
      throw new Error(
        `SITE_DOCS_COMMITS must hold pairs like main=<40 hex digits>, got ${JSON.stringify(pair)}`,
      );
    }
    if (seen.has(ref)) throw new Error(`SITE_DOCS_COMMITS lists ${ref} twice`);
    seen.add(ref);
    pairs.push([ref, commit]);
  }
  return pairs;
}

/**
 * Parses the file SITE_DOCS_HISTORY_FILE names: every commit the docs
 * repository published, which are the commits the site serves snapshots of.
 *
 * @param text - Full commit ids, one a line, as `git rev-list` prints them.
 * @returns The ids, in order.
 * @throws {Error} When a line is not 40 lowercase hex digits.
 */
export function parseDocsHistory(text: string): string[] {
  const commits = text.split("\n").filter((line) => line !== "");
  for (const commit of commits) {
    if (!FULL_COMMIT_RE.test(commit))
      throw new Error(
        `SITE_DOCS_HISTORY_FILE must hold full commit ids, got ${JSON.stringify(commit)}`,
      );
  }
  return commits;
}

/**
 * Keeps the commits of the docs versions the site serves.
 *
 * @param pinned - Every pair SITE_DOCS_COMMITS listed.
 * @param docsTags - The release tags the site serves docs for.
 * @returns The commits of `main` and of those tags, by ref; a pair for any
 *   other ref is dropped.
 */
function docsCommitsOf(
  pinned: readonly (readonly [ref: string, commit: string])[],
  docsTags: readonly string[],
): Record<string, string> {
  const served = new Set(["main", ...docsTags]);
  return Object.fromEntries(pinned.filter(([ref]) => served.has(ref)));
}

/**
 * Validates the release state from the environment.
 *
 * @param env - Usually `process.env`.
 * @returns `release` is null when no release exists yet, and `demoUrl` when the
 *   deployment has no hosted demo. `docsTags` are the release
 *   tags with published docs, newest first, at most MAX_DOCS_VERSIONS of
 *   them; the newest release is not among them until its docs are.
 * @throws {Error} When a value is present but malformed, or a release tag
 *   comes without its date.
 */
export function readState(env: BuildEnv): ReleaseState {
  const tag = (env["SITE_RELEASE_TAG"] ?? "").trim();
  const date = (env["SITE_RELEASE_DATE"] ?? "").trim();
  const commit = (env["SITE_COMMIT"] ?? "").trim().toLowerCase();
  const builtOn = (env["SITE_BUILT_ON"] ?? "").trim() || new Date().toISOString().slice(0, 10);
  const origin = (env["SITE_ORIGIN"] ?? "").trim() || DEFAULT_ORIGIN;
  const listed = (env["SITE_DOCS_VERSIONS"] ?? "").split(/\s+/).filter((t) => t !== "");
  const demoUrl = (env["SITE_DEMO_URL"] ?? "").trim() || null;
  const indexNowKey = (env["SITE_INDEXNOW_KEY"] ?? "").trim() || null;
  const pinned = parseDocsCommits(env["SITE_DOCS_COMMITS"] ?? "");

  if (!COMMIT_RE.test(commit)) {
    throw new Error(`SITE_COMMIT must be 7-40 lowercase hex digits, got ${JSON.stringify(commit)}`);
  }
  if (!DATE_RE.test(builtOn)) {
    throw new Error(`SITE_BUILT_ON must be YYYY-MM-DD, got ${JSON.stringify(builtOn)}`);
  }
  if (!ORIGIN_RE.test(origin)) {
    throw new Error(
      `SITE_ORIGIN must be https://<lowercase hostname>, got ${JSON.stringify(origin)}`,
    );
  }
  if (demoUrl !== null && !ORIGIN_RE.test(demoUrl)) {
    throw new Error(
      `SITE_DEMO_URL must be https://<lowercase hostname>, got ${JSON.stringify(demoUrl)}`,
    );
  }
  if (indexNowKey !== null && parseKey(indexNowKey) === null) {
    throw new Error("SITE_INDEXNOW_KEY must be 8-128 ASCII letters, digits or '-'");
  }
  for (const t of listed) {
    if (!TAG_RE.test(t))
      throw new Error(`SITE_DOCS_VERSIONS must hold tags like v1.2.3, got ${JSON.stringify(t)}`);
  }
  if (tag === "") {
    if (listed.length > 0) throw new Error("SITE_DOCS_VERSIONS is set but SITE_RELEASE_TAG is not");
    return {
      release: null,
      commit,
      builtOn,
      origin,
      demoUrl,
      docsTags: [],
      docsCommits: docsCommitsOf(pinned, []),
      indexNowKey,
    };
  }
  if (!TAG_RE.test(tag)) {
    throw new Error(`SITE_RELEASE_TAG must look like v1.2.3, got ${JSON.stringify(tag)}`);
  }
  if (!DATE_RE.test(date)) {
    throw new Error(
      `SITE_RELEASE_DATE must be YYYY-MM-DD when a release tag is set, got ${JSON.stringify(date)}`,
    );
  }
  // The picker keeps the newest MAX_DOCS_VERSIONS tags; older ones drop off.
  const docsTags = [...new Set(listed)].slice(0, MAX_DOCS_VERSIONS);
  return {
    release: { tag, date },
    commit,
    builtOn,
    origin,
    demoUrl,
    docsTags,
    docsCommits: docsCommitsOf(pinned, docsTags),
    indexNowKey,
  };
}

/**
 * Lists the docs versions the site serves.
 *
 * @param state - Validated release state.
 * @returns The default version (served at `/docs/`: the newest release with
 *   published docs, else main) first, then main and older releases under
 *   `/docs/v/<ref>/`.
 */
export function docsVersions(state: ReleaseState): DocsVersion[] {
  const dev = { ref: "main", label: "Development (main)" };
  const [latest, ...older] = state.docsTags;
  if (latest === undefined) return [{ ...dev, base: "/docs/" }];
  return [
    { ref: latest, label: `${latest} (latest)`, base: "/docs/" },
    { ...dev, base: "/docs/v/main/" },
    ...older.map((t) => ({ ref: t, label: t, base: `/docs/v/${t}/` })),
  ];
}

/**
 * Builds the values templates can read.
 *
 * @param state - Validated release state.
 * @returns `values` fill `{{name}}` holes; `flags` drive `{{#name}}` sections.
 */
export function templateContext(state: ReleaseState): SiteContext {
  const short = state.commit.slice(0, 7);
  // Source links follow the commit the docs came from, so line anchors and
  // moved files stay right until the next deploy.
  const docsTag = state.docsTags[0] ?? null;
  const ref = docsTag ?? state.commit;
  return {
    values: {
      origin: state.origin,
      socialImage: `${state.origin}/social-card.png`,
      repo: REPOSITORY_URL,
      commit: short,
      commitUrl: `${REPOSITORY_URL}/commit/${state.commit}`,
      builtOn: displayDate(state.builtOn),
      contactEmail: CONTACT_EMAIL,
      docsUrl: "/docs",
      gettingStartedUrl: "/docs/guide/getting-started",
      pluginsUrl: "/docs/plugins",
      architectureUrl: "/docs/internals/architecture",
      blobBase: `${REPOSITORY_URL}/blob/${ref}/`,
      docsVersion: docsTag ?? "Development (main)",
      releasesUrl: `${REPOSITORY_URL}/releases`,
      releaseTag: state.release?.tag ?? "",
      releaseDate: state.release ? displayDate(state.release.date) : "",
      releaseUrl: state.release ? `${REPOSITORY_URL}/releases/tag/${state.release.tag}` : "",
      demoUrl: state.demoUrl ?? "",
      siteCss: assetUrl("site.css"),
      siteJs: assetUrl("site.js"),
      catalogJs: assetUrl("catalog.js"),
      docsJs: assetUrl("docs.js"),
    },
    // Sections do not nest, so the demo's place on a page in each release
    // state gets a flag of its own: before a release the demo is the main
    // way to try Bookclerk (`demolead`), after one it follows the download
    // (`demofollow`); `previewlead` is a pre-release build with no demo.
    flags: {
      prerelease: state.release === null,
      released: state.release !== null,
      demo: state.demoUrl !== null,
      demolead: state.demoUrl !== null && state.release === null,
      demofollow: state.demoUrl !== null && state.release !== null,
      previewlead: state.demoUrl === null && state.release === null,
    },
  };
}

/**
 * Renders a template.
 *
 * Supported syntax, applied in this order:
 * - `{{> name}}` includes `partials[name]`; partials may include partials,
 *   up to MAX_PARTIAL_DEPTH levels.
 * - `{{#flag}}…{{/flag}}` keeps its body when the flag is true;
 *   `{{^flag}}…{{/flag}}` when it is false. Sections do not nest.
 * - `{{name}}` is replaced by the escaped value.
 *
 * @param template - Template text.
 * @param context - Values and flags.
 * @param partials - Partial templates by name.
 * @returns The rendered HTML.
 * @throws {Error} On an unknown partial, flag or value, so a typo fails the
 *   build instead of shipping an empty hole.
 */
export function render(
  template: string,
  context: TemplateContext,
  partials: Readonly<Record<string, string>>,
): string {
  let out = template;
  for (let depth = 0; depth < MAX_PARTIAL_DEPTH && out.includes("{{>"); depth += 1) {
    out = out.replace(/\{\{>\s*([a-z-]+)\s*\}\}/g, (_, name: string) => {
      const partial = Object.hasOwn(partials, name) ? partials[name] : undefined;
      if (partial === undefined) throw new Error(`unknown partial ${name}`);
      return partial;
    });
  }
  out = out.replace(
    /\{\{([#^])([a-z]+)\}\}([\s\S]*?)\{\{\/\2\}\}/g,
    (_, kind: string, name: string, body: string) => {
      const flag = Object.hasOwn(context.flags, name) ? context.flags[name] : undefined;
      if (flag === undefined) throw new Error(`unknown flag ${name}`);
      return flag === (kind === "#") ? body : "";
    },
  );
  out = out.replace(/\{\{([A-Za-z]+)\}\}/g, (_, name: string) => {
    const value = Object.hasOwn(context.values, name) ? context.values[name] : undefined;
    if (value === undefined) throw new Error(`unknown value ${name}`);
    return escapeHtml(value);
  });
  if (out.includes("{{")) {
    throw new Error(
      `unrendered template syntax near ${JSON.stringify(out.slice(out.indexOf("{{"), out.indexOf("{{") + 40))}`,
    );
  }
  return out;
}

/**
 * Prepares the horizontal logo for inlining in HTML.
 *
 * The wordmark switches to `currentColor` through site.css so it stays
 * legible in dark mode (assets/brand/README.md allows recoloring only the
 * wordmark). Editor-only attributes are dropped and the SVG's ids are
 * prefixed so they cannot collide with the page.
 *
 * @param svg - Contents of assets/brand/svg/bookclerk-logo.svg.
 * @returns An `<svg>` element ready to inline.
 */
export function inlineLogo(svg: string): string {
  return svg
    .replace(/<\?xml[^>]*\?>\s*/, "")
    .replace(/\s+xmlns:bx="[^"]*"/g, "")
    .replace(/\s+bx:shape="[^"]*"/g, "")
    .replace('aria-labelledby="title desc"', 'aria-labelledby="logo-title"')
    .replace('<title id="title">Bookclerk mark</title>', '<title id="logo-title">Bookclerk</title>')
    .replace(/\s*<desc id="desc">[^<]*<\/desc>/, "")
    .replace("<svg ", '<svg class="logo" ')
    .trim();
}

/** Marker in the head partial replaced by the page's JSON-LD after templating. */
const JSONLD_MARKER = "<!--jsonld-->";

/** Where a page's rendered `source` file goes in its template (see Page). */
const SOURCE_MARKER = "<!--source-->";

/**
 * Adds one page's metadata to the site-wide template context.
 *
 * @param context - Site-wide values.
 * @param page - The page: URL path, title, description, whether search engines may index it, Open
 *   Graph type (default `website`), the URL of its Markdown copy, if any, and
 *   whether to link that copy with `rel="alternate"` (default true).
 * @param extra - More values the page's template reads.
 * @returns The context for that page.
 */
function pageContext(
  context: SiteContext,
  page: Omit<Page, "file"> & { type?: string },
  extra: Readonly<Record<string, string>> = {},
): TemplateContext {
  return {
    values: {
      ...context.values,
      ...extra,
      pageTitle: page.title,
      pageDescription: page.description,
      pageUrl: context.values.origin + page.path,
      pageType: page.type ?? "website",
      markdownUrl: page.markdown ?? "",
    },
    flags: {
      ...context.flags,
      indexable: page.indexable,
      markdown: page.markdown !== undefined && page.alternate !== false,
    },
  };
}

/**
 * Turns a fragment of rendered HTML into plain text.
 *
 * A scan rather than a tag-stripping regular expression: everything from a
 * `<` to the next `>` is dropped, so no `<` survives. `&lt;` and `&gt;` stay
 * encoded for the same reason; the site's own copy uses neither.
 *
 * @param html - Markup from a rendered template, escaped by escapeHtml.
 * @returns Its text: tags dropped, quotes and ampersands decoded and
 *   whitespace collapsed.
 */
export function plainText(html: string): string {
  let text = "";
  let inTag = false;
  for (const ch of html) {
    if (ch === "<") inTag = true;
    else if (ch === ">") inTag = false;
    else if (!inTag) text += ch;
  }
  return text
    .replace(/&(quot|#39|amp);/g, (_, e: string) => ({ quot: '"', "#39": "'", amp: "&" })[e] ?? "")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * Reads the features and questions the rendered home page shows, so the
 * structured data and llms.txt repeat what visitors see instead of a second
 * copy that could drift from it.
 *
 * @param html - The rendered home page.
 * @returns Each feature card's heading and text, and each FAQ entry's
 *   question and answer, in page order.
 * @throws {Error} When the page has no feature cards or no FAQ entries, so a
 *   markup change cannot silently empty them.
 */
export function homeFacts(html: string): HomeFacts {
  // Each card is read up to its own closing tag, so a card that loses its
  // heading fails the build instead of borrowing the next card's.
  const features = [...html.matchAll(/<div class="feature">((?:(?!<\/div>)[\s\S])*)<\/div>/g)].map(
    ([, card = ""]) => {
      const [, name, text] = card.match(/<h3>([\s\S]*?)<\/h3>\s*<p[^>]*>([\s\S]*?)<\/p>/) ?? [];
      if (name === undefined || text === undefined)
        throw new Error(`a feature card has no heading and text: ${card.slice(0, 80)}`);
      return { name: plainText(name), text: plainText(text) };
    },
  );
  const faq = [
    ...html.matchAll(/<details[^>]*>\s*<summary>([\s\S]*?)<\/summary>([\s\S]*?)<\/details>/g),
  ].map(([, question = "", answer = ""]) => ({
    question: plainText(question),
    answer: plainText(answer),
  }));
  if (features.length === 0 || faq.length === 0)
    throw new Error("the home page lost its feature cards or FAQ");
  return { features, faq };
}

/**
 * The schema.org description of the site and of Bookclerk itself, for the
 * home page.
 *
 * Everything in it is also on the page: the features and questions come from
 * the rendered page (homeFacts), as search engines require of structured data.
 *
 * @param context - Site-wide values.
 * @param facts - What the home page shows.
 * @returns A JSON-LD `@graph` with the WebSite, the organization
 *   behind it, the SoftwareApplication, its source code and the FAQ.
 */
function homeJsonLd(context: SiteContext, facts: HomeFacts): object {
  const { origin, releaseTag, socialImage, contactEmail } = context.values;
  const organization = `${origin}/#organization`;
  return {
    "@context": "https://schema.org",
    "@graph": [
      {
        "@type": "WebSite",
        "@id": `${origin}/#website`,
        name: "Bookclerk",
        url: `${origin}/`,
        inLanguage: "en",
        publisher: { "@id": organization },
      },
      {
        "@type": "Organization",
        "@id": organization,
        name: "Bookclerk",
        url: `${origin}/`,
        logo: `${origin}/android-chrome-512x512.png`,
        email: contactEmail,
        sameAs: [REPOSITORY_URL],
      },
      {
        "@type": "SoftwareSourceCode",
        "@id": `${origin}/#source`,
        name: "Bookclerk",
        codeRepository: REPOSITORY_URL,
        programmingLanguage: ["Rust", "TypeScript"],
        license: "https://www.gnu.org/licenses/agpl-3.0.html",
        targetProduct: { "@id": `${origin}/#app` },
      },
      {
        "@type": "FAQPage",
        "@id": `${origin}/#faq`,
        mainEntity: facts.faq.map(({ question, answer }) => ({
          "@type": "Question",
          name: question,
          acceptedAnswer: { "@type": "Answer", text: answer },
        })),
      },
      {
        "@type": "SoftwareApplication",
        "@id": `${origin}/#app`,
        name: "Bookclerk",
        description: SUMMARY,
        url: `${origin}/`,
        image: socialImage,
        applicationCategory: "MultimediaApplication",
        operatingSystem: "Windows, macOS, Linux",
        license: "https://www.gnu.org/licenses/agpl-3.0.html",
        isAccessibleForFree: true,
        offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
        downloadUrl: `${origin}/download`,
        featureList: facts.features.map(({ name, text }) => `${name}: ${text}`),
        publisher: { "@id": organization },
        ...(releaseTag ? { softwareVersion: releaseTag.slice(1) } : {}),
        sameAs: [REPOSITORY_URL],
      },
    ],
  };
}

/**
 * Renders the docs page shell the Worker fills for every docs page.
 *
 * Per-page values become `%%name%%` holes, which HTML escaping leaves as
 * they are, and per-page HTML goes where src/doc.html and the head partial
 * have `<!--name-->` markers (render.ts fills both).
 *
 * @param context - Site-wide values.
 * @param partials - Partial templates by name.
 * @param rendered - The local docs, for the sidebar.
 * @param versions - The docs versions served.
 * @param commits - The docs repository commit of each version whose commit
 *   the deploy resolved, by ref.
 * @returns The shell.
 * @throws {Error} When the rendered template has a hole or marker render.ts
 *   does not fill, or lacks one it does.
 */
export function buildDocsShell(
  context: SiteContext,
  partials: Readonly<Record<string, string>>,
  rendered: RenderedDocs,
  versions: DocsVersion[],
  commits: Readonly<Record<string, string>>,
): DocsShell {
  const template = readFileSync(join(HERE, "src", "doc.html"), "utf8");
  const hole = (name: string): string => `%%${name}%%`;
  const page = pageContext(context, {
    path: hole("pagePath"),
    title: hole("pageTitle"),
    description: hole("pageDescription"),
    indexable: true,
    type: "article",
    markdown: hole("markdownUrl"),
  });
  const html = render(template, page, partials);
  const holes = new Set([...html.matchAll(/%%([A-Za-z]+)%%/g)].map((m) => m[1] ?? ""));
  const unknown = [...holes].filter((h) => !SHELL_VALUES.includes(h));
  if (unknown.length > 0 || html.replace(/%%[A-Za-z]+%%/g, "").includes("%%")) {
    throw new Error(
      `docs shell has holes render.ts does not fill: ${unknown.join(", ") || "stray %%"}`,
    );
  }
  for (const marker of SHELL_MARKERS) {
    if (html.split(`<!--${marker}-->`).length !== 2)
      throw new Error(`docs shell needs exactly one <!--${marker}-->`);
  }
  // The human-readable sitemap is a website page whose list the Worker
  // fills in at request time, so its shell is baked here, not written to dist/.
  const sitemapHtml = render(
    readFileSync(join(HERE, "src", "sitemap.html"), "utf8"),
    pageContext(context, SITEMAP_PAGE),
    partials,
  );
  if (sitemapHtml.split(SITEMAP_MARKER).length !== 2)
    throw new Error(`src/sitemap.html needs exactly one ${SITEMAP_MARKER}`);
  const indexable = PAGES.filter((p) => p.indexable);
  const pages = indexable.map((p) => p.path);
  // Titles without the site name, as a list of pages shows them.
  const pageTitles = indexable.map((p) =>
    p.path === "/" ? "Home" : p.title.replace(/ · Bookclerk$/, ""),
  );
  const shell = {
    html,
    origin: context.values.origin,
    repository: REPOSITORY_URL,
    versions,
    nav: rendered.nav,
    pages,
    pageTitles,
    sitemapHtml,
  };
  // The renderers' sources and libraries go into the id too: a change to how
  // pages are rendered must drop pages cached by an earlier deploy, like a
  // shell change.
  const hash = createHash("sha256").update(JSON.stringify(shell));
  for (const file of RENDER_SOURCES) hash.update(readFileSync(join(HERE, file)));
  for (const name of RENDER_LIBRARIES)
    hash.update(readFileSync(join(HERE, "node_modules", name, "package.json")));
  const id = hash.digest("hex").slice(0, 16);
  // The commits stay out of the id: pages are cached by their version's
  // commit as well, so a commit that moves (main's, on every docs publish)
  // must not drop the pages of the versions that did not.
  return { id, ...shell, commits };
}

/**
 * Escapes text for the label of a Markdown link.
 *
 * @param text - Plain text.
 * @returns The text with backslashes and square brackets escaped.
 */
function markdownLinkText(text: string): string {
  return text.replace(/[\\[\]]/g, "\\$&");
}

/**
 * Writes llms.txt (an index of the docs for language models, per
 * https://llmstxt.org) and llms-full.txt (every doc in one file).
 *
 * @param context - Site-wide values.
 * @param rendered - The docs and sidebar.
 * @param facts - What the home page shows, so llms.txt states the same facts in the same words.
 * @param outDir - Output directory.
 */
function writeLlmsTxt(
  context: SiteContext,
  rendered: RenderedDocs,
  facts: HomeFacts,
  outDir: string,
): void {
  const { origin, docsVersion, repo } = context.values;
  const byKey = new Map(rendered.docs.map((d) => [d.key, d]));
  const status = context.flags.prerelease
    ? "Bookclerk has not had a release yet: these docs describe the unstable development version on main."
    : `These docs describe Bookclerk ${docsVersion}.`;
  const lines = [
    "# Bookclerk",
    "",
    `> ${SUMMARY} It is free, self-hosted software (GNU AGPL v3 or later) with a command-line tool, a daemon with a web interface, and a plugin system for stores and destinations.`,
    "",
    `${status} Each doc below is Markdown; the same page as HTML is at the URL without \`.md\`. Source code: ${repo}. Every doc in one file: ${origin}/llms-full.txt. Every page also answers a request with \`Accept: text/markdown\` in Markdown; the home, download, developers, principles, privacy and security pages are at ${origin}/index.md, ${origin}/download.md, ${origin}/developers.md, ${origin}/principles.md, ${origin}/privacy.md and ${origin}/security.md.`,
    "",
  ];
  if (context.flags.demo) {
    lines.push(
      `Live demo: ${context.values.demoUrl} gives a visitor their own private copy of Bookclerk in the browser for 30 minutes, to sign in to their stores, scan their library and search it. It cannot download books, and it signs the stores out and deletes the copy when the demo ends.`,
      "",
    );
  }
  // llms.txt allows no headings before the first link section, so the home
  // page's features and questions go in as lists.
  lines.push(
    "What Bookclerk does:",
    "",
    ...facts.features.map(({ name, text }) => `- **${name}.** ${text}`),
    "",
  );
  lines.push(
    "Common questions:",
    "",
    ...facts.faq.map(({ question, answer }) => `- **${question}** ${answer}`),
    "",
  );
  const groups = rendered.nav;
  const designAt = groups.findIndex((g) => g.title === NAV.at(-1)?.title);
  for (const [i, group] of groups.entries()) {
    // llms.txt reserves "Optional" for links a reader can skip.
    lines.push(`## ${i === designAt ? "Optional" : group.title}`, "");
    if (i === 0)
      lines.push(
        `- [Overview](${origin}${docMarkdownUrl("README")}): How the documentation is organized`,
      );
    for (const { key, title } of group.pages) {
      const description = byKey.get(key)?.description ?? "";
      lines.push(
        `- [${markdownLinkText(title)}](${origin}${docMarkdownUrl(key)})${description ? `: ${description}` : ""}`,
      );
    }
    lines.push("");
  }
  writeFileSync(join(outDir, "llms.txt"), lines.join("\n"));

  // The generated API reference is too large for one file; llms.txt links it.
  const full = [`# Bookclerk documentation (${docsVersion})`, "", `> ${SUMMARY}`, ""];
  for (const key of [
    "README",
    ...groups.flatMap((g) => g.pages.map((p) => p.key)).filter((k) => byKey.has(k)),
  ]) {
    const doc = byKey.get(key);
    if (doc === undefined) continue;
    full.push("---", "", `Source: ${origin}${docMarkdownUrl(key)}`, "", doc.markdown.trim(), "");
  }
  writeFileSync(join(outDir, "llms-full.txt"), full.join("\n"));
}

/**
 * Writes the fallback sitemap.xml and robots.txt.
 *
 * @param context - Site-wide values.
 * @param paths - URL paths of every indexable page.
 * @param outDir - Output directory.
 */
function writeCrawlerFiles(context: SiteContext, paths: readonly string[], outDir: string): void {
  const { origin } = context.values;
  // The Worker answers /sitemap.xml with every docs page and its date; this
  // copy is what it falls back to when the docs repository cannot be read.
  writeFileSync(
    join(outDir, "sitemap.xml"),
    sitemapXml(
      origin,
      paths.map((path) => ({ path, lastmod: null })),
    ),
  );
  writeFileSync(join(outDir, "robots.txt"), robotsTxt(origin));
}

/**
 * The Content Signals policy text, as comments, that robots.txt opens with.
 *
 * The wording is Cloudflare's Content Signals Policy (contentsignals.org)
 * with a line for its `use` field, so crawlers read the terms the
 * `Content-Signal` line refers to.
 */
const CONTENT_SIGNALS_POLICY = `# As a condition of accessing this website, you agree to abide by the
# following content signals:

# (a)  If a content-signal = yes, you may collect content for the
#      corresponding use.
# (b)  If a content-signal = no, you may not collect content for the
#      corresponding use.
# (c)  If the website operator does not include a content signal for a
#      corresponding use, the website operator neither grants nor restricts
#      permission via content signal with respect to the corresponding use.

# The content signals and their meanings are:

# search: building a search index and providing search results (e.g., returning
#         hyperlinks and short excerpts from your website's contents). Search
#         does not include providing AI-generated search summaries.
# ai-input: inputting content into one or more AI models (e.g., retrieval
#           augmented generation, grounding, or other real-time taking of
#           content for generative AI search answers).
# ai-train: training or fine-tuning AI models.
# use: what may be kept and reused after accessing the content. "reference"
#      means index, excerpt, and link back to the source page.

# ANY RESTRICTIONS EXPRESSED VIA CONTENT SIGNALS ARE EXPRESS RESERVATIONS OF
# RIGHTS UNDER ARTICLE 4 OF THE EUROPEAN UNION DIRECTIVE 2019/790 ON COPYRIGHT
# AND RELATED RIGHTS IN THE DIGITAL SINGLE MARKET.
`;

/**
 * The site's robots.txt: every crawler may read every page, under content
 * signals that allow search, AI input and AI training, and limit what is
 * kept to indexing, excerpts and a link back to the source page
 * (`use=reference`).
 *
 * @param origin - Site origin, without a trailing slash.
 * @returns The file's text.
 */
function robotsTxt(origin: string): string {
  return [
    CONTENT_SIGNALS_POLICY,
    "User-agent: *",
    "Content-Signal: search=yes, ai-input=yes, ai-train=yes, use=reference",
    "Allow: /",
    "",
    `Sitemap: ${origin}/sitemap.xml`,
    "",
  ].join("\n");
}

/**
 * Writes the IndexNow key file `<key>.txt`, which IndexNow fetches to check
 * that a submission came from the site (the indexnow workflow submits).
 * Written last, so a key that names one of the site's own files is refused
 * rather than replacing it.
 *
 * @param key - The validated key.
 * @param outDir - Output directory.
 * @throws {Error} When `<key>.txt` already exists, as `llms-full.txt` does.
 */
function writeIndexNowKey(key: string, outDir: string): void {
  const file = join(outDir, `${key}.txt`);
  if (existsSync(file))
    throw new Error(`SITE_INDEXNOW_KEY names one of the site's files: ${key}.txt`);
  writeFileSync(file, `${key}\n`);
}

/**
 * Builds the whole site.
 *
 * @param env - Release state (see top).
 * @param outDir - Output directory; replaced entirely.
 * @param shellFile - Where to write the docs shell (JSON).
 * @returns Published top-level file names, sorted.
 */
export function build(
  env: BuildEnv,
  outDir: string,
  shellFile: string = DOCS_SHELL_FILE,
): string[] {
  const state = readState(env);
  const context = templateContext(state);
  const src = join(HERE, "src");
  const partials: Record<string, string> = {};
  for (const file of readdirSync(join(src, "partials"))) {
    if (file.endsWith(".html"))
      partials[file.slice(0, -5)] = readFileSync(join(src, "partials", file), "utf8");
  }
  partials["logo"] = inlineLogo(
    readFileSync(join(REPO_ROOT, "assets/brand/svg/bookclerk-logo.svg"), "utf8"),
  );
  partials["catalog"] = catalogCards();

  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  const indexable: string[] = [];
  let facts: HomeFacts | null = null;
  const rendered = renderDocs(join(REPO_ROOT, "docs"), context.values.blobBase, GENERATED_TITLES);
  const docKeys = new Set(rendered.docs.map((d) => d.key));
  for (const page of PAGES) {
    let html = render(
      readFileSync(join(src, page.file), "utf8"),
      pageContext(context, page),
      partials,
    );
    const pageFacts = page.path === "/" ? homeFacts(html) : null;
    if (pageFacts !== null) facts = pageFacts;
    html = html.replace(JSONLD_MARKER, () =>
      jsonLd(pageFacts === null ? null : homeJsonLd(context, pageFacts)),
    );
    if (page.source) {
      if (html.split(SOURCE_MARKER).length !== 2)
        throw new Error(`${page.file} needs exactly one ${SOURCE_MARKER}`);
      // The key places the file at the repository root, so its relative
      // links resolve from there (`docs/…` becomes a docs page). Once a
      // release's docs are published they come from its tag, so a link to a
      // newer doc falls back to GitHub; build.test.ts fails the deploy then.
      const doc = renderDoc(
        readFileSync(join(REPO_ROOT, page.source), "utf8"),
        `../${page.source.replace(/\.md$/, "")}`,
        {
          keys: docKeys,
          blobBase: context.values.blobBase,
        },
      );
      html = html.replace(SOURCE_MARKER, () => doc.html);
      if (page.markdown) writeFileSync(join(outDir, page.markdown.slice(1)), doc.markdown);
    }
    writeFileSync(join(outDir, page.file), html);
    if (page.markdown && !page.source) {
      // Template values are validated tags, dates, commit ids and URLs, so
      // HTML escaping leaves them unchanged in Markdown too.
      const md = render(
        readFileSync(join(src, page.markdown.slice(1)), "utf8"),
        pageContext(context, page),
        partials,
      );
      writeFileSync(join(outDir, page.markdown.slice(1)), md);
    }
    if (page.indexable) indexable.push(page.path);
  }
  indexable.push(
    docUrl("README"),
    ...rendered.nav.flatMap((g) => g.pages.map((p) => docUrl(p.key))),
  );
  mkdirSync(dirname(shellFile), { recursive: true });
  writeFileSync(
    shellFile,
    JSON.stringify(
      buildDocsShell(context, partials, rendered, docsVersions(state), state.docsCommits),
    ),
  );
  writeCrawlerFiles(context, indexable, outDir);
  if (facts === null) throw new Error("PAGES has no home page");
  writeLlmsTxt(context, rendered, facts, outDir);
  for (const file of STATIC_FILES) cpSync(join(src, file), join(outDir, file));
  // The favicons and the Open Graph image are the only files other origins
  // may embed and read; their rules follow the closed `/*` defaults.
  appendFileSync(join(outDir, "_headers"), `\n${openAssetHeaders()}`);
  mkdirSync(join(outDir, "assets"));
  for (const file of HASHED_ASSETS) cpSync(join(src, file), join(outDir, assetUrl(file).slice(1)));
  mkdirSync(join(outDir, "fonts"));
  for (const file of readdirSync(join(src, "fonts"))) {
    if (FONT_FILE.test(file)) cpSync(join(src, "fonts", file), join(outDir, "fonts", file));
  }
  for (const [from, to] of BRAND_FILES)
    cpSync(join(REPO_ROOT, "assets/brand", from), join(outDir, to));
  // The Worker renders a docs snapshot only at a commit listed here.
  const historyFile = (env["SITE_DOCS_HISTORY_FILE"] ?? "").trim();
  const history = historyFile === "" ? [] : parseDocsHistory(readFileSync(historyFile, "utf8"));
  writeFileSync(
    join(outDir, PUBLISHED_COMMITS_FILE),
    history.map((commit) => `${commit}\n`).join(""),
  );
  if (state.indexNowKey !== null) writeIndexNowKey(state.indexNowKey, outDir);
  return readdirSync(outDir).sort();
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const files = build(process.env, join(HERE, "dist"));
  console.log(`built ${files.length} files into dist/`);
}
