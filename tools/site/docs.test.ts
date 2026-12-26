// Tests for docs.ts, render.ts, diagram.ts, last-updated.ts and the Copy button in
// src/docs.js: URLs, link rewriting, copied commands and every doc in docs/
// rendered the way the Worker renders it. Run with `npm test`.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "vitest";
import { fileURLToPath, URL } from "node:url";
import { runInNewContext } from "node:vm";

import MarkdownIt from "markdown-it";

import {
  docUrl,
  GENERATED_TITLES,
  markdownFiles,
  NAV,
  renderDocs,
  rewriteLink,
  siteMarkdown,
  slugify,
} from "./docs.ts";
import { parseGenerated } from "./generated.ts";
import { highlight } from "./highlight.ts";
import {
  formatDate,
  formatUtcTime,
  hasTime,
  pageDate,
  parseIsoDate,
  parsePageDate,
  utcDate,
} from "./last-updated.ts";
import type { PageDate } from "./last-updated.ts";
import { timeHtml } from "./render.ts";
import {
  crumbsHtml,
  crumbTrail,
  docMarkdownUrl,
  fillShell,
  navAncestors,
  navHtml,
  navParent,
  navPlace,
  navTree,
  normalizePath,
  pagerHtml,
  renderDoc,
  SHELL_MARKERS,
  tocListHtml,
} from "./render.ts";

/** The repository's docs/. */
const DOCS = fileURLToPath(new URL("../../docs/", import.meta.url));

/** GitHub prefix used by the link tests. */
const BLOB = "https://github.com/Bookclerk/bookclerk/blob/main/";

/** Docs that exist in the link tests. */
const KEYS = new Set(["README", "plugins", "media", "adr/control-plane", "server/README"]);

test("doc URLs, in the default version and under a version prefix", () => {
  assert.equal(docUrl("README"), "/docs");
  assert.equal(docUrl("server/README"), "/docs/server");
  assert.equal(docUrl("adr/control-plane"), "/docs/adr/control-plane");
  assert.equal(docUrl("plugins", "/docs/v/main/"), "/docs/v/main/plugins");
  assert.equal(docUrl("README", "/docs/v/main/"), "/docs/v/main");
  // A Markdown copy is index.md under its page's URL; the home's is /docs/index.md.
  assert.equal(docMarkdownUrl("server/README"), "/docs/server/index.md");
  assert.equal(docMarkdownUrl("plugins", "/docs/v/main/"), "/docs/v/main/plugins/index.md");
  assert.equal(docMarkdownUrl("README", "/docs/v/main/"), "/docs/v/main/index.md");
  assert.equal(
    docMarkdownUrl("internals/crates/demo/README"),
    "/docs/internals/crates/demo/index.md",
  );
  assert.equal(docMarkdownUrl("README", "/docs/v/v0.1.0/"), "/docs/v/v0.1.0/index.md");
});

test("every doc has its own slash-free URL", () => {
  // `x.md` and `x/README.md` would both be /docs/x.
  const seen = new Map<string, string>();
  for (const file of markdownFiles(DOCS)) {
    const key = file.slice(0, -".md".length);
    const url = docUrl(key);
    assert.doesNotMatch(url, /.\/$/, url);
    assert.equal(seen.get(url), undefined, `${key} and ${seen.get(url)} share ${url}`);
    seen.set(url, key);
  }
  assert.ok(seen.size > 20);
});

test("normalizePath matches path.posix.normalize", () => {
  assert.equal(normalizePath("docs/adr/../plugins.md"), "docs/plugins.md");
  assert.equal(normalizePath("docs/./a/"), "docs/a/");
  assert.equal(normalizePath("docs/../../x"), "../x");
  assert.equal(normalizePath("docs/.."), ".");
});

test("slugify matches GitHub heading anchors", () => {
  assert.equal(slugify("The guest jail"), "the-guest-jail");
  assert.equal(slugify("`plugin.toml` [[settings]]"), "plugintoml-settings");
  assert.equal(slugify("Step 1: build (Linux)"), "step-1-build-linux");
});

test("links between docs stay on the site", () => {
  assert.equal(rewriteLink("media.md", "plugins", KEYS, BLOB), "/docs/media");
  assert.equal(
    rewriteLink("plugins.md#the-guest-jail", "media", KEYS, BLOB),
    "/docs/plugins#the-guest-jail",
  );
  assert.equal(rewriteLink("../plugins.md", "adr/control-plane", KEYS, BLOB), "/docs/plugins");
  assert.equal(
    rewriteLink("adr/control-plane.md", "README", KEYS, BLOB),
    "/docs/adr/control-plane",
  );
  assert.equal(rewriteLink("server/README.md", "README", KEYS, BLOB), "/docs/server");
  // Repository files the site renders as pages link to those pages.
  assert.equal(rewriteLink("../../SECURITY.md", "server/security", KEYS, BLOB), "/security");
  assert.equal(
    rewriteLink("../../SECURITY.md#scope", "server/security", KEYS, BLOB, docMarkdownUrl),
    "/security.md#scope",
  );
});

test("links to other repository files go to GitHub at the same ref", () => {
  assert.equal(rewriteLink("../AGENTS.md", "README", KEYS, BLOB), `${BLOB}AGENTS.md`);
  assert.equal(
    rewriteLink("../crates/x/src/lib.rs#L10", "plugins", KEYS, BLOB),
    `${BLOB}crates/x/src/lib.rs#L10`,
  );
  assert.equal(
    rewriteLink("../examples/echo/", "plugins", KEYS, BLOB),
    "https://github.com/Bookclerk/bookclerk/tree/main/examples/echo/",
  );
  assert.equal(rewriteLink("missing.md", "plugins", KEYS, BLOB), `${BLOB}docs/missing.md`);
});

test("without a list of docs, any .md inside the docs tree is a doc", () => {
  assert.equal(
    rewriteLink("internals/crates/x/net.md#fn", "README", null, BLOB),
    "/docs/internals/crates/x/net#fn",
  );
  assert.equal(rewriteLink("../AGENTS.md", "README", null, BLOB), `${BLOB}AGENTS.md`);
  assert.equal(rewriteLink("%E0%A4%A.md", "README", null, BLOB), "%E0%A4%A.md");
  assert.equal(
    rewriteLink("media.md", "plugins", null, BLOB, (k) => docUrl(k, "/docs/v/main/")),
    "/docs/v/main/media",
  );
});

test("absolute links and anchors are left alone", () => {
  for (const href of [
    "https://example.com/a.md",
    "mailto:contact@bookclerk.app",
    "#local",
    "//cdn.example/x",
  ]) {
    assert.equal(rewriteLink(href, "plugins", KEYS, BLOB), href);
  }
});

test("every doc renders, and every link between docs resolves", () => {
  const sources = markdownFiles(DOCS);
  assert.ok(sources.length > 30);
  // /docs/v/<ref>/ selects a version, so no doc may live at docs/v.
  assert.deepEqual(
    sources.filter((f) => f === "v.md" || f.startsWith("v/")),
    [],
  );
  const { nav, docs } = renderDocs(DOCS, BLOB, GENERATED_TITLES);
  assert.equal(docs.length, sources.length);
  const ids = new Map(
    docs.map((d) => [
      docUrl(d.key),
      new Set([...d.html.matchAll(/ id="([^"]+)"/g)].map((m) => m[1])),
    ]),
  );
  // Generated pages are not in docs/; links to them are checked by the docs
  // build. Their folders are the ones scripts/docs-markdown.py's REFERENCES
  // name, read from the script so the two cannot drift.
  const script = readFileSync(`${DOCS}../scripts/docs-markdown.py`, "utf8");
  const folders = [...script.matchAll(/Reference\(\s*"([^"]+)"/g)].map((m) =>
    docUrl(`${m[1]}/README`),
  );
  assert.ok(folders.length >= 5, "the generated folders were read");
  const generatedFolders = new Set(folders);
  const broken: string[] = [];
  for (const doc of docs) {
    for (const [, href = ""] of doc.html.matchAll(/href="(\/docs\/[^"]*)"/g)) {
      const [path = "", hash] = href.split("#");
      // A link into a reference folder other than to its landing page.
      if ([...generatedFolders].some((f) => path.startsWith(`${f}/`))) continue;
      // A generated landing page: in the sidebar, not in docs/.
      if (Object.hasOwn(GENERATED_TITLES, path.slice("/docs/".length) + "/README")) continue;
      const anchors = ids.get(path);
      if (anchors === undefined) broken.push(`${doc.key} -> ${href}`);
      else if (hash && !anchors.has(hash)) broken.push(`${doc.key} -> ${href} (no anchor)`);
    }
  }
  assert.deepEqual(broken, []);
  // Every doc is in the sidebar, the index aside, and in the group NAV
  // gives it: "More" only catches a doc someone forgot to list.
  const listed = new Set(nav.flatMap((g) => g.pages.map((p) => p.key)));
  assert.deepEqual(
    docs.map((d) => d.key).filter((k) => k !== "README" && !listed.has(k)),
    [],
  );
  assert.deepEqual(
    nav.filter((g) => g.title === "More").flatMap((g) => g.pages.map((p) => p.key)),
    [],
    "every doc is listed in NAV (tools/site/render.ts)",
  );
  // And NAV names no page that does not exist.
  const keys = new Set([...docs.map((d) => d.key), ...Object.keys(GENERATED_TITLES)]);
  assert.deepEqual(
    NAV.flatMap((g) => g.pages).filter((k) => !keys.has(k)),
    [],
  );
});

test("no doc link has an address as its text", () => {
  // Lighthouse's link-text audit (SEO) refuses these, but the site audit
  // opens only two docs pages; this covers all of them.
  const bare: string[] = [];
  for (const doc of renderDocs(DOCS, BLOB, GENERATED_TITLES).docs) {
    // The address may be marked up, as in `<a><code>https://…</code></a>`.
    const links = /<a [^>]*>(?:<[a-z]+>)*\s*(https?:\/\/[^\s<]+)\s*(?:<\/[a-z]+>)*<\/a>/gi;
    for (const [, text] of doc.html.matchAll(links)) bare.push(`${doc.key}: ${text}`);
  }
  assert.deepEqual(bare, []);
});

test("raw HTML in a doc is shown as text", () => {
  const out = renderDoc("Let **<branch>** join <script>alert(1)</script>", "branches", {
    blobBase: BLOB,
  });
  assert.match(out.html, /&lt;branch&gt;/);
  assert.ok(!out.html.includes("<script"));
});

test("code blocks get syntax colors and a language label when highlight.ts knows the language", () => {
  const out = renderDoc(
    "```toml\n[library]\nauto_acquire = false # off\n```\n\n```text\n<plain>\n```\n",
    "branches",
    { blobBase: BLOB },
  );
  assert.match(
    out.html,
    /<div class="code" data-lang="toml"><pre tabindex="0"><code class="language-toml"><span class="hl-k">\[library\]<\/span>/,
  );
  assert.match(
    out.html,
    /<span class="hl-v">auto_acquire<\/span> = <span class="hl-n">false<\/span> <span class="hl-c"># off<\/span>/,
  );
  assert.match(
    out.html,
    /<div class="code"><pre tabindex="0"><code class="language-text">&lt;plain&gt;/,
  );
});

test("every Mermaid fence in docs/ is drawn as a diagram", () => {
  const { docs } = renderDocs(DOCS, BLOB, GENERATED_TITLES);
  let fences = 0;
  for (const doc of docs) {
    const source = readFileSync(`${DOCS}${doc.key}.md`, "utf8");
    const count = new MarkdownIt()
      .parse(source, {})
      .filter(
        (t) =>
          t.type === "fence" && (t.info.trim().split(/\s+/)[0] ?? "").toLowerCase() === "mermaid",
      ).length;
    fences += count;
    assert.equal(
      (doc.html.match(/<figure class="diagram"[^>]*><svg /g) ?? []).length,
      count,
      doc.key,
    );
    assert.ok(
      !doc.html.includes("language-mermaid"),
      `${doc.key} has a Mermaid fence the site could not draw`,
    );
  }
  assert.ok(fences >= 7);
});

test("diagrams keep their ids apart and leave the source's styling out", () => {
  const source =
    "```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nstateDiagram-v2\n  [*] --> A\n```\n";
  const out = renderDoc(source, "branches", { blobBase: BLOB });
  const ids = [...out.html.matchAll(/ id="(Diagram[^"]+)"/g)].map((m) => m[1]);
  assert.ok(ids.length >= 2);
  assert.equal(new Set(ids).size, ids.length);
  for (const [, ref = ""] of out.html.matchAll(/url\(#([^)]+)\)/g))
    assert.ok(ids.includes(ref), ref);
  assert.match(
    out.html,
    /<figure class="diagram" tabindex="0" role="group" aria-label="Flowchart" style="--w: [0-9]+px"><svg /,
  );
  assert.match(out.html, /aria-label="State diagram"/);
  const svgs = out.html.slice(out.html.indexOf("<svg")).replace(/<\/?figure[^>]*>/g, "");
  assert.ok(!/<style|@import|googleapis| style="| class="(?!mono")| data-/.test(svgs));
});

test("charts draw with their chart classes and no stylesheet or literal colors", () => {
  const source =
    '```mermaid\nxychart-beta horizontal\n  title "Peak RAM (MB)"\n  x-axis [a, b]\n  y-axis "MB" 0 --> 800\n  bar [471, 155]\n```\n';
  const out = renderDoc(source, "branches", { blobBase: BLOB });
  assert.match(out.html, /<figure class="diagram" tabindex="0" role="group" aria-label="Chart"/);
  const svg = out.html.slice(out.html.indexOf("<svg"));
  assert.equal((svg.match(/ class="xychart-bar xychart-color-0"/g) ?? []).length, 2);
  assert.match(svg, / class="xychart-title"/);
  assert.ok(!/<style|@import| style="| data-|#[0-9a-fA-F]{3,6}\b/.test(svg));
});

test("a page draws at most twelve diagrams, and fences it cannot draw spend none of its budget", () => {
  const small = (n: number): string => `\`\`\`mermaid\nflowchart LR\n  A${n} --> B\n\`\`\`\n\n`;
  const many = renderDoc(Array.from({ length: 14 }, (_, n) => small(n)).join(""), "branches", {
    blobBase: BLOB,
  });
  assert.equal((many.html.match(/<figure class="diagram"/g) ?? []).length, 12);
  const long = `\`\`\`mermaid\nflowchart LR\n${"  A --> B\n".repeat(500)}\`\`\`\n\n`;
  const after = renderDoc(long.repeat(5) + small(1), "branches", { blobBase: BLOB });
  assert.equal((after.html.match(/<figure class="diagram"/g) ?? []).length, 1);
});

test("a page draws diagrams only up to its budget, then shows code", () => {
  const fence = `\`\`\`mermaid\nflowchart LR\n${"  A --> B\n".repeat(300)}\`\`\`\n\n`;
  const out = renderDoc(fence.repeat(6), "branches", { blobBase: BLOB });
  assert.equal((out.html.match(/<figure class="diagram"/g) ?? []).length, 5);
  assert.equal((out.html.match(/<code class="language-mermaid">/g) ?? []).length, 1);
});

test("a Mermaid fence the site cannot draw stays a code block", () => {
  const colored = [
    "style A fill:#f00",
    "classDef hot fill:#f00\n  class A hot",
    "linkStyle 0 stroke:#f00",
  ].map((line) => `flowchart LR\n  A --> B\n  ${line}`);
  for (const body of [
    'pie title Formats\n  "m4b" : 70',
    "flowchart LR\n  A --> B\n  style A fill:url(https://example.com/x)",
    `flowchart LR\n${"  A --> B\n".repeat(500)}`,
    ...colored,
  ]) {
    const out = renderDoc(`\`\`\`mermaid\n${body}\n\`\`\`\n`, "branches", { blobBase: BLOB });
    assert.ok(!out.html.includes("<svg"), body.slice(0, 40));
    assert.match(out.html, /<code class="language-mermaid">/);
  }
});

test("highlight colors each language's own names and leaves the rest plain", () => {
  assert.equal(
    highlight("[a] # see [b]", "toml"),
    '<span class="hl-k">[a]</span> <span class="hl-c"># see [b]</span>',
  );
  assert.equal(highlight("[[settings]]", "toml"), '<span class="hl-k">[[settings]]</span>');
  assert.equal(
    highlight("k = 'C:\\' # path", "toml"),
    '<span class="hl-v">k</span> = <span class="hl-s">&#39;C:\\&#39;</span> <span class="hl-c"># path</span>',
  );
  assert.equal(
    highlight("for x in a; do echo ${HOME}; done", "bash"),
    '<span class="hl-k">for</span> x <span class="hl-k">in</span> a; <span class="hl-k">do</span> <span class="hl-f">echo</span> <span class="hl-v">${HOME}</span>; <span class="hl-k">done</span>',
  );
  assert.equal(
    highlight("$ cargo dev --optional", "console"),
    '$ <span class="hl-f">cargo</span> dev <span class="hl-v">--optional</span>',
  );
  // In a terminal session only prompt lines and their continuations are highlighted; output stays plain.
  assert.equal(
    highlight("$ cargo build \\\n  --release | tee log\n   Compiling foo v1\nok | done", "console"),
    '$ <span class="hl-f">cargo</span> build \\\n  <span class="hl-v">--release</span> | <span class="hl-f">tee</span> log\n   Compiling foo v1\nok | done',
  );
  // `\\` at the end of a line is a literal backslash, so the next line is output.
  assert.equal(
    highlight("$ printf '%s\\n' \\\\\ncargo --release", "console"),
    '$ <span class="hl-f">printf</span> <span class="hl-s">&#39;%s\\n&#39;</span> <span class="hl-n">\\\\</span>\ncargo --release',
  );
  // A `\` inside a comment does not continue the command either.
  assert.equal(
    highlight("$ make # build \\\n  echo hi", "console"),
    '$ <span class="hl-f">make</span> <span class="hl-c"># build \\</span>\n  echo hi',
  );
  assert.equal(
    highlight("Invoke-RestMethod -Uri 'http://x' `\n    -Method Post", "powershell"),
    '<span class="hl-f">Invoke-RestMethod</span> -Uri <span class="hl-s">&#39;http://x&#39;</span> `\n    -Method Post',
  );
  assert.equal(
    highlight("Compiling foo\ncargo dev", "bash"),
    '<span class="hl-f">Compiling</span> foo\n<span class="hl-f">cargo</span> dev',
  );
  assert.equal(
    highlight("- name: x\n  key: value", "yaml"),
    '- <span class="hl-v">name</span>: x\n  <span class="hl-v">key</span>: value',
  );
  assert.equal(
    highlight('{"a": "b", "n": 1}', "json"),
    '{<span class="hl-v">&quot;a&quot;</span>: <span class="hl-s">&quot;b&quot;</span>, <span class="hl-v">&quot;n&quot;</span>: <span class="hl-n">1</span>}',
  );
  assert.equal(highlight("x", "text"), null);
});

test("a doc's section headings are collected for the On this page list", () => {
  const out = renderDoc(
    "# Title\n\n## First `step`\n\n### Detail\n\n#### Deeper\n\n## First step\n",
    "branches",
    { blobBase: BLOB },
  );
  assert.deepEqual(out.headings, [
    { level: 2, id: "first-step", text: "First step" },
    { level: 3, id: "detail", text: "Detail" },
    { level: 2, id: "first-step-1", text: "First step" },
  ]);
  assert.equal(
    tocListHtml(out.headings),
    '<ul><li class="depth-0"><a href="#first-step">First step</a></li><li class="sub depth-1"><a href="#detail">Detail</a></li><li class="depth-0"><a href="#first-step-1">First step</a></li></ul>',
  );
  assert.equal(tocListHtml([]), "");
});

test("the sidebar opens only the current group and places a doc for its breadcrumb and neighbours", () => {
  const nav = [
    {
      title: "Use",
      pages: [
        { key: "guide/a", title: "A" },
        { key: "guide/b", title: "B <b>" },
      ],
    },
    { title: "Run", pages: [{ key: "server/c", title: "C" }] },
  ];
  const html = navHtml(nav, "guide/b", "/docs/");
  assert.match(html, /<details class="nav-group" open><summary>Use<\/summary>/);
  assert.match(html, /<details class="nav-group"><summary>Run<\/summary>/);
  assert.match(html, /<a href="\/docs\/guide\/b" aria-current="page">B &lt;b&gt;<\/a>/);
  assert.deepEqual(navPlace(nav, "guide/b"), {
    group: "Use",
    groupFirst: "guide/a",
    previous: { key: "guide/a", title: "A" },
    next: { key: "server/c", title: "C" },
  });
  assert.deepEqual(navPlace(nav, "guide/a").previous, null);
  assert.deepEqual(navPlace(nav, "README"), {
    group: null,
    groupFirst: null,
    previous: null,
    next: null,
  });
  assert.equal(pagerHtml(navPlace(nav, "README"), "/docs/"), "");
  assert.match(
    pagerHtml(navPlace(nav, "server/c"), "/docs/"),
    /<a class="pager-prev" rel="prev" href="\/docs\/guide\/b"><span>Previous<\/span>B &lt;b&gt;<\/a>/,
  );
  assert.equal(
    crumbsHtml(crumbTrail(nav, "guide/b", "B & C"), "/docs/"),
    '<nav class="crumbs" aria-label="Breadcrumb"><ol><li><a href="/docs">Docs</a></li><li><a href="/docs/guide/a">Use</a></li>' +
      '<li><a href="/docs/guide/b" aria-current="page">B &amp; C</a></li></ol></nav>',
  );
});

test("the sidebar nests a group's pages by folder and the breadcrumb follows the folders", () => {
  const nav = [
    {
      title: "Build plugins",
      pages: [
        { key: "plugins/README", title: "Dynamic plugins" },
        { key: "plugins/manifest", title: "Manifest" },
        { key: "plugins/sql-contract/README", title: "SQL contract" },
        { key: "plugins/sql-contract/v1", title: "SQL contract v1" },
        { key: "plugins/sdk/README", title: "Plugin SDKs" },
        { key: "plugins/sdk/python/README", title: "Python plugin SDK" },
        { key: "plugins/sdk/rust/README", title: "Rust plugin SDK" },
        { key: "plugins/registry", title: "Registry" },
      ],
    },
  ];
  // The shelf's README heads the group; the SDK guides sit under "Plugin SDKs".
  assert.deepEqual(navTree(nav[0]?.pages ?? []), [
    { key: "plugins/README", title: "Dynamic plugins", children: [] },
    { key: "plugins/manifest", title: "Manifest", children: [] },
    {
      key: "plugins/sql-contract/README",
      title: "SQL contract",
      children: [{ key: "plugins/sql-contract/v1", title: "SQL contract v1", children: [] }],
    },
    {
      key: "plugins/sdk/README",
      title: "Plugin SDKs",
      children: [
        { key: "plugins/sdk/python/README", title: "Python plugin SDK", children: [] },
        { key: "plugins/sdk/rust/README", title: "Rust plugin SDK", children: [] },
      ],
    },
    { key: "plugins/registry", title: "Registry", children: [] },
  ]);
  const html = navHtml(nav, "plugins/sdk/rust/README", "/docs/");
  assert.ok(
    html.includes(
      '<li><a href="/docs/plugins/sdk">Plugin SDKs</a><ul class="nav-sub"><li><a href="/docs/plugins/sdk/python">Python plugin SDK</a></li>' +
        '<li><a href="/docs/plugins/sdk/rust" aria-current="page">Rust plugin SDK</a></li></ul></li><li><a href="/docs/plugins/registry">Registry</a></li>',
    ),
  );
  // Previous and next still read the group as one list.
  assert.deepEqual(navPlace(nav, "plugins/sdk/README").next, {
    key: "plugins/sdk/python/README",
    title: "Python plugin SDK",
  });
  // The breadcrumb names every folder above the page, the shelf's README aside.
  assert.deepEqual(navAncestors(nav, "plugins/sdk/rust/README", null), [
    { key: "plugins/sdk/README", title: "Plugin SDKs" },
  ]);
  assert.deepEqual(navAncestors(nav, "plugins/manifest", null), []);
  // The "More" group of unlisted docs has no shelf page: its first page nests too.
  const more = [
    {
      title: "More",
      pages: [
        { key: "foo/README", title: "Foo" },
        { key: "foo/bar", title: "Bar" },
        { key: "baz", title: "Baz" },
      ],
    },
  ];
  assert.deepEqual(navTree(more[0]?.pages ?? []), [
    { key: "foo/README", title: "Foo", children: [{ key: "foo/bar", title: "Bar", children: [] }] },
    { key: "baz", title: "Baz", children: [] },
  ]);
  assert.deepEqual(navAncestors(more, "foo/bar", null), [{ key: "foo/README", title: "Foo" }]);
  assert.deepEqual(navAncestors(nav, "plugins/README", null), []);
  assert.equal(
    crumbsHtml(crumbTrail(nav, "plugins/sql-contract/v1", "SQL contract v1"), "/docs/"),
    '<nav class="crumbs" aria-label="Breadcrumb"><ol><li><a href="/docs">Docs</a></li><li><a href="/docs/plugins">Build plugins</a></li>' +
      '<li><a href="/docs/plugins/sql-contract">SQL contract</a></li><li><a href="/docs/plugins/sql-contract/v1" aria-current="page">SQL contract v1</a></li></ol></nav>',
  );
  // A generated module runs through its guide and the pages above the guide.
  const manifest = parseGenerated(
    JSON.stringify({
      version: 1,
      references: [
        {
          folder: "plugins/sdk/rust",
          kind: "rust-sdk",
          title: "Rust plugin SDK",
          source: "crates/bookclerk-plugin-sdk",
          landing: true,
          pages: [
            "plugins/sdk/rust/http",
            "plugins/sdk/rust/net/README",
            "plugins/sdk/rust/net/tls",
          ],
        },
      ],
    }),
  );
  assert.deepEqual(navAncestors(nav, "plugins/sdk/rust/net/tls", manifest), [
    { key: "plugins/sdk/README", title: "Plugin SDKs" },
    { key: "plugins/sdk/rust/README", title: "Rust plugin SDK" },
    { key: "plugins/sdk/rust/net/README", title: "net" },
  ]);
  assert.deepEqual(navParent(nav, "plugins/sdk/rust/http", manifest), {
    key: "plugins/sdk/rust/README",
    title: "Rust plugin SDK",
  });
});

test("code blocks and tables can be scrolled from the keyboard", () => {
  const out = renderDoc(
    "```sh\ncargo build\n```\n\n    indented\n\n| a | b |\n| - | - |\n| 1 | 2 |\n",
    "branches",
    { blobBase: BLOB },
  );
  assert.equal(out.html.match(/<pre tabindex="0">/g)?.length, 2);
  assert.ok(!out.html.includes("<pre>"));
  assert.ok(out.html.includes('<div class="table-scroll" tabindex="0"><table>'));
});

test("fillShell escapes values, fills markers once and refuses gaps", () => {
  const shell = `<title>%%pageTitle%%</title>${SHELL_MARKERS.map((m) => `<!--${m}-->`).join("")}`;
  const markers = { "doc-body": "<p>%%pageTitle%% <!--doc-footer--></p>" };
  const out = fillShell(shell, { pageTitle: "<a> & b" }, markers);
  // Text inside a marker's HTML is never read as a hole or a marker.
  assert.equal(out, "<title>&lt;a&gt; &amp; b</title><p>%%pageTitle%% <!--doc-footer--></p>");
  assert.throws(() => fillShell("%%nope%%<!--jsonld-->", {}, {}), /nope/);
  assert.throws(() => fillShell("%%pageTitle%%", { pageTitle: "x" }, {}), /<!--jsonld-->/);
});

test("Markdown copies rewrite whole link targets outside code", () => {
  const md = [
    'See [media](media.md#codecs "Media") and [dir](../examples/echo/) and [file](../examples/echo/plugin.toml).',
    "Inline `[x](media.md)` stays.",
    "```md",
    "[y](media.md)",
    "```",
    "[ref]: plugins.md",
  ].join("\n");
  const out = siteMarkdown(md, "plugins", KEYS, BLOB).split("\n");
  assert.equal(
    out[0],
    'See [media](/docs/media/index.md#codecs "Media") and [dir](https://github.com/Bookclerk/bookclerk/tree/main/examples/echo/) and [file](https://github.com/Bookclerk/bookclerk/blob/main/examples/echo/plugin.toml).',
  );
  assert.equal(out[1], "Inline `[x](media.md)` stays.");
  assert.equal(out[3], "[y](media.md)");
  assert.equal(out[5], "[ref]: /docs/plugins/index.md");
});

test("page dates are real calendar dates, shown as month, day and year", () => {
  for (const ok of ["2026-10-26", "2024-02-29", "2000-02-29", "0001-01-01", "9999-12-31"])
    assert.equal(parseIsoDate(ok), ok, ok);
  for (const bad of [
    "2026-02-29",
    "1900-02-29",
    "2026-13-01",
    "2026-00-10",
    "2026-04-31",
    "2026-10-00",
    "0000-01-01",
    "2026-1-01",
    "26-10-26",
    " 2026-10-26",
    "2026-10-26T00:00Z",
    "２０２６-10-26",
    "",
  ]) {
    assert.equal(parseIsoDate(bad), null, bad);
  }
  assert.equal(formatDate("2026-10-26" as PageDate), "Oct 26, 2026");
  assert.equal(formatDate("2026-01-05" as PageDate), "Jan 5, 2026");
  assert.equal(formatDate("0099-12-31" as PageDate), "Dec 31, 0099");
});

test("page dates may carry a UTC time to the second, shown in UTC until site.js runs", () => {
  for (const ok of [
    "2026-10-26",
    "2026-10-26T00:00:00Z",
    "2026-10-26T23:59:59Z",
    "2024-02-29T12:30:45Z",
  ])
    assert.equal(parsePageDate(ok), ok, ok);
  for (const bad of [
    "2026-02-29T12:00:00Z",
    "2026-10-26T24:00:00Z",
    "2026-10-26T12:60:00Z",
    "2026-10-26T12:00:60Z",
    "2026-10-26T12:00Z",
    "2026-10-26T12:00:00",
    "2026-10-26T12:00:00z",
    "2026-10-26t12:00:00Z",
    "2026-10-26 12:00:00Z",
    "2026-10-26T12:00:00.000Z",
    "2026-10-26T12:00:00+00:00",
    "2026-10-26T1:00:00Z",
    "2026-10-26T",
    "2026-10-26Z",
    "",
  ])
    assert.equal(parsePageDate(bad), null, bad);
  const instant = "2026-10-26T23:30:05Z" as PageDate;
  const day = "2026-10-26" as PageDate;
  assert.equal(hasTime(instant), true);
  assert.equal(hasTime(day), false);
  assert.equal(utcDate(instant), "2026-10-26");
  assert.equal(utcDate(day), "2026-10-26");
  assert.equal(formatDate(instant), "Oct 26, 2026");
  assert.equal(formatUtcTime(instant), "Oct 26, 2026, 23:30 UTC");
  assert.equal(formatUtcTime(day), null);
  assert.equal(
    timeHtml(instant),
    '<time datetime="2026-10-26T23:30:05Z" data-local-date title="Oct 26, 2026, 23:30 UTC">Oct 26, 2026</time>',
  );
  assert.equal(timeHtml(day), '<time datetime="2026-10-26">Oct 26, 2026</time>');
});

test("pageDate reads one page's date and ignores anything malformed", () => {
  const file = JSON.stringify({
    version: 1,
    pages: { README: "2026-10-26", "guide/x": "2026-02-30", "guide/y": 20261026 },
  });
  assert.equal(pageDate(file, "README"), "2026-10-26");
  for (const key of ["guide/x", "guide/y", "missing", "__proto__", "constructor", "toString"])
    assert.equal(pageDate(file, key), null, key);
  for (const bad of [
    "",
    "{",
    "null",
    "[]",
    '"x"',
    '{"version":2,"pages":{"README":"2026-10-26"}}',
    '{"version":"1","pages":{"README":"2026-10-26"}}',
    '{"version":1,"pages":[]}',
    '{"version":1}',
  ]) {
    assert.equal(pageDate(bad, "README"), null, bad);
  }
  assert.equal(
    pageDate('{"version":1,"pages":{"__proto__":"2026-10-26"}}', "__proto__"),
    "2026-10-26",
  );
});

/**
 * Runs src/docs.js against a stub page holding one code block, clicks its
 * Copy button and reports what reached the clipboard.
 *
 * @param text - The code block's text, as the browser reports it.
 * @returns The copied text.
 */
async function copied(text: string): Promise<string> {
  let clipboard = "";
  let click: (() => void) | null = null;
  const button = {
    setAttribute: () => {},
    addEventListener: (_: string, f: () => void) => (click = f),
  };
  const block = { querySelector: () => ({ innerText: text }), append: () => {} };
  const context = {
    navigator: {
      clipboard: { writeText: (value: string) => ((clipboard = value), Promise.resolve()) },
    },
    document: {
      querySelectorAll: (selector: string) => (selector === ".doc .code" ? [block] : []),
      querySelector: () => null,
      createElement: () => button,
      addEventListener: () => {},
    },
    window: { addEventListener: () => {}, clearTimeout: () => {}, setTimeout: () => 0 },
  };
  runInNewContext(
    readFileSync(fileURLToPath(new URL("src/docs.js", import.meta.url)), "utf8"),
    context,
  );
  assert.ok(click !== null, "no Copy button");
  (click as () => void)();
  await Promise.resolve();
  return clipboard;
}

test("Copy takes a session's commands and the lines that continue them", async () => {
  assert.equal(await copied("cargo dev\nls\n"), "cargo dev\nls");
  assert.equal(
    await copied("$ cargo build \\\n  --release\n   Compiling foo\n$ ls"),
    "cargo build \\\n  --release\nls",
  );
  // `\\` at the end is a literal backslash: the next line is output.
  assert.equal(await copied("$ printf '%s\\n' \\\\\ncargo --release"), "printf '%s\\n' \\\\");
  // A `\` in a comment does not continue, also after `;`; a quoted `#` is not a comment.
  assert.equal(await copied("$ make # build \\\n  echo hi"), "make # build \\");
  assert.equal(await copied("$ echo ok;# note \\\noutput"), "echo ok;# note \\");
  assert.equal(await copied('$ echo "a # b" \\\n  more\nout'), 'echo "a # b" \\\n  more');
  assert.equal(await copied("$ echo 'a \\' x\nout"), "echo 'a \\' x");
});

/** The surface of a page element that src/docs.js touches on a tab card. */
interface StubElement {
  dataset: Record<string, string>;
  hidden: boolean;
  tabIndex: number;
  id: string;
  className: string;
  textContent: string;
  type: string;
  listeners: Record<string, (event: unknown) => void>;
  setAttribute: () => void;
  addEventListener: (name: string, f: (event: unknown) => void) => void;
  append: () => void;
  before: () => void;
  focus: () => void;
  querySelector: () => null;
  querySelectorAll: (selector: string) => StubElement[];
  classList: { add: () => void };
}

/**
 * A stub element whose event listeners can be fired by name.
 *
 * @param dataset - The element's `data-*` values.
 * @returns The element.
 */
function stubElement(dataset: Record<string, string> = {}): StubElement {
  const listeners: Record<string, (event: unknown) => void> = {};
  return {
    dataset,
    hidden: false,
    tabIndex: 0,
    id: "",
    className: "",
    textContent: "",
    type: "",
    listeners,
    setAttribute: () => {},
    addEventListener: (name, f) => {
      listeners[name] = f;
    },
    append: () => {},
    before: () => {},
    focus: () => {},
    querySelector: () => null,
    querySelectorAll: () => [],
    classList: { add: () => {} },
  };
}

/** The browser storage src/docs.js keeps a display preference in. */
interface StubStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
}

/**
 * Runs src/docs.js against a stub page holding one request card with a
 * `shell` and a `python` sample, and hands back the page's controls.
 *
 * @param localStorage - The page's storage; a getter that throws stands for
 *   storage the browser refuses.
 * @returns `shown`, which panel is visible; `click`, picks a sample's tab;
 *   `pageshow`, fires the event with the given `persisted` flag.
 */
function requestPage(localStorage: StubStorage): {
  shown: () => string;
  click: (index: number) => void;
  pageshow: (persisted: boolean) => void;
} {
  const panels = [stubElement({ lang: "shell" }), stubElement({ lang: "python" })];
  const card = stubElement();
  card.querySelectorAll = (selector) => (selector === ":scope > .api-request" ? panels : []);
  const buttons: StubElement[] = [];
  let pageshow: ((event: unknown) => void) | null = null;
  const context = {
    navigator: { clipboard: { writeText: () => Promise.resolve() } },
    localStorage,
    document: {
      querySelectorAll: (selector: string) => (selector === ".api-requests" ? [card] : []),
      querySelector: () => null,
      createElement: (tag: string) => {
        const element = stubElement();
        if (tag === "button") buttons.push(element);
        return element;
      },
      addEventListener: () => {},
    },
    window: {
      addEventListener: (name: string, f: (event: unknown) => void) => {
        if (name === "pageshow") pageshow = f;
      },
      clearTimeout: () => {},
      setTimeout: () => 0,
    },
  };
  runInNewContext(
    readFileSync(fileURLToPath(new URL("src/docs.js", import.meta.url)), "utf8"),
    context,
  );
  assert.ok(pageshow !== null, "no pageshow listener");
  return {
    shown: () =>
      panels
        .filter((panel) => !panel.hidden)
        .map((panel) => panel.dataset.lang)
        .join(),
    click: (index) => {
      const click = buttons[index]?.listeners.click;
      assert.ok(click, `no tab ${index}`);
      click({});
    },
    pageshow: (persisted) => (pageshow as (event: unknown) => void)({ persisted }),
  };
}

test("a page back from the cache keeps its request language unless another is kept", () => {
  // Storage off: the choice lasts for the page, and a return from the
  // back/forward cache leaves it alone instead of resetting the first sample.
  const refused = (): never => {
    throw new Error("storage off");
  };
  const off = requestPage({ getItem: refused, setItem: refused });
  assert.equal(off.shown(), "shell");
  off.click(1);
  assert.equal(off.shown(), "python");
  off.pageshow(true);
  assert.equal(off.shown(), "python");

  // Storage on: the choice is kept, a choice kept since (on another page)
  // shows on the return, and a plain load event changes nothing.
  const store = new Map<string, string>();
  const on = requestPage({
    getItem: (key) => store.get(key) ?? null,
    setItem: (key, value) => void store.set(key, value),
  });
  on.click(1);
  assert.equal(store.get("docs.request-language"), "python");
  store.set("docs.request-language", "shell");
  on.pageshow(false);
  assert.equal(on.shown(), "python");
  on.pageshow(true);
  assert.equal(on.shown(), "shell");

  // A page opened with a choice kept starts on it.
  assert.equal(requestPage({ getItem: () => "python", setItem: () => {} }).shown(), "python");
});

test("GitHub alert blockquotes render as callouts, other blockquotes stay quotes", () => {
  const html = (source: string): string => renderDoc(source, "branches", { blobBase: BLOB }).html;
  assert.equal(
    html("> [!WARNING]\n> Leave **Auto acquire** off.\n"),
    '<div class="callout callout-warning" role="note"><p class="callout-title">Warning</p>\n<p>Leave <strong>Auto acquire</strong> off.</p>\n</div>\n',
  );
  // The kind is read without regard to case, and a marker alone still renders.
  assert.match(
    html("> [!tip]\n"),
    /^<div class="callout callout-tip" role="note"><p class="callout-title">Tip<\/p>\n<\/div>\n$/,
  );
  // A second paragraph and a nested quote stay inside the callout.
  const nested = html("> [!NOTE]\n> One.\n>\n> > Quoted.\n\nAfter.\n");
  assert.match(
    nested,
    /^<div class="callout callout-note"[^>]*><p class="callout-title">Note<\/p>\n<p>One.<\/p>\n<blockquote>\n<p>Quoted.<\/p>\n<\/blockquote>\n<\/div>\n<p>After.<\/p>\n$/,
  );
  // Not a marker: an unknown kind, text after the marker, or no marker at all.
  for (const source of ["> [!DANGER]\n> x\n", "> [!NOTE] inline\n", "> plain\n"]) {
    assert.match(html(source), /^<blockquote>/, source);
  }
});
