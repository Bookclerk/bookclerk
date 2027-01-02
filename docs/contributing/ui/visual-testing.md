# Visual and accessibility testing

CI checks every web page Bookclerk ships for layout changes and
accessibility problems: the web app's pages and components, the website
(`tools/site`) and the diagnostics collector's pages
(`tools/diagnostics-collector`). It also checks the bot's Discord replies. CI opens every Storybook story, every web
app page and every Worker page in a browser, checks it with axe-core, and
compares a screenshot with an approved baseline image. It also fails when a
web app component never appears in any of them.

Nothing here ships in the app or the Workers. Storybook, Playwright, the
stories, the sample API answers and the Workers' local page servers are
development tools, and `vite build` never imports a story, so `ui/dist` is
unchanged.

## What runs

For every story in the static Storybook build, the check:

1. Opens the story at two viewports: `desktop` (1280 × 800) and `phone`
   (390 × 844).
2. Renders it in light and in dark, the same `html.dark` switch the app
   uses.
3. Runs axe-core against the story with the WCAG 2.2 A and AA rules. Any
   violation fails the check.
4. Takes a screenshot of the story's own box and compares it with the
   baseline of the same name. Any changed pixel fails the check, apart
   from Playwright's small per-pixel colour threshold.

The story list comes from the build's `index.json`, so a new story is
checked without any other change. A story tagged `skip-visual` is left out.

## Website and collector pages

`ui/visual/workers.spec.ts` checks the pages the two Cloudflare Workers
serve, in the same run and at the same viewports. Each page is opened in
light and in dark (both follow `prefers-color-scheme`), must answer with its
expected status, passes the same axe-core rules, and is compared with a
baseline of its whole length, named `<worker>--<page>--<theme>.png`.

- **Website**: `tools/site/audit/serve.ts` serves the built site through its
  real Worker under `wrangler dev`, as the [website audit](../automation.md#website-checks)
  does. The pages are `VISUAL_PAGES` in `tools/site/audit/pages.ts`: the
  home, download, developers, principles, privacy and security pages, the 404 and
  docs-unavailable pages, and one docs page. That docs page is the fixture
  `tools/site/audit/visual-docs/layout.md`, which holds one of each kind of
  docs block. Real docs pages aren't screenshotted, because their words
  change far more often than their layout. CI builds the site from a fixed
  commit and date, and the homepage's catalog sample is fixed, so nothing
  but the layout changes the images.
- **Collector**: `tools/diagnostics-collector/visual/serve.ts` renders every
  page template in `dashboard/pages.ts` from fixed sample data and a fixed
  clock, with the dashboard's static files. No database, GitHub App or
  session is involved. The pages are `VISUAL_PAGES` in
  `tools/diagnostics-collector/visual/pages.ts`; the server refuses to
  start when that list and its renderers disagree.

Each Worker also lists its building blocks beside its pages, as
`VISUAL_COMPONENTS` in the same file: the website's header, footer, hero,
buttons, cards, callouts, code blocks and tables, and the collector's
header, stat cards, charts, tables, forms and event log. Each one is taken
from a page that shows it (the first element matching its CSS selector),
checked with axe-core on its own and compared with a screenshot of just
that element, named `<worker>--component--<name>--<theme>.png`. A change to
one building block then shows up as its own small image beside the full
pages.

Before a building block is captured, `workers.spec.ts` sets the website's
sticky header to `position: static` on the element itself, so the header
stays in the page flow. Otherwise a block taller than the viewport, such
as the hero on a phone, is drawn with the header pinned over part of it,
wherever Playwright scrolled to. The site's CSP refuses injected
stylesheets, and Playwright's `stylePath` option is one, so it has no
effect on the site's pages.

A new collector page template gets a sample render in `visual/serve.ts`
and an entry in `visual/pages.ts`. A new website page gets an entry in
`audit/pages.ts`. A new building block gets a `VISUAL_COMPONENTS` entry.

## Discord replies

`ui/visual/discord.spec.ts` runs the bot's response builders against
synthetic data. It checks the resulting messages, menus, forms, polls
and autocomplete suggestions on desktop and phone in both themes.
Screenshots group related cases under `discord--<group>--<theme>.png`.
The small heading above each message identifies the case and the
intended audience. It isn't part of the Discord response.

The gallery is an offline simulation. Menus and disclosures are open
to expose their contents. Cover art uses generated tiles. The radar
charts use the same PNG renderer as the bot. No links or secrets are
needed. The browser rejects external requests. Discord controls its
own fonts, line wrapping, permissions and delivery. Keep the signed
interaction tests for those message and permission decisions.

Run `npm run test:discord` from `ui/` to check just these pictures.
For a first local recording, append `-- --update-snapshots=all`.
The shortcut uses the normal Playwright projects and needs no web
servers. Local recordings do not approve a CI baseline.

Add scenarios under `tools/discord/test-support/gallery-*.ts`. Use
the production builder and a unique case ID. A command needs at least
one reply. Include both audiences when it accepts `private`. Fixed
notices in `TEXT` and `CLUB_TEXT` are included automatically. For a
new layout, extend `discord-render.ts` to handle its component types.
The checks reject unknown shapes, missing commands, duplicate IDs,
empty replies, horizontal overflow and accessibility violations.

The Node fixture process checks V8 function coverage while generating
the gallery. A new exported response builder in `render.ts` or a
`render-*.ts` module needs a sample that calls it. The same applies
to the listed podcast, wire and radar entry points. Explicit cases
in `gallery.test.ts` guard important variants within one builder.
This checks representative states. Variable content and every possible
combination of options still need focused tests and fuzzing.

## Web app pages

`ui/visual/app.spec.ts` opens the web app itself, built without
minification (`npm run build:visual`, into `ui/visual-dist/`), at the same
viewports and in light and dark. No daemon runs behind it:

- Every `/api/` request is answered from a small sample library in
  `ui/visual/app/fixtures.ts`: public-domain books on two storefronts, an
  Owner, two patrons, a branch and a few plugins, seen at a fixed time, so
  relative dates read the same on every run. Covers and store icons are
  generated plain tiles; no store artwork is used.
- Each JSON answer, an error answer included, is checked against the
  response the daemon's OpenAPI document (`crates/bookclerkd/openapi.json`)
  gives for its status, by `ui/visual/app/openapi.ts`. A request the samples
  don't answer, a path or status the document doesn't list, or an answer the
  document doesn't allow fails the test and is named, so the samples can't
  drift from the real API.
- Before axe-core and the screenshot, the test waits until no API request
  has started for half a second, so a tab or dialog that loads its data
  after opening is shown with it.
- The live-updates socket is held open without messages.
- Plugins are loaded from a folder, so their keys are paths. The test fails
  when a page shows a [plugin key](README.md#plugin-names).

The pages are `PAGES` in `app.spec.ts`: sign-in, Discover, Library,
Wishlist, Accounts, Status, the four Observability tabs (Explore with custom data points too) and every Settings
page, plus dialogs and states
that open from a page (book details, the player, plugin consent, adding a
branch) or appear only in some states (a fresh install's welcome screen, a
required second factor, the join and library card pages). A page that needs
a different library names a scenario from `SCENARIOS` in `fixtures.ts`,
which answers a few requests differently. Each page is checked with
axe-core and compared with a screenshot named `app--<page>--<theme>.png`.

The sample Owner and operator are not elevated, so most pages show no
elevation banner. The `elevated` scenario signs the Owner in elevated to
the operator, and only `settings-account-elevated` uses it.

At the `phone` viewport, the screenshot is what the phone's screen shows.
The app scrolls inside its layout, so when a page has more below, the test
also grows the viewport until the page's own scrolling area shows
everything, checks the grown page with axe-core again and records it as
`app--<page>--full--<theme>.png`: the whole page as if scrolled through,
with anything pinned to the bottom of the screen below it. A page that fits
the screen has no full-page screenshot.

The main pages, and one page of each kind of layout, are also shot at
3440 × 1440 and on a phone held sideways (844 × 390), in light only so the
check stays quick. `SIZED_PAGES` names them. Their screenshots are in the
`desktop` folder with `--wide` or `--sideways` in the name.

Two more tests in the same file check window sizes without a
screenshot. They check that the main pages use the whole window with the
right menu at 3440 × 1440, 844 × 390, 667 × 375 and 320 × 640, and that text and covers
grow in a very wide window.

A new page, or a state a page shows only sometimes, gets a `PAGES` entry,
with a scenario when the default samples don't produce it.

## Coverage

The recording run in CI sets `VISUAL_COVERAGE_CHECK=1`. The suite then
notes which web app components put something on the page in each story and
app page, using a stand-in for the React DevTools hook (`ui/visual/coverage.ts`).
A dialog that is mounted but closed draws nothing and doesn't count. When the
run ends, `ui/visual/coverage-check.ts` fails it if any component exported
from a module under `ui/src/components/` never rendered, and names each one.
It reads exports declared inline (`export function Name`) and in export lists
(`export { Name }`); `coverage-check.spec.ts` checks that reading.

The builds the suite opens keep function names (they aren't minified), so a
component is known by its name.

To cover a new component, open it from an app page (add a `PAGES` entry or
a scenario), or write a story when no page in a browser reaches it (the
desktop window's own first-run step, say). Remove a component nothing uses
rather than covering it.

## Write a story

Put the stories next to the component, in `<Component>.stories.tsx`:

```tsx
import type { Meta, StoryObj } from "@storybook/react-vite";
import { StarRating } from "./StarRating";

const meta = {
  title: "Library/StarRating",
  component: StarRating,
  args: { value: 4 },
} satisfies Meta<typeof StarRating>;

export default meta;

/** A story of {@link StarRating}. */
type Story = StoryObj<typeof meta>;

/** A fractional rating, with the last star clipped. */
export const Fractional: Story = { args: { value: 3.6 } };
```

- Cover each state that looks different: variants, empty, error, disabled
  and long text.
- Give stories fixed data. A story must not read the clock, call the API
  or load a remote image, or its screenshot changes from run to run.
- Don't let a story read the page's own address either. Storybook serves
  every story from `/iframe.html`, so pass a page such as `NotFoundPage`
  the path to show.
- Render the component as the app lays it out, not a layout made up for
  the story. A component that reads shared app state (the page's player,
  say) exports a view that takes that state as props, such as
  `MiniPlayer`, and the story renders the view.
- A whole page uses `parameters: { layout: "fullscreen" }`, which gives it
  the viewport's height as the app's `#root` does.
- Give a form control a label in the story, as the app does. axe-core
  fails an input with no accessible name.

## Run it locally

From `ui/`:

```bash
npm ci
npm run storybook                 # browse the stories at http://127.0.0.1:6006
npm run storybook:build           # the static build the checks use
npm run build:visual              # the unminified app build the app pages use
npx playwright install chromium   # once per Playwright version
npm run test:visual -- --update-snapshots=all
```

The last command records screenshots into `ui/visual/baselines/` and fails
on any axe-core violation. That folder is ignored by git.

The run also starts the Workers' page servers, so install and build them
first:

```bash
(cd ../tools/site && npm ci && SITE_COMMIT=0000000 SITE_BUILT_ON=2026-01-01 npm run build)
(cd ../tools/diagnostics-collector && npm ci)
```

Add `app`, `workers` or `stories` after `--` to run only one of the specs.
To compare two recorded sets, say from before and after a change:

```bash
VISUAL_RECORDED_DIR=/tmp/after VISUAL_BASELINES_DIR=/tmp/before npm run compare:visual
```

Set `VISUAL_COVERAGE_CHECK=1` on a run of all of them to check coverage as
CI does, and `VISUAL_COVERAGE_REPORT=1` as well to list every component and
whether it rendered.

> [!IMPORTANT]
> Local screenshots are for looking, never for committing as baselines.
> Fonts, anti-aliasing and the browser build differ between machines.
> Baselines only come from the CI image.

`VISUAL_CHROMIUM_PATH` points the checks at another Chromium build, for
a host whose preinstalled browser isn't the one Playwright downloads.

## The CI job

The `UI visual and accessibility` job (`ui_visual` check) runs when a file
under `ui/`, `tools/site/`, `tools/diagnostics-collector/` or
`assets/brand/` changes, or `SECURITY.md` (the website's security page), or
the daemon's OpenAPI document (`crates/bookclerkd/openapi.json`, which the
app pages' samples are checked against), and in the full suite. Any other
change to the host that serves the app doesn't select it, and neither does
a change under `docs/`, because neither changes what the checks render.
Like the other jobs outside `check` and `test`, it is
[deferred on a draft](../ci.md#draft-pull-requests). It runs on ready pull
requests and in the merge queue.

It runs inside the pinned Playwright image
(`mcr.microsoft.com/playwright:v<version>-noble`, pinned by digest), so every
run renders with the same browser, fonts and system libraries. The job
installs Python 3.12 with `actions/setup-python` for the plan and baseline
scripts rather than rely on the image for it: from Playwright 1.66 the image
installs Node.js from the release tarball, which pulls no Python in. The image's
version must match `@playwright/test` in `ui/package.json`. When they
differ, Playwright can't find its browser and the job fails. So Playwright
is pinned in [`.tool-versions`](../ci.md#tool-versions): the daily tool
versions bump moves the image's tag and digest (in `ci.yml` and
`visual-recheck.yml`), `@playwright/test`, the `playwright-core` override
and the lockfile in one pull request, and Dependabot leaves both packages
alone. `scripts/tests/test_dev_env.py` fails when any of them disagree. A
new browser can render some screenshots differently; approve those in the
visual comment as usual.

Each run opens every page once to record a full set of screenshots, then,
once any are approved, compares the recorded images with them
([How CI compares](#how-ci-compares)). The job uploads a `ui-visual` artifact:
`baselines/` holds the recorded set, `record/` and `compare/` the HTML
reports and Playwright's JSON report (`results.json`), with the expected,
actual and diff image of each mismatch, and `compared.lock` the lock the
comparison used.

> [!NOTE]
> While `ui/visual/baselines.lock` lists no screenshots, the job only
> records. The accessibility checks still fail the run.

## Baselines

Baseline images do not live in this repository, because years of changed
PNGs would make every clone much larger. They live in a separate public
repository, `Bookclerk/bookclerk-visual-baselines`, in the same way the
built docs live in `Bookclerk/bookclerk-docs`.

### Layout

- Each proposed set is one commit in the baselines repository holding the
  screenshots it adds or changes, with one folder per viewport:
  `desktop/<id>--<theme>.png` and `phone/<id>--<theme>.png`, where the id
  is a story id, `app--<page>` (or `app--<page>--full` for a phone page's
  full length), or a Worker page or building block. Its
  message lists every change with one `Change: <added|changed|removed>
  <path>` line.
- `ui/visual/baselines.lock` in this repository has one entry per
  screenshot: its path and the set commit that holds its approved image.
  So every Bookclerk commit, including a release tag, pins the exact images
  it was approved with. Entries are sorted, with a blank line between
  them, so pull requests that approve different screenshots merge without
  conflicts.
- `pending/pr-<number>` holds the set a pull request proposes;
  `approved/<commit>` tags keep every approved set.

### How CI compares

The `ui-visual` job runs `scripts/visual_baselines.py assemble`, which
first checks that every commit the lock names carries an
`approved/<commit>` tag. Only the approval workflow creates those tags, so
a lock that names a pending set, copied by hand, fails the job instead of
skipping the approval. It then fetches those commits from the baselines
repository and writes each screenshot's image into one folder. The
repository is public, so this needs no token and works the same on a pull
request from a fork. It sets `CI_VISUAL_BASELINES` to that folder, and the
check compares after recording.

The comparison (`npm run compare:visual`, `ui/visual/compare.check.ts`)
reads the images the recording run wrote and opens no page again. It has one
test per recorded image, so none can be left out, and it fails when a
viewport recorded nothing. It uses the comparer behind Playwright's
`toHaveScreenshot`, with the limit `ui/visual/playwright.config.ts` sets; a
limit set on a single `toHaveScreenshot` call has no effect on it. The
recording run already waits until two screenshots in a row are the same.
The axe-core and behaviour tests run in the recording run only.

The `Visual baselines` workflow compares against the same lock CI used:
the one in the pull request merged into its base branch. A pull request
that leaves the lock alone is compared with the base branch's approved
images, so it only gets a comment when its own change alters a screenshot.
Without a merge ref (the pull request conflicts with its base), the base
branch's lock stands in, with the head's entries over it, so screenshots
approved on the pull request stay approved and a branch started before
the first approval isn't shown every image as new. Merging the base branch
in still gives the exact comparison, and lets CI run on the merged code.
Like CI, the workflow ignores entries whose commit has no `approved` tag,
so those screenshots need approval.

The pinned browser doesn't always anti-alias edges the same way twice, so
a recording can differ in bytes from its approved image while looking the
same. The comparison allows for that with Playwright's per-pixel colour
threshold. When the comparison ran to the end (its `results.json` has no
errors) against the same lock the workflow reads, and every failed test
left a failed screenshot, an image whose bytes differ only counts as
changed if the comparison failed it. Otherwise, such as when a test failed
before its screenshot, every difference in bytes counts.

### How a pull request changes them

A pull request that changes how a component looks fails `ui-visual` until
its new screenshots are approved. The `Visual baselines` workflow
(`.github/workflows/visual-baselines.yml`) handles the rest:

1. When CI finishes, the workflow reads the run's recorded set. If it
   differs from the approved images CI compared with, it pushes the added
   and changed images, with the list of changes in the commit message, to
   `pending/pr-<number>` and posts one comment on the pull request. The
   comment opens with how many screenshots are changed, new and removed,
   and the approval checkbox. Below that, the screens of each category sit
   in collapsed sections of up to ten. A screen is one page or component,
   with its desktop and phone images in light and dark together: changed
   screens show the approved image beside the proposed one, new ones only
   the proposed image and removed ones only the approved image. Select an
   image to open it at full size. A full-page phone screenshot is a "full
   page" link under its screen's image, so tall pages don't stretch the
   table. When a set is too large for one GitHub comment (65,536
   characters), the comment says how many screens are left. They follow, in
   collapsed sections too, in comments headed "Visual changes, continued",
   which the workflow edits, adds or deletes along with the main comment.
   The workflow then
   requests a review from the `visual-reviewers` team, so its members are
   notified.
2. An approver ticks the checkbox. Ticking needs write access, so a visual
   reviewer without it replies `@bookclerk approve-visuals <set>` instead,
   the same form as the other bot commands. `<set>` is the first 12
   characters of the set's commit, and the comment shows the whole line to
   copy. A reply that names no set, or another one than the comment now
   shows, approves nothing, so nobody approves screenshots that appeared
   after they looked. The workflow adds an eyes reaction
   to the ticked comment or the reply as soon as it starts, which can take
   a few minutes when every runner is busy. A reply also gets a rocket
   reaction and an answer that mentions the approver once the approval
   lands, or a confused reaction and the reason when it doesn't.
3. The workflow checks the approver, that the pull request is open, and
   that the set is the one `pending/pr-<number>` holds, because anyone with
   write access can edit the comment. It then tags the set `approved/<commit>` and, in the lock on the pull
   request's branch, points the screenshots the set adds or changes at it
   and drops the ones it removes, leaving every other entry alone. It
   commits that through the API, so GitHub signs the commit. For a fork,
   the comment tells the author which entries to change.
4. The next run compares against the new images and passes. The approval
   commit changes only the lock, so CI runs just the visual checks again
   and carries every other result over from the run before it, and the
   other workflows do the same (see
   [Visual approval commits](../ci.md#visual-approval-commits)).

A tick from anyone else is undone with the reason. The approval is of the
images the comment shows, not of a commit, so a push after the comment
doesn't void it. Later runs compare with the approved set, so screenshots
that haven't changed since stay approved. Ones that changed need approval
again, in a new comment; the approved comment stays as the record. Until a
comment is approved, a run that records different images updates it in
place, and a run that records the same images leaves it alone.

Because the pull request carries its own lock, the merge queue checks each
pull request against its own approved images. Two pull requests that
approve different screenshots change different lock entries, so both merge
cleanly, and neither needs approving again when the other lands. They
conflict only when both change the same screenshot, or add new
screenshots that sort next to each other. Merging the base branch in
resolves that: keep both sides' entries, and for a screenshot both changed,
keep only the base branch's entry. CI then compares with the base branch's
image and the comment asks for approval again.

### Rechecks after main moves

Each pull request's check compares it with main as main was when the check
ran. Two pull requests can each pass and still draw something nobody
approved once both land, for example when one adds a page and the other
changes a component on it. The merge group then fails on the screenshots
of the combination. The `Visual recheck` workflow
(`.github/workflows/visual-recheck.yml`) catches this before the queue:

1. After each push to main, it asks CI's planner whether the visual checks
   see anything the push changed. If not, it stops.
2. It picks the open pull requests into main that are ready, have
   auto-merge on and change something the visual checks see. It waits for
   GitHub to rebuild each one's merge commit on the new main commit, and
   leaves out pull requests that conflict with it. It also leaves out one
   that pins another Playwright release than main: the recheck runs in
   main's image, which lacks that release's browsers, while the pull
   request's own CI and the merge queue use the image it pins. At most 20
   are picked, lowest numbers first.
3. For each one, it runs the same steps as CI's `ui-visual` job on that
   merge commit, four at a time.
4. The `Visual baselines` workflow then proposes what differs on each pull
   request, the same way as for a CI run, as long as the pull request is
   still open, at the same head and has auto-merge on. Approving the
   comment commits the lock change, so the pull request runs the visual
   checks again before it reaches the queue and carries its other results
   over (see [Visual approval commits](../ci.md#visual-approval-commits)).

> [!NOTE]
> A pull request queued behind another one that hasn't landed yet is
> compared with main without it. If the two clash, the merge group still
> fails, and the recheck that runs when the first one lands proposes the
> fix on the second.

Rechecks take turns. Once a newer commit lands on main, an older recheck
starts no further pull request and ends successfully, and the newest
commit's run does the work. No recheck is cancelled, because GitHub shows
a cancelled run as a failed commit. The workflow's result is not a
required check, so a recheck that finds differences never blocks a pull
request by itself.

> [!NOTE]
> A run looks only at what its own push changed. When a push that changes
> no screens overtakes one that does, neither rechecks, and the merge
> group is what still catches a clash. Start `visual-recheck.yml` by hand
> to recheck every queued pull request sooner.

### Who can approve

- Anyone with the admin or maintain role on this repository.
- Any active member of the `visual-reviewers` organization team. The team
  grants nothing else, so it can hold a designer without code access.

### Safety

The workflow runs from the default branch through `workflow_run` and
`issue_comment`, and never checks out or runs pull request code. The
recorded set comes from a run of the pull request's own code, so it is
untrusted. `scripts/visual_baselines.py` accepts only PNG files with the
expected names, folders and sizes, and only a comment edit that ticks the
box and changes nothing else. Line endings don't count as a change: a
tick saved from the browser comes back with CRLF line endings (see
[Fuzzing](../fuzzing.md#visual-baselines-python)).

The recheck works the same way. Its first job runs main's code only and
uploads the list of pull requests, head commits and merge commits before
any job that runs pull request code starts. The bot reads that list
strictly (`parse_targets`). The other jobs of the run could upload an
artifact under any name, so the bot also asks GitHub when each artifact was
made. It takes the list only if the first job's upload step made it, and a
pull request's screenshots only if that pull request's own job did
(`uploaded_by`). That narrows a swap to the seconds around the upload
rather than ruling it out. A swapped set still can't slip in: the approver
sees the images it holds, and the pull request's own CI compares what it
draws with them. The jobs that build and screenshot a
merge commit have a read-only token and no secrets, like the CI jobs of a
pull request. The recheck runs on `main`, where a job could otherwise save
[caches that later runs restore](../ci.md#who-may-write-the-cache), so the
workflow has no cache at all. Only pull requests a maintainer queued are rechecked,
because turning on auto-merge needs write access, and every proposal
still needs approval.

The `ui-visual` job holds no secrets. The workflow's App tokens are
narrowed per step: Contents on the baselines repository alone for sets and
tags, and Pull requests, Contents and organization Members (read) on this
repository for the comment, the review request, the lock and the team
check.

### Setup

Before the first approval, an organization owner:

1. Creates the public repository `Bookclerk/bookclerk-visual-baselines`
   with two rulesets, each with the automation App as its only bypass
   actor (bypass mode **Always**):
   - **All branches**: restrict creations, updates and deletions, and
     block force pushes. Only the App writes the `pending/pr-<number>`
     branches.
   - **All tags**: the same rules. Only the App creates `approved/*`
     tags, and it never moves or deletes one.

   The App never deletes a ref, so these rules cost the workflow nothing.
2. Installs the automation App on it with Contents read and write.
3. Grants the App the organization Members (read) permission.
4. Creates the `visual-reviewers` team, adds the approvers, and gives the
   team Read access to this repository. GitHub only accepts a review
   request for a team that can see the repository; Read grants no code
   write.

A new repository's lock lists no screenshots until the first set is
approved. Until then every pull request that touches `ui/` is compared
with nothing and its comment shows every screenshot as new. Approving one
of them and merging it fills the lock on the default branch, and later
pull requests are compared with those images.

### Keeping the repository small

- Screenshots cover each story's or building block's own box, not the whole
  viewport, so most images are a few kilobytes. The first sets average about 22 KB per image.
- A proposed set holds only the screenshots it adds or changes, so an
  approval stores just the images that changed.
- Only sets that an `approved/*` tag points at need to be kept. Pending
  refs are overwritten on each proposal, so a pull request that never
  merges leaves at most one pending set behind.

## Next steps

- [Web UI development](README.md): run the app and the desktop window.
- [Continuous integration](../ci.md): how CI selects and runs the jobs.
