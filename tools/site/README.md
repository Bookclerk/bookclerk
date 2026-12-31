# bookclerk.app website

The public website: a landing page for people who want to use Bookclerk, a
download page, and the documentation, generated references included, under
`/docs/`. It is plain HTML and CSS, with small shared layout enhancements
(`src/site.js`), plus homepage (`src/catalog.js`) and docs (`src/docs.js`)
enhancements, served by a Cloudflare Worker named **`bookclerk-site`** on
the domain in the `DOMAIN`
organization variable. `build.ts` writes the static pages; the Worker
(`entry.ts` → `worker.ts`) renders each docs page at request time from the
docs repository [`Bookclerk/bookclerk-docs`](../../docs/contributing/automation.md#docs-publishing),
and picks between a page's HTML and its Markdown version.

Deployed by GitHub Actions:
[`.github/workflows/site-deploy.yml`](../../.github/workflows/site-deploy.yml),
on changes to this directory, `docs/` or `assets/brand/` on `main`, on every published
release, and by hand. The deploy token is scoped to the Worker by name, so keep
`name` in `wrangler.toml` as it is. `wrangler.toml` also sets
`upload_source_maps = false`, so source maps never reach Cloudflare
(`worker.test.ts` keeps it), and leaves the bundle unminified: minifying saved
about 200 KB gzipped but made the Worker's startup about four times slower.

## Release state

Until the repository has a published release, every page carries a
pre-release notice and the download page says there is no release yet. Once a
release exists, the workflow passes its tag to the build: the notices go, the
download page links to that release, and `/docs/` shows that release's docs
instead of `main`'s.

| Variable             | Meaning                                                                                                                                                                                                                                            |
| -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `SITE_RELEASE_TAG`   | newest release tag (`v1.2.3`); empty means no release                                                                                                                                                                                              |
| `SITE_RELEASE_DATE`  | that release's date, `YYYY-MM-DD`                                                                                                                                                                                                                  |
| `SITE_DOCS_VERSIONS` | the release tags whose docs bookclerk-docs has tagged, whitespace-separated, newest first, for the docs version picker; needs `SITE_RELEASE_TAG`                                                                                                   |
| `SITE_DOCS_COMMITS` | the bookclerk-docs commit of `main` and of each tag in `SITE_DOCS_VERSIONS`, as whitespace-separated `<ref>=<40 hex digits>` pairs; the Worker reads and caches each version by its commit (see [Caching](#caching)). A version left out is read by its ref and cached briefly |
| `SITE_COMMIT`        | commit the site is built from                                                                                                                                                                                                                      |
| `SITE_BUILT_ON`      | build date, `YYYY-MM-DD` (default: today)                                                                                                                                                                                                          |
| `SITE_ORIGIN`        | `https://<host>` the site is served from, for canonical and preview URLs (default `https://bookclerk.app`)                                                                                                                                         |
| `SITE_INDEXNOW_KEY`  | the site's IndexNow key, written to `/<key>.txt`; empty means no key file. The workflow passes the `INDEXNOW_KEY` variable (see [IndexNow](../../docs/contributing/automation.md#indexnow))                                                        |
| `SITE_DEMO_URL`      | `https://<host>` of the hosted demo ([`tools/demo`](../demo/README.md)); empty means no demo, and the pages leave out every demo link. The workflow uses `https://demo.<DOMAIN>`, else the `DEMO_URL` variable, and none when `DEMO_URL` is `none` |

## Local preview

```bash
npm ci
npm run typecheck && npm test
SITE_COMMIT=$(git rev-parse HEAD) npm run build      # writes dist/ and generated/
npx wrangler dev                                       # docs pages need network access to GitHub
```

## Audit

CI runs Lighthouse and axe-core on every pull request that changes the site
(`audit/`, see `docs/contributing/automation.md#website-checks`). It serves `dist/` through the
Worker with docs read from this checkout's `docs/`, so it needs no network:

```bash
SITE_COMMIT=$(git rev-parse HEAD) npm run build
cd audit && npm ci && node audit.ts      # --chrome <path> or CHROME_PATH picks the browser
```

`audit/serve.ts` is the local server the audit uses, and the web UI's visual
checks screenshot the pages and building blocks in `audit/pages.ts` through
it (`docs/contributing/ui/visual-testing.md`). Run it alone with
`node audit/serve.ts --port 6107`.

## Layout

- `src/*.html` – pages. `{{name}}` inserts an escaped value, `{{> name}}` a
  partial from `src/partials/`, and `{{#prerelease}}…{{/prerelease}}` /
  `{{#released}}…{{/released}}` keep content for one release state.
  `{{#demo}}` keeps content when the deployment has a demo; sections do not
  nest, so `{{#demolead}}` (demo, no release), `{{#demofollow}}` (demo and a
  release) and `{{#previewlead}}` (no demo, no release) cover the
  combinations, and `{{^flag}}` inverts any of them.
- `src/site.css` – styles; colors and fonts follow `ui/src/index.css` and
  `assets/brand/README.md`, with a dark scheme from `prefers-color-scheme`.
- `src/site.js` – measures the sticky header so marketing section links
  land below it, including when navigation wraps. It also measures the
  complete pre-release notice and collapses
  it to its badge and detail link whenever it needs more than two lines.
  An inert, hidden measurement copy lets it expand again when resizing
  or a font change makes room. Without the script, mobile CSS provides
  the compact notice. Headers remain sticky without the script.
  At 720px and below, marketing navigation puts Download beside the brand
  and the other links on one line below; GitHub remains visible above 480px.
  It also shows each page date (`<time data-local-date>`) in the reader's
  own time zone and the page's language, through `Intl.DateTimeFormat`;
  nothing is stored or sent, and without the script the date is UTC.
- `src/catalog-records.json` – the complete, expandable catalog of English
  unabridged audiobook editions. It is bundled into the build and the Worker
  but never published: the Worker samples four records per homepage request
  (`withCatalogSample` in `worker.ts`) and writes their sheets into the page,
  so visitors make no extra request and never receive the source links.
  The JSON groups narrative series under `series`, with shared `name` and
  optional `universe` fields and ordered `books` carrying `seriesNumber`.
  Independent novels live under `standalones`. Sampling chooses four distinct
  groups with equal probability, then one uniformly selected book per group.
  A shared universe, such as the Cosmere, is one sampling group across all
  its subseries and standalone novels. Unconnected standalones each get their
  own group. A longer series therefore never receives extra selection weight.
  The page arrives already sampled, so the script never chooses records and
  scripts are not needed to see them. The build-time stack, served only if
  the Worker is bypassed, also uses four different groups. New entries need only
  a JSON edit: title, stable unique catalog number, author, all narrator credits,
  runtime in minutes, series position where applicable, an illustrative shelf
  path, the exact edition's source URL and verification date. `bought`
  lists the stores a card names (`Libro.fm` or `Chirp`). Name a
  store only after checking that it sells the same edition (same narrators,
  purchasable in the US), and record that product page under `listings`.
  With no store recorded, `bought` is empty and the card has no "Bought"
  row. Tests refuse a named store without its
  listing. GraphicAudio sells its own dramatizations, which are different
  editions, so no card names it for these books. The listings and source
  URLs are evidence for maintainers only and never reach the page.
  The initial pool includes the requested main novels, including novel-length
  prequels, but excludes novellas, collections, graphic novels and unreleased
  titles. Foundation positions follow publication order; New Spring is
  The Wheel of Time #0. Large casts display their lead plus the additional
  narrator count, with full credits in the field's tooltip.
  `catalog.ts` renders every sheet at build time, all with the same paper
  and ruling. The homepage's `src/catalog.js` drops the stack into place
  once the complete rotated stack fits below the sticky header; motion-enabled
  cards stay hidden until then. The drop and first stamp are the entire
  automatic sequence. Ordinary page scrolling is never captured or moved.
  Once the drop finishes, a wheel gesture over an actual sheet optionally
  shuffles the front record behind the stack and stamps the next one. The
  wheel only does this after a mouse or pen has rested on the stack for
  450 ms; wheel events that arrive sooner restart the delay and scroll the
  page, so scrolling past the stack is never interrupted.
  Each distinct wheel gesture gets one turn; residual momentum cannot
  start another. The interaction cycles through the four selected records.
  The front sheet is also draggable with a mouse, touch or pen. A deliberate
  sideways touch starts the drag, then release sends that sheet to the
  back. Taps, vertical swipes and pinch-to-zoom retain native behavior.
  Pointer cancellation, lost capture, keys, resize and navigation release
  a dragged card. A bounded timer settles each shuffle if its CSS completion
  event is missed. Reduced motion disables the optional interactions; turning it off again restores them without replaying the drop.
  Cards keep a fixed 446:380 proportion and scale uniformly, including
  their contents. Stacked hero layouts fit their artwork area to the
  scaled stack and center static short-screen views. Drop and wheel-lift
  distances stay within the visible viewport; a deliberate drag can pull
  a sheet slightly past a horizontal edge before it tucks behind the stack.
  Unsupported animation, reduced motion and views too short for the complete
  motion retain static artwork. The script makes no requests and stores
  nothing; without it the Worker-chosen records remain visible.
  Buttons, FAQs and the shared brand element use CSS motion, with ordinary
  navigation and native disclosure behavior as fallbacks. Reduced-motion
  visitors get a static card and ordinary navigation.
- `src/fonts/` – the web fonts, served from the site itself (no third-party
  requests), with their licenses and the fallback metrics `site.css` uses to
  keep the layout from shifting while they load; see its README.
- Docs pages – see [Docs](#docs) below. `src/doc.html` is their template,
  `render.ts` renders them (shared by the build and the Worker), and
  `docs.ts` reads the local `docs/` for the build. `NAV` in `render.ts`
  orders the sidebar; a doc in `docs/` missing from it is listed under "More".
  Within a group the sidebar nests pages by folder (`navTree`): a page
  listed after the `README` of a folder holding it sits beneath that
  page, so the SDK guides sit under "Plugin SDKs" and the SQL contract's
  versions under "SQL contract".
  The layout follows developers.cloudflare.com's measurements: a slim sticky
  header, a sticky sidebar whose groups fold (only the current page's group
  opens) pinned left, a reading column of about 88 characters centred
  between it and an "On this page" rail pinned right, which the Worker
  builds from the doc's `##` and `###` headings. Each `##`–`######` heading
  carries a self-link that shows on hover (an empty link whose chain icon
  `site.css` draws from `src/link-icon.svg`, so a page with a thousand
  headings does not carry a thousand inline SVGs), and a row under the title holds
  the last updated date, Copy as Markdown and View as Markdown. The rail
  ends with Source on GitHub (for a generated page, what it is generated
  from, read from the version's `generated.json`) and Report a problem, and comes with a
  breadcrumb and previous and next links taken from `NAV`. Every crumb is a
  link: a sidebar group links to its first page, then every folder above
  the page that is a page itself follows (`navAncestors`), whether the
  sidebar lists it ("Plugin SDKs" above an SDK guide) or the build wrote it
  (a crate above its modules). A page of a generated reference (a Web API
  route group, an SDK module, a crate) runs through the landing page it
  sits under, which lists the reference's pages beneath its sidebar entry
  (the Web API's route groups, an SDK's modules, every crate), marking the
  one being read or the one whose folder holds it. Below 1200px the
  rail becomes an "On this page" menu over the page, and below 900px the
  sidebar becomes a second menu beside it (`<details>`, so they work
  without a script). They share a `name`,
  so opening one closes the other, and `docs.js` also closes the open one
  on a tap outside it, Escape or a followed link.
- `highlight.ts` – syntax colors for fenced code blocks in the languages the
  docs use (shell, PowerShell, TOML, YAML, JSON, TypeScript, Rust, Python,
  SQL, nginx, HTTP), as `<span class="hl-…">` around escaped text; other fences stay
  plain. [Shiki](https://shiki.style/) tokenizes the code with the TextMate
  grammars editors use; a placeholder theme marks each kind of token, and
  `highlight.ts` turns those marks into classes and writes the HTML itself,
  since Shiki's inline `style` colors would break the Content-Security-Policy.
  In a `console` fence only `$ ` prompt lines (and their `\` continuations) <!-- markdownlint-disable-line MD038 -->
  are colored, and the output lines stay plain. The Worker runs it while
  rendering, so pages need no client-side highlighter.
  It reads doc text, so `fuzz.test.ts` replays `fuzz/highlight/` (first line
  the language, the rest the code) and fuzzes mutations against an oracle
  that the output is only escaped text and those spans and reads back to the
  input exactly.
- `generated.ts` – reads `generated.json`, which the docs build writes at
  the root of each docs version: every generated reference (the plugin
  SDKs, the web API, the Rust crates, the web UI library) with its folder,
  what it is generated from and the pages it wrote. The Worker tells
  generated pages from hand-written ones by it, so a reference can move in
  the tree without a change here. When it is missing or not a valid
  manifest, every page renders as hand-written. When the read fails, such
  a page also stays out of the shared cache. It comes from outside the
  Worker, so `fuzz.test.ts` replays
  `fuzz/generated/` and fuzzes mutations against an independent oracle.
- `last-updated.ts` – reads `last-updated.json`, which the docs publishing
  workflow writes at the root of each docs version from this repository's
  git history (`scripts/docs-markdown.py`; the generated pages are
  dated by `scripts/docs-publish.py` from when their content last changed),
  and formats the "Last updated" date under each page's title (also
  `dateModified` in its JSON-LD). A page's date is the UTC instant it
  last changed (older files hold a date alone); the page shows its UTC
  date, and `src/site.js` rewrites a `<time data-local-date>` to the date
  in the reader's own time zone. The Worker fetches the file beside the
  page, for HTML only; when it is missing or unreadable, the page has no
  date. It also lists every dated page (`datedPages`) for the sitemap. The
  file comes from outside the Worker, so `fuzz.test.ts` replays
  `fuzz/last_updated/` and fuzzes mutations against an independent oracle.
- `sitemap.ts` – writes sitemaps and sitemap indexes, for the build's
  fallback copy and for the Worker's sectioned one (see "Search engines, link previews and agents").
- `diagram.ts` – draws each ` ```mermaid ` fence as inline SVG with
  [beautiful-mermaid](https://github.com/lukilabs/beautiful-mermaid), which
  lays diagrams out without a DOM, so pages need no client-side script and
  the docs' Markdown stays what GitHub renders. Flowcharts, state, sequence,
  class and ER diagrams are drawn; any other type, a fence over 4,000
  characters, fences past 12 diagrams or 16,000 characters on one page, a
  diagram with its own colors (`style`, `classDef`, `linkStyle`), or one
  that fails to lay out stays a code block. Each figure is named for its
  kind ("Flowchart") for screen readers. Layout costs CPU (the first one in an
  isolate about a quarter of a second while elkjs starts), so an isolate
  keeps its recent layouts. The SVG is rebuilt from an allowlist of elements
  and attributes (its `<style>` with the font import, tooltips, classes but
  `mono`, and inline styles are dropped, and nothing may name an outside
  resource), its ids get a per-diagram prefix no heading slug can match, and
  `site.css` (`.doc .diagram`) colors it in the site's fonts and light and
  dark colors. A wide diagram shrinks to 70% at most, then scrolls sideways.
  It reads doc text, so `fuzz.test.ts` replays `fuzz/diagram/` and fuzzes
  both mutated sources and mutated renderer output against an independent
  check of the markup; `diagram.test.ts` runs it without Node's `global`,
  as the Worker does.
- `src/docs.js` – the docs-specific script, served from the site: a Copy
  button on code blocks, heading self-links that copy their URL, the Copy
  as Markdown button (hidden without the script), the "On this page" link of the
  section being read (`aria-current="location"`), kept in view when the
  rail scrolls, and the stepped line beside the rail that follows it,
  curving in and out with the nested routes of an API page, tabs for an
  operation's example responses with an Example/Schema switch (the
  example body or its JSON Schema), one open fold at a time in its
  Responses list, a page-wide language picker for its
  example requests (both choices kept in local storage), and a filter
  box above the sidebar
  groups (`/` focuses it). On first focus the filter reads the docs
  version's search index (`/docs/search-index.json`, or under
  `/docs/v/<ref>/`), which the Worker builds from the docs repository:
  every sidebar page with its headings, and the Web API's route groups
  with their routes from its index. Matches show as "Group / Page" with
  the matching headings under them, collapsed groups included; until the
  index loads, or if it cannot, the filter matches sidebar titles. Its
  two same-origin reads (the index and the page's `.md` copy for Copy as
  Markdown) are the script's only requests. Everything it enhances works without it; Chromium also marks the current section through CSS
  (`scroll-target-group`).
- `src/index.md`, `src/download.md`, `src/privacy.md`, `src/principles.md`,
  `src/developers.md`, `src/404.md` – Markdown versions of
  those pages, rendered with the same template syntax. Keep them in step with
  the HTML: a test checks that every `<h2>` of the page is a `##` section of
  its Markdown version.
- `src/privacy.html` – the privacy page. It lists every cookie the demo and
  the diagnostics dashboard set; `build.test.ts` reads the cookie names from
  those Workers' sources, so renaming one without updating the page fails.
  Keep it in step when a Worker starts collecting or storing anything new.
- `src/principles.html` – the project's public promises to readers, such as
  no paid placement in suggestions. Change a promise only on purpose.
- `src/developers.html` – the pitch to plugin authors. It lists what a plugin
  can do today; keep it in step with [Writing plugins](../../docs/plugins/README.md).
- `src/security.html` – the shell of the security page. Its `source` in
  `PAGES` is the repository's root `SECURITY.md`, which the build renders into
  the shell's `<!--source-->` marker and publishes as `/security.md`, so the
  site and GitHub show the same policy. Edit `SECURITY.md`, not the page;
  links to it from the docs point at `/security`.
- `arrivals.ts` – which page views count toward the
  [daily totals of visits by country and language](../../docs/server/diagnostics.md#visits-by-country-and-language).
  `entry.ts` sends each one to the diagnostics Worker over the `VISITS`
  binding after the page is answered. Files served without the Worker are
  never counted. It is the same file as in `tools/link` and
  `tools/diagnostics-collector`; change all three together.
- `cross-origin.ts` – the files other origins may embed and read, and the
  `_headers` rules that open them (see [Cross-origin policy](#cross-origin-policy)).
- `worker.ts` – the docs route, the sitemap, content negotiation and the
  split between the gateway and the cached entry point (see below and
  [Caching](#caching)).
  `wrangler.toml` runs it only for page paths (`run_worker_first`). It
  compresses what it answers with (Brotli, else gzip) itself, because
  Cloudflare's edge leaves `text/markdown` uncompressed; files served without
  it are compressed by the edge. Its `Accept-Encoding` parser is an
  untrusted-input boundary: `fuzz.test.ts` replays the seeds in
  `fuzz/accept_encoding/` and fuzzes mutations of them against an
  independent oracle (`docs/contributing/fuzzing.md`).
  `entry.ts` binds it to `generated/docs-shell.json`, which `npm run build`
  writes (gitignored), so build before `wrangler dev` or `deploy`.
  `generated/docs-shell.d.json.ts`, checked in, types that file so the
  Worker type-checks before a build.
- TypeScript – every module here is strict TypeScript (`tsconfig.json`).
  Wrangler bundles the Worker from the `.ts` sources and Node (26 in CI,
  22.18 or newer) runs the build by stripping the types, so nothing is
  compiled; `npm run typecheck` runs `tsc`, and CI runs it before the tests.
  `npm test` runs Vitest (`vitest.config.ts`): the Worker's tests run inside
  the Workers runtime through `@cloudflare/vitest-plugin`, against a site
  built once in Node beforehand, and the build and docs tests run in Node.
  `npm run coverage` adds a V8 coverage report.
- `src/_headers` – security headers, Markdown and `llms.txt` content
  types, and a one-year `immutable` cache for `/fonts/*` and `/assets/*`.
  The build publishes `site.css`, `site.js`, `catalog.js` and `docs.js`
  under `/assets/` with the first 12 hex digits of their SHA-256 in the
  name (`HASHED_ASSETS` and `assetUrl` in `build.ts`; templates name them
  through `{{siteCss}}`, `{{siteJs}}`, `{{catalogJs}}` and `{{docsJs}}`), so
  a changed file is a new URL and repeat visits fetch nothing. Scripts stay
  separate files rather than inline, so the CSP needs no hashes and each file
  is cached once for every page. `sitemap.css` keeps its plain name because
  the Worker's sitemap XML names it. The CSP allows only the site's own scripts (`'self'`, for
  `site.js`, `catalog.js` and `docs.js`) and Cloudflare Web Analytics, which the edge injects into each
  page: `script-src 'self' https://static.cloudflareinsights.com` and
  `connect-src https://cloudflareinsights.com` beside `'self'` for its
  reports. No inline script is allowed. That beacon is the one approved
  exception to the site's no-third-party-requests rule. `SECURITY_HEADERS` in `worker.ts`
  carries the same policy, and a test keeps the two equal.
- Brand assets are copied from `assets/brand/` at build time.

## Cross-origin policy

Every response is closed to other origins by default, and says so with
explicit headers rather than leaving browsers to assume:

| Header | Value | Effect |
| --- | --- | --- |
| `Cross-Origin-Resource-Policy` | `same-origin` | No other site can load the file as an image, font, script or style. |
| `Cross-Origin-Opener-Policy` | `same-origin` | A page that opens ours, or that ours opens, gets no window handle. |
| `Cross-Origin-Embedder-Policy` | `require-corp` | Our pages load only resources that opt in; the analytics beacon's host sends `Cross-Origin-Resource-Policy: cross-origin`. |
| `X-Frame-Options` | `DENY` | No framing, beside the CSP's `frame-ancestors 'none'`. |
| `Origin-Agent-Cluster` | `?1` | Each origin gets its own agent cluster. |
| `X-Permitted-Cross-Domain-Policies` | `none` | No legacy cross-domain policy files. |
| `X-XSS-Protection` | `0` | Turns off old browsers' XSS filter, which could leak page content; the CSP is what stops injected script. |
| `Access-Control-Allow-Origin` | never sent | Scripts on other sites cannot read our responses. |

The favicons and the Open Graph image are the only exceptions, because other
sites, browsers and link previews show them. `OPEN_ASSETS` in
`cross-origin.ts` lists them, and `build.ts` appends a rule for each to
`dist/_headers` that replaces the policy with
`Cross-Origin-Resource-Policy: cross-origin` and adds
`Access-Control-Allow-Origin: *` (never with credentials). `build.test.ts`
checks that the list is exactly the icons the page head and the web manifest
declare plus the `og:image`, and works out every published file's headers
the way Cloudflare applies `_headers`, so a new icon stays closed until it is
added to the list.

These headers bind browsers only. Search engines, link-preview bots and
agents that fetch from a server ignore them, so pages, Markdown copies,
`llms.txt` and the sitemap stay readable to crawlers.

> [!NOTE]
> The zone's "Add security headers" managed transform overwrites
> `Referrer-Policy`, `X-Frame-Options` and `X-XSS-Protection` on every
> response, so it stays off;
> the Workers own these headers.

## Docs

The docs are published as Markdown to `Bookclerk/bookclerk-docs` by
`docs-publish.yml`: its `main` follows this repository's `main`, and each
release has a tag of the same name. The tree is `docs/` as written with the
generated references in their shelves (see
[Docs publishing](../../docs/contributing/automation.md#the-tree)). The Worker reads pages from it rather
than deploying them, so the Worker's size does not grow with the number of
versions.

- `/docs/<path>` is the default version: the newest release whose docs are
  published, or `main` before that. A release's docs are tagged by
  `docs-publish` after the release event, and `site-deploy` runs again when
  that finishes. `/docs/v/<ref>/<path>` is any other version
  the site was built with (`main` and every release tag); the default
  version's prefixed URLs redirect to `/docs/<path>`.
- `/docs/v/<commit>/<path>` is a snapshot: the docs as they stood at any
  commit the docs repository published, named by 7 to 40 lowercase hex
  digits of its id. It is a permanent link to one state of a page. A snapshot says so
  above the page with a link to the current one, names the commit in the
  version picker and is `noindex`. A docs commit does not say which source
  commit it was built from, so a snapshot's source links go to `main`.
- GitHub answers for a commit pushed only to a fork under the docs
  repository's own address, so the Worker never takes a commit id on trust.
  `site-deploy.yml` lists every commit reachable from `main` and the release
  tags (`SITE_DOCS_HISTORY_FILE`), the build writes them to
  `dist/docs-commits.txt`, and the Worker reads a snapshot only at the full
  id of the one listed commit the URL names. Any other commit, an ambiguous
  start of an id, or a build without the list goes to the docs home (`/docs`)
  like a version the site does not serve.
- Every URL is slash-free: `<path>` is the file's path without `.md`, a
  directory's `README.md` is `<dir>` and the docs home is `/docs` (or
  `/docs/v/<ref>`). The slash spelling (`<dir>/`) and old `.html` URLs
  redirect permanently (301). A doc's Markdown copy is `index.md` under its
  URL (`/docs/plugins/index.md` for `plugins/README.md` and
  `/docs/plugins/manifest/index.md` for `plugins/manifest.md`; the home's
  is `/docs/index.md`, like the site's `/index.md`), so the docs build
  refuses a page named `index.md`; the earlier `<page>.md` and
  `<dir>/README.md` spellings redirect there. A page that moved in the
  tree is not redirected: its old URL goes to the docs home like any
  other miss. Because `x.md` and `x/README.md` would share `/docs/x`,
  the docs build and `docs.test.ts` check no two docs do; the lookup tries
  the spelling the sidebar lists first. Website pages follow
  the same rule: `/download/` and `/download.html` move to `/download`
  with a 301 from the Worker, and the assets binding drops trailing slashes
  (`html_handling = "drop-trailing-slash"`) for anything else.
- A docs path that names no doc (an old or mistyped link, or a version the
  site does not serve) is a temporary redirect, `no-store`, to that
  version's docs home page, or `/docs` (its Markdown copy for a `.md`
  path). Only a missing home page itself is a 404.
- Only refs in the version list, published commits and paths of plain segments (letters,
  digits, `.`, `_`, `-`, none starting with `.`) are fetched, from
  `raw.githubusercontent.com` with redirects refused (`redirect: "manual"`
  and any 3xx is an error; the Workers runtime throws on
  `redirect: "error"`). Files over 4 MB are refused (also when the body has
  no length and runs past it), and a failing fetch is a 503, never a partial
  page: the "docs could not be loaded" page in the site's look (Markdown for
  Markdown readers), linking to the same doc in the docs repository on
  GitHub, with `Retry-After: 60`, `no-store` and `noindex`. The version's
  `last-updated.json` and `generated.json` are fetched the same way (each
  capped at 2 MB), but a failure there only leaves out the page's date or
  renders it as hand-written, and that page is kept out of the shared cache
  so they return once the docs repository answers.
- Each page is rendered into the shell `build.ts` bakes from `src/doc.html`
  (`%%name%%` holes take escaped values, `<!--name-->` markers take the
  rendered parts). Links between docs stay in the same version, links to
  other repository files go to GitHub at the version's ref, and raw HTML in
  Markdown is shown as text.
- Caching: see [Caching](#caching). Browsers keep any docs page for five
  minutes, since each carries the version picker.
- Cache classes: every `Cache-Control` the Worker sends or `src/_headers`
  sets is one of the classes in `cache-control.ts`, and `worker.test.ts`
  sends a request down each route to check it:

  | Answer | `Cache-Control` |
  | --- | --- |
  | `/assets/*` and `/fonts/*` | `public, max-age=31536000, immutable` |
  | The homepage | `no-cache` (its catalog sample differs per response) |
  | Docs pages, search index and sitemaps | `public, max-age=<browser>, s-maxage=<edge>` (above) |
  | Redirects to a page's one URL | `public, max-age=86400, s-maxage=86400` |
  | 404s and 503s the Worker makes, redirects to the docs home | `no-store` |
  | Other pages from `dist/` | the platform default, checked before each use |

- The sidebar, the fallback `sitemap.xml` and `llms.txt` come from the
  `docs/` the site is built with (the newest release tag's, else `main`'s), so a new doc
  appears there on the next deploy. Every version shares that sidebar; a
  doc that exists in one version only is still reachable by its links.
- Only the default version is indexed: pages of `main` (once a release
  exists) and of older releases are sent with `X-Robots-Tag: noindex`. The
  picker lists the newest 100 releases.

## Caching

Docs pages, the search index and the sitemaps are rendered from the docs
repository on request, which costs a few fetches and tens of milliseconds
of CPU each. [Workers Cache](https://developers.cloudflare.com/workers/cache/)
keeps the results: one cache shared by every Cloudflare location, in front
of the code that renders.

Nothing is ever cleared from it. Each entry is stored under everything the
page depends on, so a page that changes is asked for under a new address,
and the old entry is simply never asked for again.

- **The deploy bakes a table of commits.** `site-deploy.yml` asks the docs
  repository which commit `main` and each release tag stand at and passes
  them to the build (`SITE_DOCS_COMMITS`), which writes them into the
  shell (`commits`). The Worker reads a version's files at that commit, not
  at its ref, so one deploy always serves one state of the docs.
- **The address names the commit.** Workers Cache keeps an entry point's
  answers by path and query. `entry.ts` exports two entry points:
  - The default export, the gateway, is never cached. It runs for every
    request, answers what needs no docs file (redirects, unknown versions,
    the website's pages), and for the rest works out the version and the
    format (HTML, or Markdown by `Accept` or by name).
  - `CachedPages` renders. The gateway asks it through `ctx.exports` for
    `<path>?format=<html|md>&at=<commit>&shell=<shell id>`
    (`renderAddress` in `worker.ts`). `wrangler.toml` turns the cache on
    for this entry point only.

  The reader's query string, headers and method are not part of the
  address, so a crawler's `?utm=…` links, `HEAD` requests and every
  `Accept` spelling share one entry per page and format.
- **Docs appear with the next deploy.** A docs publish moves the docs
  repository's `main`; `site-deploy` runs after every `docs-publish` run
  and bakes the new commit, and from then on `/docs/<path>` is asked for
  under it. Until that deploy the site keeps serving the commit it has.
  Because every page of `main` is addressed by `main`'s commit, a publish
  starts all of them fresh, changed or not.
- **Unchanged versions keep their entries.** The shell id covers the
  sidebar, the page template, the renderers and their libraries, but not
  the commits, and `cross_version_cache` lets a new Worker version read
  what an earlier one stored. A deploy that only moves `main`'s commit
  therefore leaves every release's and snapshot's pages cached.
- **Lifetimes.** An answer read at a commit is kept for 30 days
  (`s-maxage`), which only bounds how long a page nobody asks for stays.
  A version whose commit the build did not get (a fork without a docs
  repository, a local build) is read by its ref and kept as before: a day
  for a release tag, five minutes for `main`. GitHub's raw files are cached
  for the same times, a missing file for a minute. A page whose date or
  manifest could not be read, a 404 and a 503 are not kept.
- **What is not cached.** The gateway itself, the pages from `dist/` (the
  assets binding serves them) and the homepage, whose catalog sample
  differs per response. With Workers Cache on, Cloudflare bills every
  request to the Worker at the request rate, static assets included, but
  runs no code and bills no CPU time for a cached answer or an asset.
- **Checking it.** `cf-cache-status` on a docs response says whether the
  cache answered. The Workers Vitest integration and `wrangler dev` have
  no Workers Cache, so `worker.test.ts` puts a stand-in in front of
  `render()` that keeps answers the way the platform does.

## Search engines, link previews and agents

- Every page gets a `<title>`, description, canonical link, Open Graph and
  `twitter:card` tags (from `PAGES` in `build.ts`, or from each doc: its
  introduction, else its section names). The 404 page is `noindex`.
- Titles stay within 70 characters, the length search results show and Bing
  checks for. A docs page's title is the doc's title followed by
  "· Bookclerk docs", or the doc's title alone when that would be too long,
  shortened if it still is (`docPageTitle` in `render.ts`). The page's
  heading keeps the whole title.
- Every image has alt text. A logo that only decorates text naming
  Bookclerk is a CSS background (`.brand-mark`), not an `<img>` with empty
  alt text, which Bing reports as missing.
- A Worker test requests every page and every doc and fails when one lacks a
  description, has a longer title, or has an image without alt text.
- JSON-LD: the home page describes the site, its organization, the app
  (`SoftwareApplication` with the feature cards as `featureList`), its source
  code and the FAQ (`FAQPage`); each doc is a `TechArticle` with a
  breadcrumb. The features and questions are read from the rendered home page
  (`homeFacts` in `build.ts`), so structured data never says anything a
  visitor cannot see on the page. Search engines treat text shown only to
  crawlers as cloaking, so keep it that way.
- `/sitemap.xml` is a sitemap index with one sitemap per section, so
  Search Console reports indexing per shelf: `/sitemap-site.xml` holds the
  pages outside `/docs/` and the docs home, and each top docs folder gets
  its own (`/sitemap-guide.xml`, `/sitemap-server.xml`,
  `/sitemap-plugins.xml`, ...), dated by its newest page. The Worker writes
  them from the default docs version's `last-updated.json`, so together
  they list every page of that version, the generated references
  included, each doc with its date as `<lastmod>`. They are cached like
  that version's pages, and a deploy that changes the Worker starts them
  fresh. When the file cannot be read, `/sitemap.xml` is the flat sitemap
  `build.ts` wrote (the pages and the sidebar's docs, no dates) for a
  minute and section sitemaps answer 503. Keys the docs route would not
  serve at their URL are left out, and each sitemap lists at most 50,000
  URLs. `robots.txt` allows all crawlers, points to `/sitemap.xml` and
  carries a `Content-Signal` line (`search=yes, ai-input=yes, ai-train=yes,
use=reference`: index, excerpt, and link back to the source page) under
  the Content Signals policy text. Cloudflare prepends its own managed rules
  to this file when Bot Preference Sync is on with a blocking AI bot policy,
  so keep that setting off for bookclerk.app.
- No page carries `noarchive`. Bing reads it as "leave this page out of
  Copilot answers", and the site wants to be found and cited there too.
- IndexNow: with `SITE_INDEXNOW_KEY` set, the build writes the key file,
  and the `indexnow` workflow (`indexnow-run.ts`, planned by `indexnow.ts`)
  submits the URLs the live sitemaps list as new or changed. See
  [IndexNow](../../docs/contributing/automation.md#indexnow).
- `/sitemap` is the same list for people, linked from the footer. It is a
  website page like `/privacy`, not a docs page: `build.ts` bakes
  `src/sitemap.html` into the shell and the Worker fills in the list
  (`renderSitemapPage` in `render.ts`), grouped like the sidebar, with the
  API reference split by language and each doc's date. Its Markdown version
  is `/sitemap.md` (and `Accept: text/markdown`). When the dates file cannot
  be read it lists the sidebar's docs without dates, for a minute.
- Every sitemap starts with `<?xml-stylesheet type="text/css"
href="/sitemap.css"?>`, so a person who opens one sees it in the site's
  colors and fonts with a pointer to `/sitemap`. CSS cannot make the URLs
  clickable, which is why `/sitemap` exists. XSLT is not used because
  browsers are removing it (Chrome from November 2026), and the XML is the
  same for every client: serving people something else would be cloaking.
- For agents: each doc is also served as Markdown at `/docs/<path>/index.md` (and
  `/docs/v/<ref>/<path>/index.md`)
  (linked from the page with `rel="alternate"` and "View as Markdown"), with
  links between docs pointing at the other Markdown copies. `/llms.txt`
  repeats the home page's features and questions, then indexes them per
  [llmstxt.org](https://llmstxt.org), and `/llms-full.txt`
  holds every doc in one file.
- Content negotiation: a request for `/`, `/download` or any `/docs/` page
  whose `Accept` header ranks `text/markdown` (or `text/x-markdown`) at least
  as high as HTML gets the page's Markdown version, with
  `Link: <page>; rel="canonical"`. Browsers and `*/*` keep getting HTML,
  which carries `Link: <page>/index.md; rel="alternate"; type="text/markdown"`.
  Page responses say `Vary: Accept`; a missing doc requested as Markdown gets
  `404.md` with status 404. The Markdown version is the site's own copy,
  with links rewritten to the site, not the docs repository's file.

### Social preview image

`src/social-card.png` (1200×630) is rendered from `social-card/card.html`.
After changing the card, open it in a Chromium-based browser with a
1200×630 viewport (for example Playwright's `page.screenshot`) and save the
screenshot over `src/social-card.png`.

## Planned

Planned additions: app screenshots captured from each release (replacing the
illustration in the tour section).
