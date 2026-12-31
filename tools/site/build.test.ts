// Tests for build.ts: release-state validation, the template engine and the
// rendered pages in both release states. Run with `npm test`.

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "vitest";
import { URL } from "node:url";

import {
  assetUrl,
  build,
  docsVersions,
  HASHED_ASSETS,
  escapeHtml,
  inlineLogo,
  jsonLd,
  parseDocsCommits,
  parseDocsHistory,
  plainText,
  readState,
  render,
  templateContext,
} from "./build.ts";
import type { BuildEnv } from "./build.ts";
import { SHELL_MARKERS } from "./render.ts";
import { catalogRecords } from "./catalog.ts";
import { OPEN_ASSET_HEADERS, OPEN_ASSETS } from "./cross-origin.ts";
import type { DocsShell } from "./render.ts";

/** One node of the home page's JSON-LD `@graph`, as these tests read it. */
interface LdNode {
  /** The schema.org type. */
  "@type": string;
  /** SoftwareApplication: its version, when there is a release. */
  softwareVersion?: string;
  /** SoftwareApplication: one `name: text` entry per feature card. */
  featureList?: string[];
  /** Organization: the contact address. */
  email?: string;
  /** FAQPage: the questions and answers. */
  mainEntity?: { name: string; acceptedAnswer: { text: string } }[];
}

/**
 * Reads the JSON-LD graph of a rendered page.
 *
 * @param html - The page.
 * @returns The graph's nodes.
 */
function ldGraph(html: string): LdNode[] {
  const json = html.match(/<script type="application\/ld\+json">(.*?)<\/script>/)?.[1];
  assert.ok(json !== undefined, "the page has no JSON-LD");
  const parsed: { "@graph": LdNode[] } = JSON.parse(json);
  return parsed["@graph"];
}

/**
 * Finds the node of one type in a JSON-LD graph.
 *
 * @param graph - The graph's nodes.
 * @param type - The schema.org type.
 * @returns The node.
 */
function ldNode(graph: readonly LdNode[], type: string): LdNode {
  const node = graph.find((n) => n["@type"] === type);
  assert.ok(node !== undefined, `no ${type} node`);
  return node;
}

/** Release state of a repository with no release yet. */
const PRE: BuildEnv = {
  SITE_COMMIT: "b6adae4d0123456789abcdef0123456789abcdef",
  SITE_BUILT_ON: "2026-10-23",
};

/** Release state after a first release. */
const REL: BuildEnv = {
  ...PRE,
  SITE_RELEASE_TAG: "v0.1.0",
  SITE_RELEASE_DATE: "2026-12-01",
  SITE_DOCS_VERSIONS: "v0.1.0",
};

/** A deployment with a hosted demo. */
const DEMO: BuildEnv = { SITE_DEMO_URL: "https://demo.bookclerk.app" };

/**
 * Builds the site into a temporary directory.
 *
 * @param env - Release state.
 * @returns The published files, a reader for one of them, the docs shell and a
 *   clean-up.
 */
function built(env: BuildEnv): {
  files: string[];
  page: (name: string) => string;
  shell: () => DocsShell;
  done: () => void;
} {
  const root = mkdtempSync(join(tmpdir(), "bookclerk-site-"));
  const dir = join(root, "dist");
  const shellFile = join(root, "docs-shell.json");
  const files = build(env, dir, shellFile);
  return {
    files,
    page: (name: string) => readFileSync(join(dir, name), "utf8"),
    shell: () => JSON.parse(readFileSync(shellFile, "utf8")),
    done: () => rmSync(root, { recursive: true, force: true }),
  };
}

test("escapeHtml escapes markup and quotes", () => {
  assert.equal(
    escapeHtml(`<a href="x">'&'</a>`),
    "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;",
  );
});

test("readState treats a missing tag as no release", () => {
  assert.equal(readState(PRE).release, null);
  assert.equal(readState({ ...PRE, SITE_RELEASE_TAG: "  " }).release, null);
});

test("readState accepts a release tag with its date", () => {
  assert.deepEqual(readState(REL).release, { tag: "v0.1.0", date: "2026-12-01" });
  assert.equal(readState({ ...REL, SITE_RELEASE_TAG: "v1.2.3-rc.1" }).release?.tag, "v1.2.3-rc.1");
});

test("readState rejects malformed values", () => {
  for (const env of [
    { ...PRE, SITE_COMMIT: "" },
    { ...PRE, SITE_COMMIT: "main" },
    { ...PRE, SITE_COMMIT: "abc123" },
    { ...PRE, SITE_BUILT_ON: "23 Oct 2026" },
    { ...REL, SITE_RELEASE_TAG: "1.0.0" },
    { ...REL, SITE_RELEASE_TAG: "v1.0.0<script>" },
    { ...REL, SITE_RELEASE_TAG: "v1.0.0\nv2.0.0" },
    { ...REL, SITE_RELEASE_DATE: "" },
    { ...PRE, SITE_ORIGIN: "http://bookclerk.app" },
    { ...PRE, SITE_ORIGIN: "https://bookclerk.app/" },
    { ...PRE, SITE_ORIGIN: "https://Bookclerk.app" },
    { ...PRE, SITE_ORIGIN: 'https://bookclerk.app"><script>' },
  ]) {
    assert.throws(() => readState(env), Error, JSON.stringify(env));
  }
});

test("render fills values, sections and partials", () => {
  const ctx = { values: { name: "<b>" }, flags: { on: true, off: false } };
  const out = render("{{> p}}{{#on}}yes{{/on}}{{#off}}no{{/off}}{{^off}}not off{{/off}}", ctx, {
    p: "[{{name}}]",
  });
  assert.equal(out, "[&lt;b&gt;]yesnot off");
});

test("render fails on unknown names instead of leaving holes", () => {
  const ctx = { values: {}, flags: {} };
  assert.throws(() => render("{{missing}}", ctx, {}), /unknown value/);
  assert.throws(() => render("{{#missing}}x{{/missing}}", ctx, {}), /unknown flag/);
  assert.throws(() => render("{{> missing}}", ctx, {}), /unknown partial/);
  assert.throws(() => render("{{ spaced }}", ctx, {}), /unrendered/);
});

test("repository links follow the docs' release tag", () => {
  assert.match(templateContext(readState(PRE)).values.blobBase, /\/blob\/[0-9a-f]{7,40}\/$/);
  assert.match(templateContext(readState(REL)).values.blobBase, /\/blob\/v0\.1\.0\/$/);
  const unpublished = templateContext(readState({ ...REL, SITE_DOCS_VERSIONS: "" }));
  assert.match(unpublished.values.blobBase, /\/blob\/[0-9a-f]{7,40}\/$/);
  assert.equal(unpublished.values.docsVersion, "Development (main)");
});

test("inlineLogo keeps the wordmark recolorable and drops editor attributes", () => {
  const svg = inlineLogo(
    readFileSync(new URL("../../assets/brand/svg/bookclerk-logo.svg", import.meta.url), "utf8"),
  );
  assert.ok(svg.startsWith('<svg class="logo" '));
  assert.ok(svg.includes('class="bookclerk-wordmark"'));
  assert.ok(svg.includes('aria-labelledby="logo-title"'));
  assert.ok(!svg.includes("bx:"));
  assert.ok(!svg.includes('id="title"'));
});

test("no page of the website names Audible", () => {
  for (const env of [
    { ...PRE, ...DEMO },
    { ...REL, ...DEMO },
  ]) {
    const site = built(env);
    try {
      for (const stem of ["index", "download", "developers", "principles", "privacy", "404"])
        for (const name of [`${stem}.html`, `${stem}.md`])
          assert.doesNotMatch(site.page(name), /audible/i, name);
    } finally {
      site.done();
    }
  }
});

test("a pre-release build says so on every page", () => {
  const site = built(PRE);
  try {
    for (const name of [
      "index.html",
      "download.html",
      "developers.html",
      "principles.html",
      "privacy.html",
      "security.html",
      "404.html",
    ]) {
      const html = site.page(name);
      assert.ok(html.includes('<span class="badge">Pre-release</span>'), name);
      // A landmark, so screen-reader users can find and skip the notice.
      assert.ok(html.includes('<aside class="ribbon" aria-label="Pre-release notice">'), name);
      assert.ok(html.includes("b6adae4"), name);
      assert.ok(!html.includes("{{"), name);
    }
    assert.ok(site.page("download.html").includes("None yet"));
    assert.ok(site.page("index.html").includes("Try the preview"));
  } finally {
    site.done();
  }
});

test("a release build drops the pre-release notices", () => {
  const site = built(REL);
  try {
    for (const name of [
      "index.html",
      "download.html",
      "developers.html",
      "principles.html",
      "privacy.html",
      "security.html",
      "404.html",
    ]) {
      assert.ok(!site.page(name).includes("Pre-release"), name);
    }
    assert.ok(site.page("download.html").includes("/releases/tag/v0.1.0"));
    assert.ok(site.page("index.html").includes("Download v0.1.0"));
  } finally {
    site.done();
  }
});

test("plainText drops every tag and leaves no angle bracket", () => {
  assert.equal(
    plainText('<p class="x">Tom &amp; Jerry&#39;s <a href="/">home</a></p>'),
    "Tom & Jerry's home",
  );
  assert.equal(plainText("<scr<script>ipt>alert(1)"), "iptalert(1)");
  assert.ok(!plainText("a <b <c>> &lt;d&gt;").includes("<"));
});

test("readState accepts a demo origin and rejects anything else", () => {
  assert.equal(readState(PRE).demoUrl, null);
  assert.equal(readState({ ...PRE, SITE_DEMO_URL: " " }).demoUrl, null);
  assert.equal(readState({ ...PRE, ...DEMO }).demoUrl, "https://demo.bookclerk.app");
  for (const url of [
    "http://demo.bookclerk.app",
    "https://demo.bookclerk.app/",
    "javascript:alert(1)",
    'https://demo.bookclerk.app"><script>',
  ]) {
    assert.throws(() => readState({ ...PRE, SITE_DEMO_URL: url }), /SITE_DEMO_URL/, url);
  }
});

test("a build without a demo links to none", () => {
  for (const env of [PRE, REL]) {
    const site = built(env);
    try {
      for (const name of [
        "index.html",
        "download.html",
        "developers.html",
        "principles.html",
        "privacy.html",
        "security.html",
        "404.html",
        "index.md",
        "download.md",
        "privacy.md",
        "security.md",
        "llms.txt",
      ]) {
        assert.doesNotMatch(site.page(name), /live demo|demo\.bookclerk/i, name);
      }
      assert.ok(site.page("index.html").includes('href="#how">See how it works'));
    } finally {
      site.done();
    }
  }
});

test("before a release the demo leads the home and download pages", () => {
  const site = built({ ...PRE, ...DEMO });
  try {
    const home = site.page("index.html");
    const hero = home.slice(
      home.indexOf('class="btn-row"'),
      home.indexOf("</div>", home.indexOf('class="btn-row"')),
    );
    assert.match(
      hero,
      /class="btn btn-primary btn-arrow" href="https:\/\/demo.bookclerk.app">Try the live demo/,
    );
    assert.match(hero, /class="btn btn-secondary" href="\/download">Get the preview/);
    assert.ok(!home.includes("Try the preview"));
    assert.ok(home.includes('<div class="demo-strip">'));
    assert.ok(home.includes("Can I try Bookclerk without installing it?"));
    for (const name of ["index.html", "download.html", "404.html"]) {
      assert.ok(site.page(name).includes('<a href="https://demo.bookclerk.app">Demo</a>'), name);
      assert.ok(
        site.page(name).includes('<a href="https://demo.bookclerk.app">Live demo</a>'),
        name,
      );
    }
    const download = site.page("download.html");
    assert.ok(download.indexOf('class="demo-card"') < download.indexOf('class="status-card"'));
    assert.ok(download.includes("try Bookclerk in your browser"));
    assert.ok(site.page("llms.txt").includes("Live demo: https://demo.bookclerk.app "));
    assert.ok(site.page("index.md").includes("[Try the live demo](https://demo.bookclerk.app)"));
  } finally {
    site.done();
  }
});

test("after a release the demo follows the download", () => {
  const site = built({ ...REL, ...DEMO });
  try {
    const home = site.page("index.html");
    assert.ok(
      home.indexOf("Download v0.1.0") <
        home.indexOf(
          'class="btn btn-secondary" href="https://demo.bookclerk.app">Try the live demo',
        ),
    );
    assert.ok(!home.includes("Get the preview"));
    const download = site.page("download.html");
    assert.ok(download.indexOf('class="status-card"') < download.indexOf('class="demo-card"'));
  } finally {
    site.done();
  }
});

test("the build publishes pages, styles, headers and brand assets", () => {
  const site = built(PRE);
  try {
    for (const name of [
      "index.html",
      "download.html",
      "developers.html",
      "developers.md",
      "principles.html",
      "principles.md",
      "privacy.html",
      "privacy.md",
      "security.html",
      "security.md",
      "404.html",
      "sitemap.css",
      "_headers",
      "robots.txt",
      "sitemap.xml",
      "llms.txt",
      "llms-full.txt",
      "social-card.png",
      "link-icon.svg",
      "favicon.ico",
      "favicon.svg",
      "favicon-16x16.png",
      "favicon-32x32.png",
      "favicon-96x96.png",
      "apple-touch-icon.png",
      "android-chrome-192x192.png",
      "android-chrome-512x512.png",
      "bookclerk-mark.svg",
      "site.webmanifest",
    ]) {
      assert.ok(site.files.includes(name), name);
    }
    assert.match(site.page("_headers"), /Content-Security-Policy: default-src 'none'/);
    // Every icon the page head declares is published, and the head declares
    // the full set favicon checkers and search engines look for.
    const head = site.page("index.html");
    for (const href of head.matchAll(
      /<link rel="(?:icon|apple-touch-icon|manifest)"[^>]*href="\/([^"]+)"/g,
    )) {
      assert.ok(site.files.includes(href[1] ?? ""), href[0]);
    }
    for (const tag of [
      '<link rel="icon" type="image/svg+xml" href="/favicon.svg">',
      '<link rel="icon" type="image/png" sizes="96x96" href="/favicon-96x96.png">',
      '<link rel="icon" type="image/png" sizes="16x16" href="/favicon-16x16.png">',
      '<meta name="apple-mobile-web-app-title" content="Bookclerk">',
    ]) {
      assert.ok(head.includes(tag), tag);
    }
    // The Worker renders /sitemap; only its shell is baked.
    assert.ok(!site.files.includes("sitemap.html"));
  } finally {
    site.done();
  }
});

test("styles and scripts are published under content-hashed names browsers keep for a year", () => {
  const site = built(PRE);
  try {
    for (const file of HASHED_ASSETS) {
      const url = assetUrl(file);
      assert.match(url, /^\/assets\/[a-z]+\.[0-9a-f]{12}\.(?:css|js)$/);
      assert.equal(
        site.page(url.slice(1)),
        readFileSync(new URL(`src/${file}`, import.meta.url), "utf8"),
      );
      // The plain name is gone, so nothing can be served stale under it.
      assert.ok(!site.files.includes(file), file);
    }
    for (const name of ["index.html", "download.html", "privacy.html", "404.html"]) {
      const html = site.page(name);
      assert.ok(html.includes(`<link rel="stylesheet" href="${assetUrl("site.css")}">`), name);
      assert.ok(html.includes(`<script src="${assetUrl("site.js")}" defer></script>`), name);
      assert.ok(!/(?:href|src)="\/(?:site|catalog|docs)\.(?:css|js)"/.test(html), name);
    }
    assert.ok(site.page("index.html").includes(`src="${assetUrl("catalog.js")}"`));
    assert.ok(JSON.stringify(site.shell()).includes(`src=\\"${assetUrl("docs.js")}\\"`));
    assert.match(
      site.page("_headers"),
      /\/assets\/\*\n  Cache-Control: public, max-age=31536000, immutable/,
    );
  } finally {
    site.done();
  }
});

test("pages load fonts from the site itself, and every font they name is published", () => {
  const site = built(PRE);
  try {
    const css = site.page(assetUrl("site.css").slice(1));
    const named = [...css.matchAll(/url\("\/fonts\/([^"]+)"\)/g)].flatMap((m) => m[1] ?? []);
    assert.ok(named.length > 0);
    // The heading self-links draw their icon from the published SVG.
    assert.match(css, /\.heading-anchor::before \{[^}]*\bmask: url\("\/link-icon\.svg"\)/);
    assert.ok(site.page("link-icon.svg").startsWith("<svg"));
    for (const name of ["index.html", "download.html", "404.html"]) {
      const html = site.page(name);
      // No third-party origin may block rendering or learn who visits.
      assert.ok(!/fonts\.(googleapis|gstatic)\.com/.test(html), name);
      for (const [, font] of html.matchAll(/<link rel="preload" href="\/fonts\/([^"]+)"/g))
        assert.ok(font !== undefined && named.includes(font), `${name}: ${font}`);
    }
    for (const font of named) assert.ok(site.page(`fonts/${font}`).length > 0, font);
    for (const license of ["OFL-sourcesans3.txt", "OFL-literata.txt", "OFL-ibmplexmono.txt"]) {
      assert.match(site.page(`fonts/${license}`), /SIL Open Font License/);
    }
    assert.match(
      site.page("_headers"),
      /\/fonts\/\*\n  Cache-Control: public, max-age=31536000, immutable/,
    );
  } finally {
    site.done();
  }
});

test("the docs keep a way to the page's sections at every width", () => {
  const site = built(PRE);
  try {
    // Where the rail goes, its menu takes over, before the sidebar's joins it.
    const css = site.page(assetUrl("site.css").slice(1));
    const start = css.indexOf("@media (max-width: 1200px) {");
    const block = css.slice(start, css.indexOf("\n}\n", start));
    assert.ok(start >= 0);
    assert.match(block, /\.toc \{\s*display: none;\s*\}/);
    assert.match(block, /\.docs-menus \{\s*display: flex;/);
  } finally {
    site.done();
  }
});

test("the home page's structured data names the project license", () => {
  const site = built(PRE);
  try {
    const html = site.page("index.html");
    const licenses = [...html.matchAll(/"license":"([^"]+)"/g)].map((m) => m[1]);
    assert.deepEqual(licenses, [
      "https://www.gnu.org/licenses/agpl-3.0.html",
      "https://www.gnu.org/licenses/agpl-3.0.html",
    ]);
  } finally {
    site.done();
  }
});

test("readState defaults the origin and accepts another", () => {
  assert.equal(readState(PRE).origin, "https://bookclerk.app");
  assert.equal(
    readState({ ...PRE, SITE_ORIGIN: "https://staging.bookclerk.app" }).origin,
    "https://staging.bookclerk.app",
  );
});

test("jsonLd cannot close its script element", () => {
  const out = jsonLd({ name: "</script><script>alert(1)</script>" });
  assert.equal(out.match(/<\/script>/g)?.length, 1);
  assert.ok(out.includes("\\u003c/script>"));
  assert.equal(jsonLd(null), "");
});

test("pages carry search and preview metadata", () => {
  const site = built({ ...PRE, SITE_ORIGIN: "https://example.org" });
  try {
    const home = site.page("index.html");
    assert.match(home, /<link rel="canonical" href="https:\/\/example.org\/">/);
    assert.match(
      home,
      /<meta property="og:image" content="https:\/\/example.org\/social-card.png">/,
    );
    assert.match(home, /<meta name="twitter:card" content="summary_large_image">/);
    const ld = ldGraph(home);
    const app = ldNode(ld, "SoftwareApplication");
    assert.ok(!("softwareVersion" in app));
    assert.equal(ldNode(ld, "Organization").email, "contact@bookclerk.app");
    // Structured data repeats the page; it never says what visitors cannot see.
    // The page body only: the JSON-LD itself sits in <head>.
    const text = plainText(home.slice(home.indexOf("<main"), home.indexOf("</main>")));
    const questions = ldNode(ld, "FAQPage").mainEntity ?? [];
    assert.equal(questions.length, 7);
    for (const q of questions) {
      assert.ok(text.includes(q.name), q.name);
      assert.ok(text.includes(q.acceptedAnswer.text), q.acceptedAnswer.text);
    }
    const features = app.featureList ?? [];
    assert.equal(features.length, 6);
    for (const f of features) assert.ok(text.includes(f.split(": ")[1] ?? f), f);
    assert.equal((home.match(/<title>/g) ?? []).length, 1);

    const missing = site.page("404.html");
    assert.match(missing, /<meta name="robots" content="noindex">/);
    assert.ok(!missing.includes('rel="canonical"'));

    // Docs pages are filled in by the Worker (worker.test.ts checks them).
    const shell = site.shell();
    assert.equal(shell.origin, "https://example.org");
    assert.match(shell.html, /<link rel="canonical" href="https:\/\/example.org%%pagePath%%">/);
    assert.match(shell.html, /<link rel="alternate" type="text\/markdown" href="%%markdownUrl%%"/);
    assert.match(shell.html, /<meta property="og:type" content="article">/);
    assert.ok(!site.files.includes("docs"), "docs pages are not static files");
  } finally {
    site.done();
  }
});

test("a release build states its version in structured data", () => {
  const site = built(REL);
  try {
    assert.equal(
      ldNode(ldGraph(site.page("index.html")), "SoftwareApplication").softwareVersion,
      "0.1.0",
    );
  } finally {
    site.done();
  }
});

test("crawler and agent files list the site", () => {
  const site = built(PRE);
  try {
    const sitemap = site.page("sitemap.xml");
    assert.ok(sitemap.includes("<loc>https://bookclerk.app/</loc>"));
    assert.ok(sitemap.includes("<loc>https://bookclerk.app/docs/plugins</loc>"));
    assert.ok(!sitemap.includes("/404"));
    const robots = site.page("robots.txt");
    assert.match(robots, /^Sitemap: https:\/\/bookclerk.app\/sitemap.xml$/m);
    assert.match(
      robots,
      /^User-agent: \*\nContent-Signal: search=yes, ai-input=yes, ai-train=yes, use=reference\nAllow: \/$/m,
    );
    assert.ok(robots.startsWith("# As a condition of accessing this website"));
    assert.ok(robots.includes("# use: what may be kept and reused after accessing the content."));
    assert.ok(robots.includes("RIGHTS UNDER ARTICLE 4 OF THE EUROPEAN UNION DIRECTIVE 2019/790"));
    assert.ok(!/^Disallow:/m.test(robots), "nothing is blocked");

    const llms = site.page("llms.txt");
    assert.ok(llms.startsWith("# Bookclerk\n\n> "));
    assert.match(llms, /^- \[[^\]]+\]\(https:\/\/bookclerk.app\/docs\/plugins\/index.md\): \S/m);
    assert.match(llms, /^## Optional$/m);
    assert.ok(llms.includes("unstable development version"));
    assert.ok(llms.includes("https://bookclerk.app/security.md"));
    assert.ok(llms.includes("- **One wishlist for every store.** Wish for a book once"));
    assert.ok(llms.includes("- **Which stores are supported?** Libro.fm, Chirp"));
    // No headings between the summary and the first link section.
    assert.doesNotMatch(llms.slice(0, llms.indexOf("\n## ")), /\n#/);
    assert.match(
      llms,
      /^- \[Rust plugin SDK\]\(https:\/\/bookclerk.app\/docs\/plugins\/sdk\/rust\/index.md\): \S/m,
    );
    const full = site.page("llms-full.txt");
    assert.ok(full.includes("Source: https://bookclerk.app/docs/plugins/index.md"));
    // Links in the combined file point at the site, never at bare .md paths.
    assert.ok(full.includes("](/docs/"));
    assert.ok(!/\]\((?!https?:|\/|#|mailto:)[^)]*\.md/.test(full));
  } finally {
    site.done();
  }
});

test("home, download, developers, principles, privacy and security pages have Markdown versions that keep their sections", () => {
  for (const env of [PRE, REL, { ...PRE, ...DEMO }, { ...REL, ...DEMO }]) {
    const site = built(env);
    try {
      for (const [html, md] of [
        ["index.html", "index.md"],
        ["download.html", "download.md"],
        ["developers.html", "developers.md"],
        ["principles.html", "principles.md"],
        ["privacy.html", "privacy.md"],
        ["security.html", "security.md"],
      ] as const) {
        const page = site.page(html);
        const markdown = site.page(md);
        assert.match(page, new RegExp(`<link rel="alternate" type="text/markdown" href="/${md}"`));
        assert.doesNotMatch(markdown, /\{\{|<[a-z]/);
        const sections = [...page.matchAll(/<h2[^>]*>([^<]+)<\/h2>/g)].map((m) => m[1]);
        assert.ok(sections.length > 0, html);
        for (const title of sections)
          assert.ok(markdown.includes(`## ${title}`), `${md} lacks "## ${title}"`);
      }
      assert.equal(
        site.page("index.md").includes("Pre-release"),
        env.SITE_RELEASE_TAG === undefined,
      );
      assert.match(site.page("404.md"), /^# We could not find that page/);
      assert.doesNotMatch(site.page("404.html"), /rel="alternate" type="text\/markdown"/);
    } finally {
      site.done();
    }
  }
});

/**
 * Reads the value of `export const <name> = "<value>";` from another
 * Worker's source, so the privacy page is checked against the cookies that
 * Worker really sets.
 *
 * @param file - Path relative to tools/site/.
 * @param name - The constant's name.
 * @returns Its string value.
 */
function sourceConstant(file: string, name: string): string {
  const source = readFileSync(new URL(file, import.meta.url), "utf8");
  const value = source.match(new RegExp(`^export const ${name} = "([^"]+)";$`, "m"))?.[1];
  assert.ok(value !== undefined, `${file} has no ${name}`);
  return value;
}

test("the privacy page names every cookie the demo and the dashboard set", () => {
  const demo = [
    sourceConstant("../demo/src/inputs.ts", "SESSION_COOKIE"),
    sourceConstant("../demo/src/inputs.ts", "PORTAL_COOKIE"),
  ];
  const dashboard = [
    sourceConstant("../diagnostics-collector/dashboard/session.ts", "SESSION_COOKIE"),
    sourceConstant("../diagnostics-collector/dashboard/auth.ts", "OAUTH_COOKIE"),
  ];
  for (const env of [PRE, REL, { ...PRE, ...DEMO }]) {
    const site = built(env);
    try {
      for (const name of ["privacy.html", "privacy.md"]) {
        const page = site.page(name);
        for (const cookie of dashboard) assert.ok(page.includes(cookie), `${name} lacks ${cookie}`);
        for (const cookie of demo)
          assert.equal(
            page.includes(cookie),
            env.SITE_DEMO_URL !== undefined,
            `${name}: ${cookie}`,
          );
      }
      assert.match(site.page("index.html"), /<a href="\/privacy">Privacy<\/a>/);
    } finally {
      site.done();
    }
  }
});

/**
 * The words of a privacy page, without its markup: tags, Markdown marks,
 * link addresses, table rules and spacing are dropped.
 *
 * @param source - A page's source under src/, from its title on.
 * @returns The words, in order.
 */
function wordsOf(source: string): string[] {
  return source
    .slice(source.search(/<h1>|^# /m))
    .replace(/\{\{> footer\}\}[^]*$/, "")
    .replace(/\]\([^)]*\)/g, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/^\| ---.*$/gm, " ")
    .replace(/^(\{\{[#/]demo\}\})?(?:#+|-) /gm, "$1 ")
    .replace(/\{\{[#/]demo\}\}/g, " $& ")
    .replace(/[*`|[]/g, " ")
    .replace(/&amp;/g, "&")
    .replace(/\s+([.,;:)])/g, "$1")
    .split(/\s+/)
    .filter((word) => word !== "");
}

test("the HTML and Markdown privacy pages say the same", () => {
  const read = (name: string): string =>
    wordsOf(readFileSync(new URL(`src/${name}`, import.meta.url), "utf8")).join(" ");
  const html = read("privacy.html");
  assert.ok(html.length > 5000, "the page's text was read");
  assert.equal(html, read("privacy.md"));
});

test("the security page is SECURITY.md from the repository root, with links kept on the site", () => {
  const source = readFileSync(new URL("../../SECURITY.md", import.meta.url), "utf8");
  const site = built(PRE);
  try {
    const html = site.page("security.html");
    const heading = source.match(/^# (.+)$/m)?.[1];
    assert.ok(heading !== undefined);
    assert.ok(html.includes(`<h1 id="security-policy">${heading}</h1>`));
    for (const [, title = ""] of source.matchAll(/^## (.+)$/gm))
      assert.ok(html.includes(`>${title}</h2>`), title);
    // Docs links stay on the site; only the reporting form itself is on GitHub.
    assert.ok(html.includes('href="/docs/server/security"'));
    assert.ok(!html.includes("github.com/Bookclerk/bookclerk/blob/"));
    assert.ok(!html.includes("<!--source-->"));
    const md = site.page("security.md");
    assert.match(md, /^# Security policy$/m);
    assert.ok(md.includes("](/docs/server/security/index.md)"));
    assert.match(site.page("index.html"), /<a href="\/security">Security<\/a>/);
    assert.doesNotMatch(site.page("index.html"), /github\.com\/Bookclerk\/bookclerk\/security"/);
  } finally {
    site.done();
  }
});

test("the docs versions follow the releases", () => {
  assert.deepEqual(docsVersions(readState(PRE)), [
    { ref: "main", label: "Development (main)", base: "/docs/" },
  ]);
  // A release whose docs are not published yet leaves /docs/ on main.
  assert.deepEqual(docsVersions(readState({ ...REL, SITE_DOCS_VERSIONS: "" })), [
    { ref: "main", label: "Development (main)", base: "/docs/" },
  ]);
  const state = readState({
    ...REL,
    SITE_RELEASE_TAG: "v0.3.0",
    SITE_DOCS_VERSIONS: "v0.2.0\nv0.1.0",
  });
  assert.deepEqual(docsVersions(state), [
    { ref: "v0.2.0", label: "v0.2.0 (latest)", base: "/docs/" },
    { ref: "main", label: "Development (main)", base: "/docs/v/main/" },
    { ref: "v0.1.0", label: "v0.1.0", base: "/docs/v/v0.1.0/" },
  ]);
  assert.throws(
    () => readState({ ...REL, SITE_DOCS_VERSIONS: "v0.1.0 ../main" }),
    /SITE_DOCS_VERSIONS/,
  );
  assert.throws(() => readState({ ...PRE, SITE_DOCS_VERSIONS: "v0.1.0" }), /SITE_RELEASE_TAG/);
  const many = Array.from({ length: 150 }, (_, i) => `v0.${149 - i}.0`);
  const capped = readState({
    ...REL,
    SITE_RELEASE_TAG: "v0.149.0",
    SITE_DOCS_VERSIONS: many.join(" "),
  });
  assert.equal(capped.docsTags.length, 100);
  assert.equal(capped.docsTags[99], "v0.50.0", "the newest tags are kept");
});

test("the docs commits are read for the versions the site serves", () => {
  const main = "a".repeat(40);
  const first = "0123456789abcdef0123456789abcdef01234567";
  assert.deepEqual(parseDocsCommits(""), []);
  assert.deepEqual(parseDocsCommits(` main=${main}\n v0.1.0=${first} `), [
    ["main", main],
    ["v0.1.0", first],
  ]);
  for (const text of [
    "main",
    `main=${main.slice(1)}`,
    `main=${main}0`,
    `main=${main.toUpperCase()}`,
    `=${main}`,
    `../main=${main}`,
    `release=${main}`,
    `main=${main}=${main}`,
    `main=${main} main=${first}`,
  ]) {
    assert.throws(() => parseDocsCommits(text), /SITE_DOCS_COMMITS/, text);
  }
  assert.deepEqual(readState(PRE).docsCommits, {});
  assert.deepEqual(readState({ ...PRE, SITE_DOCS_COMMITS: `main=${main}` }).docsCommits, { main });
  // A commit for a tag the site does not serve docs for is dropped.
  assert.deepEqual(
    readState({ ...REL, SITE_DOCS_COMMITS: `v0.1.0=${first} v0.0.9=${main}` }).docsCommits,
    { "v0.1.0": first },
  );
  assert.throws(() => readState({ ...PRE, SITE_DOCS_COMMITS: "main=abc" }), /SITE_DOCS_COMMITS/);
});

test("the published docs commits are checked and written for the Worker", () => {
  const first = "0123456789abcdef0123456789abcdef01234567";
  const main = "a".repeat(40);
  assert.deepEqual(parseDocsHistory(""), []);
  assert.deepEqual(parseDocsHistory(`${main}\n${first}\n`), [main, first]);
  for (const text of ["abcdef0", `${main}0`, main.toUpperCase(), ` ${main}`, `${main} ${first}`])
    assert.throws(() => parseDocsHistory(text), /SITE_DOCS_HISTORY_FILE/, text);

  const root = mkdtempSync(join(tmpdir(), "bookclerk-docs-history-"));
  const file = join(root, "history.txt");
  writeFileSync(file, `${main}\n${first}\n`);
  const listed = built({ ...REL, SITE_DOCS_HISTORY_FILE: file });
  const none = built(REL);
  try {
    assert.equal(listed.page("docs-commits.txt"), `${main}\n${first}\n`);
    assert.equal(none.page("docs-commits.txt"), "", "without the file no snapshot is served");
  } finally {
    listed.done();
    none.done();
    rmSync(root, { recursive: true, force: true });
  }
});

test("the docs shell carries the commits, which do not change its id", () => {
  const main = "a".repeat(40);
  const plain = built(REL);
  const pinned = built({ ...REL, SITE_DOCS_COMMITS: `main=${main}` });
  const moved = built({ ...REL, SITE_DOCS_COMMITS: `main=${"b".repeat(40)}` });
  try {
    assert.deepEqual(plain.shell().commits, {});
    assert.deepEqual(pinned.shell().commits, { main });
    // Pages are cached by shell id and commit: a commit that moves must not
    // drop the pages of the versions whose commit did not.
    assert.equal(pinned.shell().id, plain.shell().id);
    assert.equal(moved.shell().id, plain.shell().id);
  } finally {
    plain.done();
    pinned.done();
    moved.done();
  }
});

test("the docs shell has every hole and marker the Worker fills, once", () => {
  const site = built(REL);
  try {
    const shell = site.shell();
    for (const marker of SHELL_MARKERS) {
      assert.equal(shell.html.split(`<!--${marker}-->`).length, 2, marker);
    }
    assert.ok(!shell.html.includes("{{"));
    assert.equal(shell.versions[0]?.ref, "v0.1.0");
    // The generated landing pages sit in their shelves, titled by the build.
    const server = shell.nav.find((g) => g.title === "Run a server");
    assert.deepEqual(server?.pages.at(-1), { key: "server/api/README", title: "Web API" });
    const internals = shell.nav.find((g) => g.title === "How it works");
    assert.deepEqual(internals?.pages.at(-1), {
      key: "internals/crates/README",
      title: "Rust crates",
    });
    assert.ok(!shell.nav.some((g) => g.title === "API reference" || g.title === "More"));
  } finally {
    site.done();
  }
});

test("no page asks search engines not to keep a copy", () => {
  // Bing reads noarchive as "leave this page out of Copilot answers", and
  // the site wants to be found and cited there too.
  for (const env of [PRE, REL]) {
    const site = built(env);
    try {
      for (const name of ["index.html", "download.html", "privacy.html", "404.html"])
        assert.ok(!site.page(name).includes("noarchive"), name);
      assert.ok(!JSON.stringify(site.shell()).includes("noarchive"), "docs shell");
    } finally {
      site.done();
    }
  }
});

test("readState reads an IndexNow key and rejects a malformed one", () => {
  assert.equal(readState(PRE).indexNowKey, null);
  assert.equal(readState({ ...PRE, SITE_INDEXNOW_KEY: " " }).indexNowKey, null);
  const key = "0123456789abcdef-ABCDEF";
  assert.equal(readState({ ...PRE, SITE_INDEXNOW_KEY: ` ${key} ` }).indexNowKey, key);
  assert.equal(readState({ ...REL, SITE_INDEXNOW_KEY: key }).indexNowKey, key);
  for (const bad of ["short", "x".repeat(129), "has space key", "../../../etc", "key.txt-key"])
    assert.throws(() => readState({ ...PRE, SITE_INDEXNOW_KEY: bad }), /SITE_INDEXNOW_KEY/, bad);
});

test("a build with an IndexNow key serves the key file", () => {
  const key = "4f0c9d2b7e1a4c3d8b6a5e9f0d1c2b3a";
  const site = built({ ...PRE, SITE_INDEXNOW_KEY: key });
  try {
    assert.ok(site.files.includes(`${key}.txt`));
    assert.equal(site.page(`${key}.txt`), `${key}\n`);
  } finally {
    site.done();
  }
  const plain = built(PRE);
  try {
    assert.ok(
      !plain.files.some(
        (f) => f.endsWith(".txt") && !/^(robots|llms|llms-full|docs-commits)\.txt$/.test(f),
      ),
    );
  } finally {
    plain.done();
  }
});

test("an IndexNow key that names one of the site's files is refused", () => {
  assert.throws(() => built({ ...PRE, SITE_INDEXNOW_KEY: "llms-full" }), /llms-full\.txt/);
});

test("the build ships a four-card fallback stack and never the catalog or its sources", () => {
  const site = built(PRE);
  try {
    assert.ok(!site.files.includes("catalog-records.json"));
    const home = site.page("index.html");
    assert.ok(!home.includes("data-catalog-pool"));
    assert.equal(home.match(/class="catalog-card"/g)?.length, 4);
    for (const file of site.files.filter((f) => /\.(?:html|md|txt|js|json|xml)$/.test(f))) {
      const text = site.page(file);
      for (const record of catalogRecords)
        assert.ok(!text.includes(record.sourceUrl), `${file} leaks ${record.sourceUrl}`);
    }
  } finally {
    site.done();
  }
});

/**
 * The headers Cloudflare's `_headers` rules give one path, as the platform
 * applies them: every rule whose pattern matches, in file order; `! Name`
 * detaches a header an earlier rule set, and a header two rules set is
 * joined with a comma.
 *
 * @param file - The `_headers` text.
 * @param path - A request path such as `/favicon.ico`.
 * @returns The headers, by lower-case name.
 */
function headersFor(file: string, path: string): Map<string, string> {
  const out = new Map<string, string>();
  let matches = false;
  for (const raw of file.split("\n")) {
    const line = raw.trimEnd();
    if (line === "" || line.trimStart().startsWith("#")) continue;
    if (!line.startsWith(" ")) {
      const pattern = line.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replaceAll("*", ".*");
      matches = new RegExp(`^${pattern}$`).test(path);
      continue;
    }
    if (!matches) continue;
    const entry = line.trim();
    if (entry.startsWith("!")) {
      out.delete(entry.slice(1).trim().toLowerCase());
      continue;
    }
    const name = entry.slice(0, entry.indexOf(":")).toLowerCase();
    const value = entry.slice(entry.indexOf(":") + 1).trim();
    const prior = out.get(name);
    out.set(name, prior === undefined ? value : `${prior}, ${value}`);
  }
  return out;
}

test("headersFor applies rules in order, detaches and joins like the platform", () => {
  const file = "/*\n  A: 1\n  B: x\n\n/a.png\n  ! A\n  A: 2\n  B: y\n";
  assert.deepEqual(
    [...headersFor(file, "/a.png")],
    [
      ["b", "x, y"],
      ["a", "2"],
    ],
  );
  assert.deepEqual(
    [...headersFor(file, "/b.png")],
    [
      ["a", "1"],
      ["b", "x"],
    ],
  );
});

test("only the favicons and the Open Graph image are open to other origins", () => {
  const site = built(PRE);
  try {
    // The open list is exactly what the pages declare: the head's icons, the
    // manifest's icons and the og:image.
    const declared = new Set<string>();
    const head = site.page("index.html");
    for (const [, href] of head.matchAll(
      /<link rel="(?:icon|apple-touch-icon)"[^>]*href="(\/[^"]+)"/g,
    ))
      declared.add(href ?? "");
    const manifest: { icons: { src: string }[] } = JSON.parse(site.page("site.webmanifest"));
    for (const icon of manifest.icons) declared.add(`/${icon.src.replace(/^\//, "")}`);
    const og = /<meta property="og:image" content="https?:\/\/[^/"]+(\/[^"]+)">/.exec(head);
    declared.add(og?.[1] ?? "no og:image");
    assert.deepEqual([...declared].sort(), [...OPEN_ASSETS].sort());

    const rules = site.page("_headers");
    const crossOrigin = Object.entries(OPEN_ASSET_HEADERS).map(([n, v]) => [n.toLowerCase(), v]);
    for (const file of site.files) {
      const path = `/${file}`;
      const headers = headersFor(rules, path);
      const open = OPEN_ASSETS.includes(path);
      assert.equal(
        headers.get("cross-origin-resource-policy"),
        open ? "cross-origin" : "same-origin",
        path,
      );
      assert.equal(headers.get("access-control-allow-origin"), open ? "*" : undefined, path);
      assert.equal(headers.get("access-control-allow-credentials"), undefined, path);
      assert.equal(headers.get("cross-origin-opener-policy"), "same-origin", path);
      assert.equal(headers.get("cross-origin-embedder-policy"), "require-corp", path);
      if (open)
        for (const [name, value] of crossOrigin) assert.equal(headers.get(name ?? ""), value);
    }
    // Paths the build does not publish fall back to the closed defaults too.
    assert.equal(
      headersFor(rules, "/no-such-file.png").get("access-control-allow-origin"),
      undefined,
    );
  } finally {
    site.done();
  }
});
