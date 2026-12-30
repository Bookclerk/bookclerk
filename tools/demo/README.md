# Hosted demo

The `bookclerk-demo` Worker lets a visitor try Bookclerk without installing
it. Each visitor gets their own Cloudflare Container running `bookclerkd` and
the storefront plugins for 30 minutes. They can sign in to their own store
accounts, scan their library and search it. Nothing can be acquired or
downloaded, and their store sign-ins are revoked when the session ends.

The library is not empty when the visitor arrives. The image is built with
it already seeded (`packaging/demo/bake-seed.sh`, the `seeded` stage of
`packaging/demo/Dockerfile`): `bookclerk-demo-seed`
(`crates/bookclerk-demo-seed`) adds a second library user, Sam, with
accounts at Audible, Libro.fm, Chirp and GraphicAudio, ten well-known
audiobooks bought from them, four wishlist items, and a branch,
`sams-nas`, that shared four more titles and has been offline for three
days. The seed first approves and deploys the four storefronts, with exactly
the grants their manifests request, then looks each title up in its store's public catalog through the storefront plugins
(the search Discover uses, at most 15 seconds) and writes the record the
store returns, so product ids, cover art and descriptions match the store.
The record lands where a store's own answer would: the scan text on the
title's store listing, then the record's full store text (cover, synopsis,
rating) on that listing, whose cover becomes the cover of the edition it
sells, for Sam's books and the branch's titles alike.
A title not found live uses its committed store record
(`crates/bookclerk-demo-seed/records.json`) when there is one, and otherwise
keeps built-in fields under a made-up `demo-…` id.
Each record is pooled first, as a store's catalog answer is, because it
carries the store's own ids of the authors and series, which the rows a
scan of names alone writes do not. `bookclerk-demo-seed --fill-pages` then
asks each storefront for those authors and series: the biography, the
picture and the first page of books (Audible is the store that has
biographies and pictures). Their pages show them at once, and `bookclerkd`
does not go on to list every book of every author. An author only another
store sells has no biography, and neither have narrators: Audible has no id
for them, and the image ships no metadata plugin that would.
The seed also adds the visitor's own account, the library's Owner
("Demo visitor", login `demo`, with the public `VISITOR_PASSWORD` the banner
shows, which `packaging/demo/bake-seed.sh` passes to the seed in
`BOOKCLERK_DEMO_VISITOR_PASSWORD`), so the bake prepares the visitor's shelves as well as Sam's. Without it every container made the Owner at boot
and then fetched, embedded and ranked the visitor's whole Discover pool,
over a minute of a quarter of a CPU, while the visitor waited.
The seed also deploys the observability store (`store`) and turns
observability and traces on, so each container keeps its own logs, traces
and metrics, which the Observability page reads. It sets the store to
`memory_only`, with 8 MiB of rows per signal, no read cache and 32 MiB per
query (see [observability](../../docs/server/observability.md)): the store
keeps the newest rows in memory, writes no files and needs no files
destination, so the image still ships none and acquire fails closed. The
library reports that it has no storage (`acquires_books` and `plays_books` in
`GET /api/auth/me`), and the web app then shows no Acquire and no Play.

Both people have listened (`crates/bookclerk-demo-seed/src/listening.rs`):
the seed writes the sittings, the books they finished and the one each is in
the middle of, up to the day before the image was built, so Stats has
something to show. No book is heard before it was bought.
The accounts hold no tokens. It writes through the library code of the same
commit, never raw SQL, and its test runs against a fresh database in CI, so
a schema change that breaks it fails there.

The bake then runs `bookclerkd` once, with a throwaway operator token kept
in its environment. It downloads the default embedding model as any host
does (verified against the digests pinned in the plugin package), embeds
the library with it, and runs until Sam's Discover shelves are stored,
ranked on those vectors. `bookclerk-demo-seed --queue-visitor-fetch` then
queues the visitor's fetch and `bookclerkd` runs again until the visitor's
shelves are stored too. The visitor's fetch runs after Sam's on purpose: it
reads Sam's store answers from the day's call cache, where a cached answer
costs none of a fetch's call budget, so its budget buys calls Sam did not
make, as a container's fetch at boot did. Fetched beside Sam's, both shared
one cold cache and the visitor's pool came out about half the size. A container never downloads a model, so the
image ships it: the bake moves the model's files out of the template, the
image holds them under `/opt/bookclerk/models` as a layer of their own,
and a seed refresh starts from them without downloading again. The build
fails when the model was not installed or the library was not embedded.

Next it bakes the covers a new session shows first, so a container does
not download and decode them while the visitor waits on a quarter of a
CPU. With `bookclerkd` stopped, `bookclerk-demo-seed --list-covers` lists
what the visitor sees first at the front: the first twelve cards of each of
their stored Discover shelves, each held work's cover (as the Library page
shows it), the wished books, the pictures of authors and series, the rest
of the visitor's shelves, and then the other store listings Discover ranks
from, at most 500 in all. `bookclerkd` runs again while
`bookclerk-demo-seed --bake-covers` requests each one from it, which
downloads it through the `media_download` plugin and stores the processed JPEGs
in `cache/covers/`. A cover that fails is left for a container to fetch.
The cache is keyed by image URL, not by the URL-signing key the next step
deletes, so the entries stay valid under each container's new key.

`bookclerk-demo-seed --bake-finish` then strips everything a container must
make for itself, and the build fails if any of it is left:

- `master.key`, and the fingerprint of it the library keeps;
- the URL-signing keys of the covers and samples caches;
- library leases, node heartbeats, plugin sessions and logs;
- how long plugin deliveries took during the build, which Activity would
  otherwise average into the container's own.

`--bake-finish` refuses a library that holds any sealed secret, sign-in
session or claim ticket. The node identity (`node-identity.json`) is baked,
so every demo container shares the same node and library id. Each one is a
VM that never joins a library, the ids carry no secret, and the baked plugin
deployments are keyed by the node id.

A fresh container's entrypoint (`packaging/demo/boot.sh`) copies that
template into its files dir through a staging dir, so a failed copy leaves
the dir as it was, and execs `bookclerkd`, which mints and wraps the
container's own `master.key` with the Worker's password. It also copies
the embedding model into the embedder's data dir, so Discover ranks with
the model from the first page. Without a
template, or when the copy fails, it seeds live as before; if that fails
too, `bookclerkd` starts with whatever was written. A `.demo-seeded` marker
records that the library holds the sample data. A seed keeps the storefront
records it is writing in `.demo-seed-records.json` until it has written
everything, so the boot after a failed seed finishes it with the same
records and adds no title twice.

## How a session works

The Worker answers `GET /robots.txt` itself, before any session lookup, so
a running container never serves it: it disallows every crawler and sets
every content signal to `no` (`use=immediate`).

1. The launch page (`GET /`) asks for a Turnstile check. `POST /_demo/start`
   verifies it with Siteverify (hostname and action must match), then admits
   the session against the limits below and records it in D1. The Worker's
   pages load nothing from outside except Turnstile and the Cloudflare Web
   Analytics beacon the edge adds, as on the website, and their CSP allows
   only those two (`PAGE_CSP` in `src/pages.ts`). `public/_demo/launch.js`
   renders the check, and renders it again when a page left open comes
   back without a usable one: on a restore from the back/forward cache
   (Safari keeps pages there despite `no-store`), after four minutes or
   more in a background tab (Turnstile answers last five), or when the
   widget is missing or expired. If Turnstile's script is gone by then, the
   page reloads.
2. The visitor's `DemoSession` Durable Object (`src/session.ts`) starts the
   container with a fresh operator token and `master.key` password, and the
   demo's own origin as bookclerkd's `public_origin` (so bookclerkd's own
   cross-site checks and the store sign-in pages it serves use it), waits for
   `/health`, and approves and deploys the four storefronts as
   the operator (as an operator would in Settings; visitors cannot). It
   reads the plugin instance list first and leaves any plugin already
   deployed on the node alone, so on a baked image that one read is all
   it sends. When the deploy set `DIAGNOSTICS_URL` (the collector every
   release build uses), the container also gets it as
   `BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL`, and `packaging/demo/boot.sh` turns
   `diagnostics.share_reports` on, so the copy sends redacted problem
   reports ([diagnostics](../../docs/server/diagnostics.md)). It then signs the visitor
   in as the host's Owner: on a baked image `POST /api/auth/bootstrap`
   answers 409, so the operator finds the baked Owner in `GET /api/users`
   and mints its claim ticket (`POST /api/users/{id}/claim-ticket`); an
   image without one gets the Owner (with the fixed password
   `VISITOR_PASSWORD` in `src/lifecycle.ts`) from bootstrap. It redeems the
   Owner's claim ticket, then reads
   `GET /api/discover/status` as the visitor every second for up to 25
   seconds, so the Discover shelves the visitor lands on are built before
   the session opens; past that it opens anyway and the page fills in as
   they arrive. The Durable Object then forgets the operator token. The
   visitor waits on
   `/_demo/wait`, which says how long a start usually takes: the median of
   the last week's recorded startup times (`sessions.startup_seconds`).
3. `/_demo/enter` hands the browser the portal session cookie, which lasts
   until the session's hard stop like the Worker's own cookie. (A cookie
   without an expiry lives only as long as the browser process, and mobile
   browsers end that process while the visitor is in another app.) From
   then on every request goes through the Worker (`src/app.ts`), which:
   - refuses any operation not allowed for the demo (`src/routes.ts`) before
     the container sees it: acquire and download, plugin installs and
     settings, users, auth changes, node and library routes, among others.
     Every operation in `crates/bookclerkd/openapi.json` has an explicit verdict and a
     test fails when the two drift;
   - refuses cross-site writes itself, then strips `Authorization`,
     `Cookie` (other than bookclerkd's own) and client IP headers;
   - hands the portal session back when a browser that still has the
     Worker's cookie arrives without it, on that request and in a
     `Set-Cookie`, so a lost cookie never lands the visitor on bookclerkd's
     sign-in page (whose sign-in the demo refuses). The Worker's cookie
     already lets that browser fetch it from `/_demo/enter`. The Durable
     Object follows the session bookclerkd sets on forwarded answers,
     because impersonating a user ends the Owner's session and stopping
     sets a new one. When the kept session has ended too (the elevation ran
     out while impersonating), it signs the Owner in again first;
   - counts store sign-in starts against per-session and per-day limits;
   - serves store sign-in pages (`/api/portal/sign-in/<token>`, where
     bookclerkd serves a storefront's browser sign-in such as Audible's).
     Such a page runs in a sandbox with no origin, so the browser sends its
     form posts and subresource requests without the demo's `SameSite=Lax`
     cookies. The first request, the visitor's tab opening the page, carries
     them, and the Worker records which session opened that token (a
     SHA-256 of it, in D1, for six minutes); later requests without a
     session cookie are routed by the token. That first answer also sets
     `__Secure-demo-sign-in`, a cookie for that one page's path (an HMAC of
     the token's hash and the session, `SameSite=None` so the sandboxed page's
     form posts carry it). Loading a page without a session cookie needs it,
     so a sign-in link sent to somebody else opens the demo's front page, or
     an "ended" page from their own copy if they have one, rather than
     linking their store account to the sender's copy. Only
     requests the browser marks as a page's parts (`Sec-Fetch-Mode` `cors`,
     `no-cors` or `same-origin`) go by the token alone, because some browsers
     withhold the cookie from them. bookclerkd admits the page by its
     token alone and never hands the library's cookies to the store. The
     Worker leaves COEP and the banner off these pages and sends them with
     `Referrer-Policy: no-referrer`;
   - forwards the request as the visitor's own session, so bookclerkd
     authorizes everything as the visitor's Owner account and
     scans only the visitor's store accounts. The visitor may elevate to
     operator with the Owner password and impersonate the seeded users, as
     an Owner would. Elevated, they act as the operator of their own
     container, so a scan covers every account in it (their own and the
     seeded ones), and they still reach only the allowed routes;
   - rewrites `Set-Cookie` so the container cannot set the Worker's cookies,
     and adds a banner with the time left and a **Start over** button. Its
     **Demo** label opens a panel that shows the Owner password and how to
     elevate, and the banner fills that password into the app's empty
     **Operator access** box;
   - keeps bookclerkd's `Cache-Control` on everything it forwards, and adds
     `no-transform` to the app's HTML, so Cloudflare does not add its Web
     Analytics beacon inside the visitor's copy. The Worker's own pages,
     JSON and redirects are `no-store` and `robots.txt` keeps an hour
     (`src/cache-control.ts`, checked by `test/app.test.ts`); the files
     under `public/_demo/` keep the platform default, checked before each
     use;
   - closes every answer to other origins: its own pages, JSON, redirects
     and everything it forwards carry `SECURITY_HEADERS` (`src/pages.ts`):
     `Cross-Origin-Resource-Policy`, `Cross-Origin-Opener-Policy` and
     `X-Frame-Options` that refuse other sites, `Cross-Origin-Embedder-Policy:
     require-corp` (Turnstile and the Web Analytics beacon opt in), and no
     `Access-Control-Allow-Origin`. `public/_headers` gives the files under
     `/_demo/` the same set, and `test/pages.test.ts` keeps the two equal.

   The waiting page and the banner follow the session over a WebSocket
   (`/_demo/live`, `src/live.ts`, `public/_demo/live.js`): the Durable Object
   pushes the session's state and the seconds left by its own clock on every
   change, so the waiting page moves on as soon as the copy is ready and every
   open tab learns at once that the session ended. Messages on the sockets do
   not count as activity for the idle timer. When a socket cannot open, or a
   visitor has more than eight tabs open, the pages poll `/_demo/session`
   instead. The countdown is display only;
   the Durable Object's own timer ends the session.
4. The session ends when its time is up, after 10 idle minutes, or on
   **Start over**. The Durable Object revokes every linked store account
   with a second Owner session that no browser ever held (the visitor sees
   it in their list of sessions), so it works while they impersonate a user,
   destroys the container and refunds unused time to the day's budget. A
   cron sweep every five minutes ends any session that outlived its time.
   A container that stops on its own (it crashed, or the platform stopped
   it) also ends the session, recorded as `stopped`: the Durable Object
   never forwards a request that would start a new container in its place,
   because a new one holds an empty library with no sign-in for the visitor.
   The visitor sees the ended page rather than a sign-in page that the demo
   refuses.

## The image

`packaging/demo/Dockerfile` starts from the production builder and image
built from the same commit, so every crate and plugin is the version that
commit ships. `packaging/demo/docker-bake.hcl` builds all three in one
BuildKit build, from the repository root:

```bash
docker buildx bake -f packaging/demo/docker-bake.hcl --load demo
```

That build never exports the builder, and it links the demo's binaries with
thin LTO instead of the fat LTO shipped images use, which takes minutes
rather than most of the build. The image adds the Audible, Libro.fm, Chirp
and GraphicAudio plugins, and removes the `local` output plugin, so the host
has nowhere to acquire to even if a request got through. The production
image's `media_download` plugin downloads covers, store icons and avatars, and `bookclerk-media-worker` re-encodes
them, so the web app loads every image from the demo's own origin.

Plugins and the media worker run with `isolation = "best-effort"` because
the Containers kernel has no Landlock. This is a demo-only exception: each
visitor's VM is the boundary, seccomp and network policy still apply, and
shipped builds keep `"required"`. The image also sets
`BOOKCLERK_PLUGIN_JAIL_SESSION_CGROUPS=off`, because the container delegates
no cgroup and each start would otherwise warn about it.

## Limits

Set in `wrangler.toml` `[vars]`:

| Variable | Default | Meaning |
| --- | --- | --- |
| `MAX_LIVE_SESSIONS` | 20 | Sessions running at once (also the container `max_instances`); 0 admits none |
| `DAILY_BUDGET_HOURS` | 40 | Visitor-hours reserved per UTC day; unused time is refunded; 0 admits none |
| `SESSION_MINUTES` | 30 | Length of one session, at most 1440 (one day) |
| `SESSIONS_PER_HOUR` | 3 | Sessions one IP may start per hour |
| `SIGNINS_PER_SESSION` | 5 | Store sign-in starts per session |
| `SIGNINS_PER_DAY` | 10 | Store sign-in starts per IP per day |

One IP is an IPv4 address or the `/64` network of an IPv6 address, since one
visitor can use any address in their `/64`. IPs are stored only as a keyed
hash that changes every day.

## Usage reports

With the `USAGE` service binding (`wrangler.toml`), the Worker reports each
run to the diagnostics collector as it happens: its start, the moment the
visitor's copy first answers (the startup time) and its stop with the end
reason (`src/usage.ts`). The binding names the collector's `DemoRuns`
entrypoint, a private Worker-to-Worker link with no public route, so the
collector Worker `bookclerk-diagnostics` must be deployed first. Each event
names the run by a random run ID made when the session is admitted (the
`run_id` column), never the session id, the address hash or the cookie.
A report never holds a visitor up: a failure, or an answer slower than two
seconds, is logged and dropped. The dashboard's Demo page shows live runs
and the daily trends (see
[`docs/server/diagnostics.md`](../../docs/server/diagnostics.md#hosted-demo-runs)).

## Visitor totals

To show which translations would help most, the Worker counts the demos
started each UTC day by country and by browser language
(`src/visitor-totals.ts`), in the `visitor_totals` table of its own D1
database. It needs no setting and no secret.

- **Totals only.** Each admitted session adds one to its country's row and
  one to its language's row. The two are counted apart, so no row pairs a
  country with a language, and none holds a session, run, address, cookie
  or time of day.
- **Country** is `request.cf.country`, with `XX` for unknown and `T1` for
  Tor.
- **Language** is the first preference in `Accept-Language`, reduced to the
  translation its reader would use: `de-AT` counts as `de`, Chinese as
  `zh-Hans` or `zh-Hant`, and Portuguese as `pt-BR` or `pt-PT`. A missing or
  unknown language counts as `und`, so no text a visitor chose is stored.
- **Demos, not people.** Somebody who starts three demos counts three times.
  Telling them apart would mean using the address hash for statistics.

Counting runs after the redirect to the waiting page; a failure is logged
and dropped. The sweep deletes totals after 400 days. The website's
privacy page ([HTML](../site/src/privacy.html) and
[Markdown](../site/src/privacy.md)) describes them, so change both
together.

To read the last 90 days (`country` works the same way):

```bash
npx wrangler d1 execute DB --remote --command "SELECT value, SUM(count) AS demos
  FROM visitor_totals WHERE kind = 'language' AND day >= date('now', '-90 days')
  GROUP BY value ORDER BY demos DESC"
```

## Discord alerts

With the `DISCORD_WEBHOOK_URL` secret set, the Worker posts one message
to that Discord webhook for each session it admits (`src/alerts.ts`), so
maintainers see the demo being used as it happens and which languages its
visitors read. A message looks like this:

```text
New demo session · 🇧🇷 Brazil
Languages: Brazilian Portuguese (pt-BR), Portuguese (pt), English (en)
Running now: 2 of 20 · ends in 30 minutes
Version: 0e336e04b30c
```

- **Country** is the one Cloudflare places the request in
  (`request.cf.country`), with `Unknown country` and `Tor network` for its
  `XX` and `T1`.
- **Languages** are the first three tags of the browser's
  `Accept-Language`, by weight, parsed strictly (`acceptedLanguages`).
- **Ends** is a Discord timestamp, so each reader sees their own time.

The message names no visitor: no address, session, cookie or run ID, and
it asks Discord to ping no one. It is sent after the redirect to the
waiting page (`ctx.waitUntil`), so it never holds the visitor up; a
refused or failed post, or one slower than five seconds, is logged and
dropped. At most `DISCORD_ALERTS_PER_HOUR` alerts go out per UTC hour (30
by default, counted in the `rate` table; 0 turns them off), and the hour's
last one says so. A session starts only after Turnstile and the admission
limits above, so the alerts can't outrun them.

To turn alerts on, create a webhook in the Discord channel's
**Integrations** settings and store its URL as the GitHub Actions secret
`DISCORD_WEBHOOK_URL` (organization or repository). Each deploy copies it
to the Worker secret of the same name with the other Worker secrets
(`scripts/worker-secrets.ts`, through `wrangler secret bulk`, so the value
never reaches a command line or the log), on whichever account
`CLOUDFLARE_ACCOUNT_ID` names. The deploy fails, without printing the value,
when the secret is set but is not a Discord webhook URL
(`https://discord.com/api/webhooks/…`).

Removing the GitHub secret leaves the Worker's copy in place. To turn the
alerts off, set `DISCORD_ALERTS_PER_HOUR` to `0`, or delete the Worker's
copy too (`npx wrangler secret delete DISCORD_WEBHOOK_URL`). A Worker
secret set by hand (`npx wrangler secret put DISCORD_WEBHOOK_URL`) works
the same until the next deploy with the GitHub secret replaces it.

## Deploying

`.github/workflows/demo-deploy.yml` deploys on demo changes to `main`, on
each published release, after each image publish from `main` (nightly), and
on demand. When `images-publish.yml` already pushed the demo image for the
commit (`ghcr.io/<owner>/bookclerk-demo:sha-<12 hex>`), the deploy verifies
its build provenance and deploys it in a few minutes; otherwise it builds
the image itself, which takes about 15 minutes. A run after a publish or a
release stops early when the live demo already runs that commit (and an
earlier run for it succeeded) or a newer one.

Once a day the same workflow keeps the seed current. The baked library's
store records and Discover shelves are cached for a day, and a container
that boots from an older template fetches them again, so its first pages
are slow. When the run after the nightly publish finds the live demo
already running the published commit, and no run in the last 12 hours
baked a seed, it re-bakes only the seed on that commit's verified published
image (`packaging/demo/Dockerfile.refresh`) and redeploys the same commit.
This takes a few minutes and never moves the demo to newer code. A manual
run with **refresh** checked re-bakes the live commit's seed at once.

It needs the repository
secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`; the token's
permissions are listed in
[`docs/contributing/automation.md`](../../docs/contributing/automation.md#cloudflare-worker-deploys). The workflow makes
the Worker secrets itself:

| Secret | Source |
| --- | --- |
| `TURNSTILE_SITE_KEY`, `TURNSTILE_SECRET` | The `bookclerk-demo` Turnstile widget, created on the first deploy (`scripts/worker-secrets.ts`) |
| `SESSION_KEY` | Random, generated once; keyed hashes of session tokens and IPs |

With the `DOMAIN` variable set the demo is served on `demo.<DOMAIN>` and the
banner links to `https://<DOMAIN>`. Without it (a fork) the demo is served on
the account's workers.dev subdomain, recorded in the `DEMO_URL` variable.

The deploy smoke checks `/_demo/health`, the launch page and that the API
refuses a request without a session. It cannot start a session, since that
needs a Turnstile answer from a person.

## Tests

```bash
npm ci
npm run typecheck
npm test
```

The Worker, its deploy script and the tests are strict TypeScript. Wrangler
bundles the `.ts` sources and Node (26 in CI, 22.18 or newer) runs
`scripts/worker-secrets.ts` by stripping types, so nothing is compiled.
`npm test` runs Vitest (`vitest.config.ts`): the Worker's tests run inside
the Workers runtime through `@cloudflare/vitest-plugin`, on the Worker's
compatibility date and against real D1 databases with `migrations/`
applied, and the tests of the page scripts run in Node. `npm run coverage`
adds a V8 coverage report.

`test/launch-browser.test.ts` opens the launch page in a real Chrome (the
installed one, or the binary `CHROME_PATH` names) and checks that the
check widget comes back after its frame is lost or the page returns from
the background. It answers every request from the repository, with a
stand-in for the widget's script, so it reaches no other host.
`DEMO_TEST_TURNSTILE=live npx vitest run --project browser` runs the same
tests against the real script with Cloudflare's always-passing test key.

`npm run typecheck` checks everything with the Workers and Node types
(`tsconfig.json`) and the Worker's sources again with the Workers types only
(`tsconfig.worker.json`). The scripts under `public/_demo/` are browser
scripts the Worker serves, not Worker code, and stay JavaScript. The fonts
under `public/_demo/fonts/` and `public/_demo/mark.svg` are copies of the
website's fonts and the app's mark, the icons (`favicon.ico`,
`favicon-32x32.png`, `apple-touch-icon.png`) are copies of the app's, and
`demo.css` repeats the website's metric-matched fallback fonts so the launch
page does not shift when the web fonts arrive; a test fails when a copy
drifts.

`test/inputs.fuzz.test.ts` replays the seed corpora under `corpus/` and
fuzzes every input boundary against independent oracles (see
[`docs/contributing/fuzzing.md`](../../docs/contributing/fuzzing.md)). `test/routes.test.ts` checks the
route table against the OpenAPI document. CI runs these as `demo_test`.

`package.json` overrides `undici` (a development dependency through
wrangler's `miniflare`, which pins 7.29.1) to 7.30.1 for GHSA-xjj6-f33q-929c,
GHSA-4qv8-2p9j-2685 and GHSA-f72v-6w45-q472. Drop the override once wrangler
ships a `miniflare` with the fix.
