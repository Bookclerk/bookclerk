# Repository automation

This page explains the automation App and the workflows around the main CI
run: dependency updates, security advisories, docs publishing, the website
checks and the Cloudflare Worker deploys.

The website checks also run on pull requests that change the site. The
planner, its jobs and `CI Gate` are in [Continuous integration](ci.md).

## Dependabot auto-merge

`.github/workflows/dependabot-auto-merge.yml` runs when a Dependabot pull
request opens or updates. It approves the pull request and turns on GitHub
auto-merge (squash) **for that pull request only**.

GitHub then merges it, or adds it to the merge queue when one is required,
once `CI Gate` and `PR scan / osv-scan` pass. Failing pull requests stay
open for a human.

Major bumps are included on purpose: CI is what keeps a breaking update
out, so a major that passes every check merges like any other.

To keep one Dependabot pull request out of auto-merge, add the `hold`
label and turn its auto-merge off. Without the label the workflow
approves it and turns auto-merge back on whenever Dependabot rebases it.
A run that was already past its label check when you added the label can
still arm it, so check again once that run finishes.

The repository-level **Allow auto-merge** setting only makes the
per-pull-request "Enable auto-merge" button and API available. It never
merges a pull request on its own, so human pull requests merge exactly as
before unless someone opts one in.

The workflow must run while checks are still pending, because GitHub rejects
enabling auto-merge on a pull request that is already mergeable. To retry a
Dependabot pull request (for example, after adding the secrets), comment
`@dependabot rebase`.

### What Dependabot updates

Version updates (`.github/dependabot.yml`, weekly, with a 7-day cooldown)
cover every lockfile of a shipped artifact or its build:

- Cargo at the workspace root and in `fuzz/`, which is a workspace of its
  own;
- npm in `ui/`, `packages/plugin-sdk`, the Workers under `tools/`
  (`diagnostics-collector`, `demo` and `site`), the small tool directories
  (`tools/site/audit`, `tools/lint` and `tools/codecov`) and the
  first-party workerd guests under `crates/bookclerk-plugins/optional/`;
- uv in `packages/plugin-sdk-python`;
- GitHub Actions;
- the digest-pinned base images of every Dockerfile.

Tool versions that several workflows, images and scripts share live in
[`.tool-versions`](ci.md#tool-versions) instead. Dependabot leaves the uv
image, Node.js majors, and `@playwright/test` and `playwright-core` in `ui/`
alone; the [tool versions bump](ci.md#tool-versions) moves uv, cargo-nextest,
Rust and Playwright, and a Node.js major moves by hand. Dependabot still updates the `node` image's
digest within the pinned major.

#### Grouping

Each Dependabot pull request takes a full suite in the merge queue, and
bumps that edit the same lockfile conflict with each other as they land.
So every update is grouped, and a week brings at most these pull requests:

| Day | Pull request | What it holds |
| --- | --- | --- |
| Monday | `cargo-minor-patch` | Minor and patch releases in both Cargo lockfiles |
| Monday | `cargo-major` | Major releases in both Cargo lockfiles, where a 0.x minor (0.8 to 0.9) counts as a major |
| Monday | `capnp` | A new `capnp` line: `capnp`, `capnp-rpc`, `capnpc` and `capnp-futures` share a version, and their patch releases ride in `cargo-minor-patch` |
| Monday | `base-images` | Every base image digest, in all Dockerfiles at once |
| Wednesday | `npm-tooling` | Every update type in the Workers, the workerd guests, the small tool directories and the TypeScript plugin SDK |
| Wednesday | `typedoc` | Every update type in TypeDoc's packages, `packages/plugin-sdk/typedoc` and `ui/typedoc` |
| Wednesday | `python-sdk` | Every update type in the Python plugin SDK's `uv.lock` |
| Wednesday | `github-actions` | Every update type in the workflows' and actions' pins |
| Wednesday | `notifier-email-bundle` | The email notifier's dependencies |
| Thursday | `ui-minor-patch` | Minor and patch releases in `ui/` |
| Thursday | `ui-major` | Major releases in `ui/` |

Each of the Wednesday groups takes every update type, for two reasons:

- Packages that have to move together land together. In the Workers,
  wrangler, `@cloudflare/vitest-plugin` and `@cloudflare/workers-types`
  move in all three lockfiles at once, and `@vitest/coverage-v8` accepts
  only the vitest release it shipped with. A vitest-only group still let
  the two arrive in separate pull requests that each failed `npm ci`.
- A re-tagged action release changes only the pinned commit. That is not a
  minor or patch update, so a minor and patch group left each such action
  in a pull request of its own.

Each ecosystem has its own group rather than one multi-ecosystem group.
Dependabot ignores `@dependabot rebase` and `@dependabot recreate` on a
multi-ecosystem pull request. So when one conflicted with `main` after a
merge-queue drop, Dependabot never rebased it and auto-merge never queued
it again (#1844). A grouped pull request of a single ecosystem is rebased
by Dependabot itself.

Dependabot leaves `typescript` alone in every directory that follows the
`typescript` pin in `.tool-versions`, which `tool-versions-bump.yml` moves
in all of them at once (see [Tool versions](ci.md#tool-versions)). The one
exception is TypeDoc's own packages, `packages/plugin-sdk/typedoc` and
`ui/typedoc`, where Dependabot updates TypeScript but ignores TypeScript 7.
TypeDoc drives the TypeScript compiler API and accepts TypeScript 6.0 at
most, so a TypeScript 7 bump there fails `npm ci` and held back the whole
group it came in (#1772, #1808). Lift that ignore once TypeDoc accepts
TypeScript 7.

The email notifier has its own pull request because its `modules/index.js`
bundles React and React Email with esbuild. An update there usually needs
that file rebuilt, and it shouldn't hold back the `npm-tooling` round. The
rebuild is [automatic](#email-notifier-bundle).

Majors are grouped too. When one of them breaks the build, fix it on that
pull request, or add the `hold` label and turn its auto-merge off.
Dependency bump pull requests run the Windows and macOS legs too, not only
the merge queue (see [Platform legs](ci.md#platform-legs-in-the-merge-queue)),
so a major that breaks only those platforms fails on its pull request
instead of ejecting the groups queued with it.

`scripts/tests/test_dev_env.py` checks that every entry is grouped, that no
entry joins a multi-ecosystem group, that every lockfile outside
`examples/` is covered, and that the vitest packages and the action pins
share a group.

`examples/` lockfiles are left out, because they are reference plugins and
never packaged. The full OSV scan still reports them.

The Python SDK has no runtime dependencies. Its `uv.lock` pins the `dev`
and `docs` extras that the `python_sdk` check and
`generate-api-docs.sh --python` install, so OSV scans them, and a runtime
dependency added later is scanned from the start.

- The install is `uv sync --locked --no-install-project`, which fails when
  the lockfile is out of date with `pyproject.toml`.
- The SDK is imported from `src/` rather than built, so its unlocked build
  backend never runs.
- [Docs publishing](#docs-publishing) reads the SDK's source with the
  standard library and installs nothing.

After changing `pyproject.toml` dependencies, run this in
`packages/plugin-sdk-python`:

```sh
uv lock
```

### Email notifier bundle

`.github/workflows/dependabot-notifier-bundle.yml` runs when Dependabot
opens or updates the `notifier-email-bundle` pull request. It rebuilds
`modules/index.js`, and `third-party-licenses.json`, which lists the packages
in it, from the updated packages and commits both to that pull request, so the
modules drift check passes and auto-merge can land it.

- The job that installs and runs the updated packages has a read-only token
  and no secrets. A second job, which runs none of that code, commits the
  files with the App token and the same two Dependabot secrets as auto-merge.
- CI rebuilds the bundle again and compares it, so the pull request can't
  merge a bundle that its sources don't produce.
- The commit message carries `[dependabot skip]`, which lets Dependabot
  rebase over the commit. The rebase then starts a new rebuild.
- If the build fails, or changes more than those two files, the workflow
  fails and commits nothing. Fix the update by hand on the pull request.

### Which updates merge

Every update type merges, and the workflow never reads which packages a pull
request updates. Dependabot puts that list at the end of its commit message,
and GitHub cuts a commit message at 65,535 characters. A group that spans
many directories can lose the list, and an action that depends on it then
fails without turning auto-merge on (#2048). To leave an update for a
person, use the `hold` label, or an `ignore` rule in `.github/dependabot.yml`.

### Setup

1. In **Settings → General → Pull Requests**, enable **Allow auto-merge**.
2. Create a GitHub App with repository permissions **Contents: read and
   write**, **Pull requests: read and write** and **Workflows: read and
   write** (GitHub refuses to let an App turn on auto-merge for a pull
   request that edits `.github/workflows/`), and no webhook. Install
   it on this repository only. Transferring the repository doesn't
   transfer the App: if the organization should own it, transfer the App
   separately.
3. Add two **Dependabot** secrets (**Settings → Secrets and variables →
   Dependabot**), because Dependabot-triggered runs don't receive Actions
   secrets:
   - `DEPENDABOT_MERGE_APP_CLIENT_ID`: the App's client ID.
   - `DEPENDABOT_MERGE_APP_KEY`: a private key generated for the App.

The App token matters. Merges and queue entries attributed to
`GITHUB_TOKEN` don't start new workflow runs, so `push` CI on `main`, the
OSV SARIF upload and the `merge_group` checks would be skipped. The App can
also approve pull requests without the "Allow GitHub Actions to create and
approve pull requests" setting.

### Pull requests that fall behind `main`

`Protect Main` requires the merge queue, and the queue builds every group on
top of the current `main`. A green Dependabot pull request that has fallen
behind `main` therefore enters the queue without a rebase, and the queue's
full suite checks it against the latest code. Dependabot still rebases a
pull request on its own when it conflicts or when its next check finds a
newer version of the update; comment `@dependabot rebase` to force one
sooner.

## Automation App

Scheduled workflows that open pull requests or file issues use the same
GitHub App as [Dependabot auto-merge](#dependabot-auto-merge), not
`GITHUB_TOKEN`:

- The organization doesn't allow GitHub Actions to create or approve pull
  requests, so `GITHUB_TOKEN` can't open them.
- Pushes and pull requests made with `GITHUB_TOKEN` don't start workflow
  runs, so their required checks would never report. App-token pushes
  start CI like any other contributor's.

| Workflow | Writes |
| --- | --- |
| `workerd-pin-bump.yml` | The `deps/workerd-pin` branch, pull request and auto-merge |
| `tool-versions-bump.yml` | The `deps/tool-versions` branch, pull request and auto-merge ([tool versions](ci.md#tool-versions)) |
| `coverage-floors.yml` | The `ci/coverage-floors` branch, pull request and auto-merge ([coverage](ci.md#coverage)) |
| `librofm-apk-probe.yml` | An `api-drift` issue; the `api-drift/librofm` branch and pull request |
| `graphicaudio-api-probe.yml` | An `api-drift` issue; the `api-drift/graphicaudio` branch and pull request |
| `chirp-api-probe.yml` | An `api-drift` issue; the `api-drift/chirp` branch and pull request |
| `editeur-files.yml` | An `api-drift` issue when EDItEUR replaces a file the genre vocabulary bundles ([Thema files](licensing.md#editeurs-thema-files)) |
| `dependabot-notifier-bundle.yml` | The rebuilt `modules/index.js` and `third-party-licenses.json` on the email notifier's Dependabot branch ([bundle](#email-notifier-bundle)) |
| `osv-remediate.yml` | Reads OSV code-scanning alerts; the `deps/osv-remediation` branch, pull request and auto-merge |
| `cflite-batch.yml` | Draft security advisories for crashes, oracle failures included ([triage](fuzzing.md#fuzz-crash-triage)) |
| `osv-advisories.yml` | Reads OSV code-scanning and Dependabot alerts; draft security advisories ([verdicts](#osv-advisories)) |
| `docs-publish.yml` | Commits and release tags on the `bookclerk-docs` repository ([docs publishing](#docs-publishing)) |
| `merge-queue-requeue.yml` | Auto-merge on a pull request the queue removed only because a job never got a runner ([re-enqueue](ci.md#merge-queue-re-enqueue)) |
| `cla.yml` | Signature commits on the `cla-signatures` branch, the only writer its ruleset allows; the check's pull request comment and `Bookclerk CLA` check run ([CLA check](licensing.md#the-cla-check)) |
| `maintainer-review.yml` | The `Maintainer review` check run and the `touches-ci-or-build` label ([maintainer review](#maintainer-review)) |
| `signed-commits.yml` | The `Signed commits` check run and the pull request comment on how to sign ([signed commits](#signed-commits)) |
| `project-status.yml` | A pull request's Status on the organization project, archived items when a milestone closes, an issue's Priority from its labels, and its Start and Target dates ([tracking work](tracking-work.md#how-pull-requests-get-their-status), [priority](tracking-work.md#priority), [dates](tracking-work.md#dates)) |
| `visual-baselines.yml` | Pending sets and `approved/*` tags on the `bookclerk-visual-baselines` repository; the review comment and the approved lock on a pull request's branch, for CI runs and for visual rechecks of main; reads `visual-reviewers` membership ([visual baselines](ui/visual-testing.md#baselines)) |

The probes and `editeur-files.yml` share `.github/actions/api-drift-report`:

- One open issue per source, found by a hidden
  `<!-- api-drift:<source> -->` marker and updated in place, with a comment
  per new detection.
- When the probe's fixer produced verified changes, a draft pull request on
  a fixed branch that closes the issue. A maintainer marks it ready after
  CI and review.

Each workflow's own `GITHUB_TOKEN` stays read-only, except in
`project-status.yml`, whose jobs use it with `issues: write` to set the
Priority, Start date and Target date issue fields (see
[tracking work](tracking-work.md#how-the-issue-fields-are-written)). Each job mints the App
token only when it has something to write, scoped to the permissions that
step needs. Commits are made through the API (`sign-commits`), so they are
signed and attributed to the App.

### Where the App key may be used

A job that names a secret has it in the runner's memory from its first step,
whichever step uses it, and any program the job runs can read that memory.
The App key can write to the repository, so a job that names it runs only
this repository's own scripts from `main` and a short list of pinned GitHub
actions. It installs nothing, runs no package manager, compiler or
container, restores no [cache](ci.md#who-may-write-the-cache), and never
checks out pull request code. Work that needs any of that happens in an
earlier job without the key, which hands its result on:

| Workflow | Job without the key | What the job with the key takes |
| --- | --- | --- |
| `workerd-pin-bump.yml` | `test` builds and runs the new workerd | Nothing. `publish` makes the bump again and checks it is the same git tree |
| `tool-versions-bump.yml` | `lock` runs npm and the tests | The pins as a patch from `bump`, and the lockfiles of the bumped directories |
| `coverage-floors.yml` | `check` installs the test tools | The areas file from `ratchet` |
| The three API probes | `probe` runs apkeep and jadx on a store's app | The report. Each constant in it is checked again before it is written |
| `osv-remediate.yml`, `osv-advisories.yml` | `bump` and `analyze` run package managers and build scripts | Sealed or fixed-form reports; the alerts come from a job of their own |
| `cflite-batch.yml` | `triage` runs the fuzzers on the crashes | The findings as strictly checked JSON |
| `demo-deploy.yml`, `diagnostics-collector-deploy.yml` | `deploy` runs Wrangler | The workers.dev URL, checked again |

Every checkout sets `persist-credentials: false`, so no later step finds a
token in `.git/config`. Where another job of the run could replace a file on
its way, it passes by artifact id instead of by name, or sealed, and the job
that reads it checks it again. `CiTrustTests` in
`scripts/tests/test_ci_contract.py` checks these rules for every workflow.

The diagnostics dashboard needs an App that can sign members in, inside a
Worker. It uses `DASHBOARD_APP_*` secrets of its own, never this App's key
(see [Diagnostics](../server/diagnostics.md#member-dashboard)).

### Setup

1. Give the App these repository permissions, then accept the new
   permissions on its installation (an installation keeps its old
   permissions until they are accepted):
   - **Contents: read and write**, to push branches.
   - **Pull requests: read and write**, to open, update and auto-merge
     pull requests.
   - **Workflows: read and write**, only for `dependabot-auto-merge.yml`,
     `merge-queue-requeue.yml` and `tool-versions-bump.yml`. GitHub refuses
     to let an App push to `.github/workflows/`, or turn on auto-merge for
     a pull request that edits it. Dependabot's GitHub Actions updates bump
     the action pins there, and a Playwright bump moves the UI visual jobs'
     image there.
   - **Checks: read and write**, for the `Bookclerk CLA` check run
     (`cla.yml`), which GitHub lists under the App's name and the logo
     set in the App's **Display information**.
   - **Commit statuses: read and write**, so `cla.yml` can update a
     `Bookclerk CLA` commit status left on a commit from before the check
     became a check run.
   - **Issues: read and write**, to file and update drift issues and add
     labels.
   - **Code scanning alerts: read**, because `osv-remediate.yml` and
     `osv-advisories.yml` read the OSV alerts on `main`.
   - **Dependabot alerts: read**, for `osv-advisories.yml`.
   - **Repository security advisories: read and write**, because
     `cflite-batch.yml` and `osv-advisories.yml` file draft advisories and
     deduplicate against them. The token action has no input for this
     permission, so those steps request it through an
     `INPUT_PERMISSION-REPOSITORY-ADVISORIES` environment variable.
   - **Metadata: read** (always granted).
   - **Projects: read and write**, as an organization permission, for
     `project-status.yml`, which adds pull requests to the organization
     project, sets their Status and archives a closed milestone's items.
   - **Variables: read and write**, as an organization or repository
     permission, or both. `diagnostics-collector-deploy.yml` stores the
     workers.dev collector URL when `DOMAIN` is unset, organization first
     and repository as the fallback. That token can't be narrowed, because
     the token API has no Variables permission to request, so a job of its
     own (`store-url`) mints it only for the one write.

   > [!NOTE]
   > Grant and accept a permission before merging a workflow change that
   > requests it. A job that asks for a permission the installation lacks
   > fails to mint its token, so `cla.yml`, for one, would report no
   > **Bookclerk CLA** check at all and block every pull request.

   Install the App on `bookclerk-docs` as well, with
   the same Contents permission, for `docs-publish.yml`.
2. Add two **Actions** secrets (**Settings → Secrets and variables →
   Actions**). Scheduled runs don't receive the Dependabot copies.
   - `AUTOMATION_APP_CLIENT_ID`: the App's client ID.
   - `AUTOMATION_APP_PRIVATE_KEY`: a private key generated for the App.
3. For `osv-remediate.yml`, add one more Actions secret,
   `OSV_REMEDIATION_BUNDLE_KEY`: a random passphrase (for example, from
   `openssl rand -base64 32`). It only encrypts the bump while CI tests it,
   so rotating it affects nothing but a run already in progress.
`osv-advisories.yml` seals its intermediate evidence with
`OSV_REMEDIATION_BUNDLE_KEY` too. Output that maintainers read after a run
(fuzz crashes and their triage, the OSV verdict report) needs no secret:
the jobs send it to the diagnostics collector with their GitHub Actions
identity token, and maintainers download it from the dashboard (see
[Sealed CI reports](../adr/sealed-ci-reports.md)). The collector's deploy
creates the key it encrypts them with.

## Maintainer review

Anyone can open a pull request, and a fork's pull request runs its own
copy of the CI workflows, both on the pull request and in the merge queue.
So a green `CI Gate` on an outside contribution only proves that its own
workflows passed. The `Maintainer review` check makes sure someone with
write access has read the change before it can merge:

- A pull request passes when its author has write access to the
  repository, or is Dependabot or the automation App. Those two are
  recognized by account id and account type as well as by login
  (`BOT_ALLOWLIST` in `scripts/cla_check.py`).
- Any other author's pull request passes only once someone with write
  access, other than the author, approves its **current head commit**, and
  no such reviewer's latest review asks for changes. Every push needs a
  fresh approval.
- For those pull requests, the check's page lists the changed files that
  run in CI or at build time, or have no text diff, and the pull request
  gets the `touches-ci-or-build` label. The list covers:
  - workflows and actions, scripts and Cargo configuration (`.github/`,
    `scripts/`, `.cargo/`);
  - the Dev Container, packaging, the lint tools and fuzz corpora;
  - build scripts, manifests and lockfiles anywhere (`build.rs`,
    `Cargo.toml`, `Cargo.lock`, `package.json`, `uv.lock` and the like);
  - toolchain and container files (`.tool-versions`,
    `rust-toolchain.toml`, `Dockerfile`);
  - binary files, and diffs too large to show.

  Read those files in full before approving.
- The check belongs to the head commit, and passes while any open pull
  request on that commit passes: a maintainer who opened or approved one of
  them vouched for exactly that commit, so a second pull request on it
  can't block it.
- Merge groups pass: every pull request in one already passed the check to
  enter the queue.

[`.github/CODEOWNERS`](../../.github/CODEOWNERS) also asks the owner of
`.github/`, `.clusterfuzzlite/`, `scripts/` and `packaging/` to review a
pull request that changes them. It only asks: the ruleset doesn't require a
code owner's approval, and the check above is what holds a merge back.

The check needs the approval to be on the head commit, so it never trusts
an approval given before a later push. When it doesn't update after you
approve, press **Re-run** on the check.

`maintainer-review-trigger.yml` runs on `pull_request` and
`pull_request_review` with no token permissions and no secrets.
`maintainer-review.yml` then runs from the default branch on
`workflow_run`, reads the pull request, its reviews and its changed files
through the API (`scripts/maintainer_review.py`), and posts the check as
the automation App. It never checks out or runs pull request code. A
first-time contributor's trigger run waits for a maintainer to approve
workflow runs, and until then no check arrives and the pull request stays
blocked.

### Setup

1. The App's **Checks** and **Pull requests** permissions (see
   [Automation App](#automation-app)) cover the check run and the label.
2. Once `maintainer-review.yml` is on `main`, add `Maintainer review` to
   the required status checks of the default branch's ruleset, expected
   from the automation App, like `Bookclerk CLA`.
3. Open pull requests whose head commit was pushed before the check
   existed have no `Maintainer review` check, so they wait for it forever
   and there is nothing to **Re-run**. Push to them, or submit any review
   (a comment review is enough): the review starts the trigger workflow
   without re-running CI.

## Signed commits

The default branch's ruleset accepts only commits that GitHub shows as
**Verified**. A pull request with an unsigned commit still passes CI and
can be approved, but GitHub never lets it into the merge queue, and
nothing on the pull request says why. The `Signed commits` check says why:

- It fails while any of the pull request's commits isn't verified, whoever
  wrote it. The ruleset exempts nobody, so neither does the check. It
  judges only pull requests into the default branch, the one the ruleset
  protects.
- It keeps one comment on such a pull request, posted as the automation
  App and edited in place on every push. The comment lists each unverified
  commit with GitHub's reason (not signed, a key that isn't a signing key,
  an unverified email, and so on), then the steps to set up SSH signing,
  re-sign the commits without changing them (a rebase from where the branch
  left the default branch), and force-push.
- Once every commit is verified, the check passes and the comment says so.
  A pull request whose commits were always verified gets no comment.
- The check belongs to the head commit and passes while any open pull
  request on that commit passes; the ruleset still judges each pull
  request's own commits. Merge groups pass.

When it doesn't update after GitHub finishes verifying a signature, press
**Re-run** on the check.

`signed-commits.yml` runs from the default branch on `workflow_run` when
the unprivileged `Maintainer review trigger` workflow completes for a pull
request event (opened, pushed to, reopened), so one trigger job serves both
checks. It reads the pull request's commits and comments through the API
(`scripts/signed_commits.py`) and never checks out or runs pull request
code. Like the maintainer review check, it waits for a maintainer to
approve a first-time contributor's workflow runs.

### Setup

1. The App's **Checks** and **Pull requests** permissions (see
   [Automation App](#automation-app)) cover the check run and the comment.
2. Optionally, once `signed-commits.yml` is on `main`, add `Signed commits`
   to the required status checks of the default branch's ruleset, expected
   from the automation App. The ruleset's **Require signed commits** rule
   already blocks the merge, so requiring the check only makes the reason
   show among the failed checks.

## OSV remediation

`osv-remediate.yml` runs after every successful full OSV scan of `main`
(push, schedule or manual run). It also runs on demand from `main`,
without a preceding scan. It reads the open OSV-Scanner
alerts in **Security → Code scanning** and looks each advisory up on
api.osv.dev, with its aliases.

A request to api.osv.dev or the GitHub API that times out, drops its
connection or gets a 408, 429 or 5xx answer is tried up to four times,
2, 4 and 8 seconds apart, or longer when a `Retry-After` header asks for
up to a minute. A request that still fails, and any other error, stops
the run with an error message.

When OSV doesn't know an alert's rule id, the other advisory ids in the
alert's rule and message text stand in for it. That happens, for example,
with a new CVE that OSV-Scanner chose to name a group of advisories.

`scripts/osv-remediate.py` then tries lockfile-only updates until no locked
version of the package is inside the advisory's affected ranges:

- **Cargo**: `cargo update --package <name>@<locked> --precise <fix>`,
  then the newest compatible release.
- **npm**: `npm update <name> --package-lock-only --ignore-scripts`.
- **uv**: `uv lock --no-build --upgrade-package <name>==<fix>`, then the
  newest allowed release.

`<name>` is the package, `<locked>` its locked version and `<fix>` the
smallest fixed version above it.

An attempt that doesn't clear the advisory is rolled back. Manifests are
never edited, so a fix that needs a new major version, or a change
upstream, stays an open alert for a maintainer.

A bump is published only once it is known to pass:

1. **`alerts`** holds the [App key](#where-the-app-key-may-be-used). It
   reads the open alerts and hands them on sealed with
   `OSV_REMEDIATION_BUNDLE_KEY`.
2. **`bump`**, which runs the package managers and never sees the App key,
   opens them, commits the bump locally and seals it, with the pull request
   body, using `OSV_REMEDIATION_BUNDLE_KEY`
   (`scripts/osv-remediation-bundle.sh`). Anyone can download the
   artifacts of a public repository, so the bump never travels in the
   clear.
3. **`verify`** calls `ci.yml` with `private-head: true`. Every CI job
   opens the sealed bundle right after checkout
   (`.github/actions/osv-remediation-head`), checks that the bump changes
   only `Cargo.lock`, `package-lock.json` and `uv.lock` files, and tests it
   with the full suite. Sealing and opening need OpenSSL 3 or later: macOS
   jobs use Homebrew's, and other runners the first `openssl` on `PATH`
   (on Windows that is Git's own, already 4.x). As in the merge queue, caches
   are restored but not saved, cargo output is quiet, and the first failed
   job cancels the run. Its macOS jobs take turns on the one Mac that pull
   requests share, so they don't hold up the merge queue.
4. **`publish`** runs only when that `CI Gate` passed. It pushes
   `deps/osv-remediation` and opens the pull request ready for review,
   skipping the draft stage because the suite has already passed. It turns
   on auto-merge, so the merge queue lands it as soon as the pull request's
   required checks pass.

A bump that fails verification publishes nothing. The run fails, and the
alerts stay in **Security → Code scanning** for a maintainer. A run with
nothing to bump publishes nothing either.

While a remediation pull request is open, later runs stop at the `pending`
job and change nothing. Rebuilding `deps/osv-remediation` on every push to
`main` would restart the pull request's checks and drop it from the merge
queue, and the queue already tests it against the latest `main`.

- Once it merges or is closed, the next full scan of `main` starts a fresh
  run.
- To replace an open remediation pull request that failed its checks,
  close it and run the workflow manually.

Scan results aren't public, so the run keeps them private:

- Its log prints counts only. Command output is discarded, because a
  failed attempt would name a vulnerable package.
- The pull request lists only the bumps it applied, with their advisory
  ids.

That hides which advisories the project is acting on until the fix is
ready to land. It can't hide the advisories themselves: `main`'s lockfiles
are public, so anyone can scan them.

Dependabot doesn't cover this. It raises alerts and security updates only
for advisories GitHub has reviewed, and RustSec advisories often stay
unreviewed. Its version updates wait out the cooldown and never touch
transitive-only crates.

> [!NOTE]
> Pull requests the App opens aren't authored by a person. Rulesets that
> require approval for such changes still need a maintainer's approval
> before the merge queue takes them. Auto-merge stays on while it waits.

## OSV advisories

`osv-advisories.yml` runs after every successful full OSV scan of `main`,
next to the remediation, and on demand from `main`. It answers a different question: does an open dependency
alert affect something Bookclerk ships?

A draft repository security advisory is filed only when it does (see the
[ADR](../adr/security-advisory-automation.md)). Drafts are private to
maintainers, and are filed before the first release too, which proves the
path. Nothing becomes public until a maintainer publishes.

### Verdicts

[`shipped-artifacts.toml`](../../shipped-artifacts.toml) declares the
shipped artifacts, and which lockfile entries end up in each. Every
lockfile in the repository is either listed there or named as not shipped;
`scripts/tests/test_osv_advisories.py` fails on an unclassified one.

`scripts/osv-advisories.py` takes each open OSV-Scanner alert and
Dependabot alert on `main`, merged per lockfile when their ids or aliases
overlap. It gives every artifact of that lockfile a verdict:

| Lockfile | Artifact |
| --- | --- |
| `Cargo.lock` | Host binaries, platform and optional guests |
| `Cargo.lock` | The Rust plugin SDK |
| `ui/package-lock.json` | The web UI, served by `bookclerkd` |
| `packages/plugin-sdk/package-lock.json` | `@bookclerk/plugin-sdk` |
| `tools/diagnostics-collector/package-lock.json` | The diagnostics collector Worker |
| `tools/demo/package-lock.json` | The hosted demo |
| `packages/plugin-sdk-python/uv.lock` | `bookclerk-plugin-sdk` (PyPI) |
| Anything else | None |

An artifact is affected when:

- **Host binaries and guests**: the crate is in the shipped closure of the
  shipped crates in `cargo metadata`. When the upstream advisory names
  vulnerable functions, one of them must also be in the DWARF of the
  fat-LTO release build of the shipped binaries (the method of
  OSV-Scanner's Rust call analysis).
- **The Rust plugin SDK**: the crate is in the SDK's shipped closure. It is
  a library, so there is no binary to analyze.
- **The web UI**: a production dependency has code in the production
  bundle (`vite build --sourcemap`, then the source maps). If the bundle
  can't be built, any production dependency counts.
- **`@bookclerk/plugin-sdk`**: a production dependency (not `dev` in the
  lockfile).
- **The diagnostics collector**: a production dependency. It has none
  today.
- **The Python SDK**: never by a dependency, because the SDK has no runtime
  dependencies. Both the test and the workflow fail if
  `[project].dependencies` or a non-dev extra gains one before its closure
  is resolved.
- **Anything else**: never. Examples, fuzzing, scripts and dev dependencies
  stay an alert plus the remediation bump.

The shipped Rust closure follows normal edges on every target platform. It
excludes dev and build dependencies and proc macros, except `*-src` build
dependencies, which compile vendored C into the binary. Their own
dependencies, such as `cc`, are build tooling and are excluded.

A test keeps the UI from importing package files as `?url` or `?raw`
assets, or as wasm, which the source maps wouldn't show.

### Call analysis

The call-analysis build takes hours. So it runs only when an advisory with
function data for a shipped crate has no advisory yet, or only an open
draft (which the analysis then refreshes). Even then, it runs only on the
weekly scheduled scan or a manual run; the `call-analysis` input forces
it.

- On other runs, such an advisory waits as "awaiting call analysis".
- Runs queue one at a time, and a newer run replaces one still waiting. So
  a scheduled run queued behind another can give way to a push's run. Its
  call analysis then waits a week, or a manual run with `call-analysis`
  does it now.
- An open draft whose advisory the analysis (or the web bundle) later shows
  unaffected is left as it is. It is reported as "open draft, now not
  affected" for a maintainer to close.

The web UI bundle is built only when an open advisory is on
`ui/package-lock.json`.

A build that fails, reports no executables, or leaves a binary with too
few functions or no `main` in its DWARF fails closed: the advisory is filed
on the closure alone. An advisory a maintainer judges unaffected is closed
as a draft (it isn't filed again) or ignored in `osv-scanner.toml`.

### What a draft carries

- **Upstream ids**, each as a hidden
  `<!-- osv-advisory: <id> <ecosystem>/<package> -->` marker, so it is
  never filed twice and a draft a maintainer closed isn't filed again.
- **The locked and first fixed versions.**
- **Severity**: a CVSS 3.1 vector from the GHSA record or the RustSec
  entry, else the highest GHSA severity. Failing both, low for an
  informational notice such as "unmaintained", and medium otherwise.
- **CWE ids**: CWE-1395 for every draft, the GHSA records' CWE ids, and
  CWEs mapped from RustSec categories and informational kinds, which
  RustSec records carry instead.
- **The verdict and its evidence**, saying so when reachability is
  unproven.
- **A proposed range** up to the highest release tag, for a maintainer to
  confirm. For the TypeScript and Python SDKs, it runs up to the version in
  their manifest.

The affected package's ecosystem is the one `shipped-artifacts.toml`
declares (`other` for packages on no public registry). The exception is an
artifact with a `crate_manifest`, which is filed as `rust` once that
crate's `publish` allows crates.io. Markers keep the declared ecosystem.

### Later runs

A later run that finds the same advisory never files a second draft. While
the first is still a draft, the run:

- rewrites only the automated part of its description, between the
  `<!-- bookclerk-auto: begin … -->` and `<!-- bookclerk-auto: end -->`
  comments (new evidence, fixed versions, aliases, the newest release);
- adds markers for new aliases;
- fills an affected range that is still unset, once a release exists.

Text a maintainer adds outside that part is left alone, and so are the
severity, CWE ids, summary and any range a maintainer set. Nothing is
rewritten when only the "Last seen" line would change. Closed and
published advisories are never touched.

One run files at most ten drafts and updates at most ten. A draft GitHub
refuses is reported, and fails the run without holding back the others.

Before the first release, no draft proposes a range, because nothing is
published yet. The draft says so, and a maintainer either closes it once
the fix is on `main`, or sets the range when a release ships the code.

### Jobs and the verdict report

Four jobs keep secrets away from third-party build code:

1. **`fetch`** mints a read-only App token (code scanning, Dependabot and
   repository advisories) for one step. That step reads the alerts, their
   records on api.osv.dev, the newest release and the advisories on
   record, then revokes the token. Its output leaves the job sealed with
   `OSV_REMEDIATION_BUNDLE_KEY`.
2. **`plan`** has that passphrase but not the App key. It computes the
   closures from the lockfiles and `cargo metadata` (which runs no build
   script), decides on call analysis, and seals its output the same way.
3. **`analyze`** has no secrets and no token. It builds the web UI
   (`npm ci --ignore-scripts`) and, when planned, the shipped binaries. Its
   output names no advisory (the bundled packages and a truncated SHA-256
   of every function in each binary), so it travels unsealed.
4. **`file`** builds nothing. It mints an advisory-write token, files the
   drafts and writes the verdict report.

The verdict report records every decision:

- one row per advisory and shipped artifact, with its verdict, packages
  and outcome (filed, already on record, capped, failed);
- the advisories on lockfiles that don't ship;
- the evidence behind each verdict.

It never leaves the job in the clear. The `file` job sends it to the
diagnostics collector as an `osv-advisories-report` sealed report
([ADR](../adr/sealed-ci-reports.md)). Each report is a full snapshot, so
the collector keeps only the newest one of a branch, and only while it
needs a maintainer ([lifetimes ADR](../adr/sealed-report-lifetimes.md)):

- an advisory affects a shipped artifact or still waits on call analysis;
- a draft is open for an advisory that no longer affects anything, or
  that no open alert on a shipped lockfile names any more (the report
  lists those drafts so they can be closed);
- an alert names an id OSV doesn't know, or the call analysis failed.

A scan with none of those stores nothing and retires the branch's last
report. Otherwise the new report replaces it, and is deleted after 30 days
if no scan replaces it first. Only people with the maintain or admin role
on the repository can read it:

1. Sign in to the diagnostics dashboard and open `/sealed` (**Sealed CI
   reports**).
2. Download the **OSV advisory verdicts** report, and unpack it with
   `tar -xzf <file>` in a new folder.
3. Read `report.md`.

Each download is written to the dashboard's access log.

Logs print fixed lines, never counts of open alerts, affected advisories
or filed drafts, and the upload step prints the same line whether or not the report
was kept. Whether the web bundle and call-analysis steps ran stays
visible, as it decides what the job builds. A new shipped artifact, or a new lockfile, goes
into `shipped-artifacts.toml` in the pull request that adds it. Cutting the
fix release automatically is a documented future goal, not built yet (see
the ADR).

## Docs publishing

`docs-publish.yml` keeps the separate public repository
[`Bookclerk/bookclerk-docs`](https://github.com/Bookclerk/bookclerk-docs)
in step with this one, as Markdown that the website and agents read.

### Main and releases

- **Its `main` mirrors this repository's `main`.** Every push to `main`
  builds the tree and commits it there, with a `Source-Commit: <sha>`
  trailer naming the commit it was built from. A build identical to the
  docs `main` adds no commit.
- **Bursts publish the newest commit only.** Runs on `main` take turns. A
  run whose commit is no longer the tip of `main` when its turn comes ends
  successfully without building, and one that `main` passes while it
  builds skips the publish. No run is cancelled, because GitHub shows a
  cancelled run as a failed commit.
- **A published release tags the matching docs commit** (the one whose
  trailer names the release's commit) with the same tag name. When no
  `main` commit matches because a burst skipped it, the release's build is
  committed beside `main`, parented on its head without moving it, and
  that commit is tagged. An existing tag is never moved.
- **A release's commit must be on `main`.** The build refuses a release
  whose tag names a commit the default branch doesn't contain (see
  [release tags](packaging.md#release-tags)).

### The website follows each publish

The website renders its docs from this repository on request and keeps the
rendered pages in a cache that is never cleared (see
[Caching](../../tools/site/README.md#caching) in the site's README).

1. `site-deploy.yml` runs after every `docs-publish` run that published,
   as well as on its own triggers. Deploys take turns; none is cancelled.
2. It asks the docs repository which commit `main` and each release tag
   stand at and bakes those commits into the Worker.
3. The Worker reads and caches each docs version by its baked commit, so
   published docs appear when that deploy finishes, about a minute after
   the publish.

A deploy that starts while a publish is still running bakes the commit
before it; the deploy that follows the publish corrects that. If
`site-deploy` fails, the site keeps serving the docs commit of its last
deploy until one succeeds.

Any commit the docs repository published (reachable from its `main` or a
release tag) can also be read by its id, at `/docs/v/<commit>/<path>`.
`site-deploy` bakes the list of those commits too, since GitHub also serves
commits that were only pushed to a fork.

### The tree

The tree is `docs/` as it is, with the generated references written into
the shelves their readers use. Only markdownlint's directive comments
(`<!-- markdownlint-disable-line … -->`,
`<!-- markdownlint-disable-next-line … -->`, `<!-- markdownlint-disable … -->`
and the rest) are left out of its pages' prose, since they matter to the
`lint` check alone; code spans and fenced code keep them.

Each reference has a folder, and `generated.json` at the root of the tree
lists them: the folder, its kind, its title, what it is generated from,
whether its landing page is hand-written, and every page it wrote. The
site reads the manifest rather than guessing from paths, so a reference
can move without a change to the Worker.

| Folder | Reference | Generated from | Landing page |
| --- | --- | --- | --- |
| `plugins/sdk/typescript/` | TypeScript plugin SDK | `packages/plugin-sdk` | hand-written guide |
| `plugins/sdk/python/` | Python plugin SDK | `packages/plugin-sdk-python` | hand-written guide |
| `plugins/sdk/rust/` | Rust plugin SDK | `crates/bookclerk-plugin-sdk` | hand-written guide |
| `server/api/` | Web API | `crates/bookclerkd/openapi.json` | generated index |
| `internals/crates/` | Rust crates | every workspace library | generated index |
| `contributing/ui/` | Web UI library | `ui/src/lib` | hand-written guide |

A reference with a hand-written landing page keeps that page's guide and
appends the generated part under its **Reference** heading: the list of
module pages, then the package or crate root. The module pages sit beside
it (`plugins/sdk/python/workerd.md`, `plugins/sdk/rust/net.md`); a module
with children is a folder with its own `README.md`. The build fails when
the landing page is missing, or when a generated page would land on a
hand-written one.

- **TypeScript**: TypeDoc's Markdown theme for `@bookclerk/plugin-sdk` and
  `ui/src/lib` (`typedoc-plugin-markdown`, beside TypeDoc in each
  project's `typedoc/` package, on the TypeScript release TypeDoc
  supports; see [Tool versions](ci.md#tool-versions)). One
  page per module, without source links or breadcrumbs. The SDK's root
  module is named `plugin-sdk` (`@module` in `src/index.ts`) rather than
  TypeDoc's default `index`; the build folds it into the landing page and
  writes the other modules (`abi`, `workerd`, `sparse-workerd`, …) as
  sibling pages, so no single page carries the whole SDK.
- **Python**: `scripts/python_api_markdown.py` reads the SDK with `ast` (it
  imports nothing), and renders each public module's `__all__`, with
  Google-style sections as lists and cross-references as links. Packages
  are folders, modules are pages.
- **Rust**: `scripts/rustdoc_markdown.py` renders rustdoc JSON for every
  workspace library from a pinned nightly, one page per public module.
  Items re-exported from private modules are documented where they are
  re-exported. Signatures are rebuilt from the JSON, doc headings sit under
  their item, and intra-doc links come from rustdoc's own link table.
  `bookclerk-plugin-sdk` lands in the Rust SDK guide's folder; every other
  crate is `internals/crates/<crate>/README.md` with its modules beside
  it, and `internals/crates/README.md` groups them (plugin interface,
  plugins, host internals, development).
- **Web API**: `scripts/openapi_markdown.py` renders `bookclerkd`'s
  committed OpenAPI document (`crates/bookclerkd/openapi.json`) into
  `server/api/`. It writes
  an index with a quick-start request, the credentials and every route, one page per route group (with each
  route's access rule, parameters, body, responses, an example request
  as a `curl` command, a PowerShell `Invoke-RestMethod` call, Python
  (`requests`), JavaScript (`fetch`) and Rust (`reqwest`), and an
  example response for each status: the example the route states for
  that status (an error status shows the body that route really
  returns, the message the handler writes or the one the error
  middleware writes for the status), otherwise one built from the
  schemas, or a sentence saying why there is no JSON body; the request
  sends only required fields, since optional ones can be alternatives
  that must not be sent together), and a page of
  schemas. Parameters, body fields and responses are lists, one item per
  property (`` `name` (path) *type*, **required** — description ``), with
  an inline object's fields nested under it. A request body that names a
  schema lists that schema's fields in place, and a response whose body
  is an object, or an array of objects, lists its fields too, whatever
  its status or media type, so a route reads without a trip to the
  schemas page; when a status offers several media types, the fields
  and the example come from the JSON one.
  - The website lays the route group pages out like an OpenAPI viewer
    (`tools/site/api-reference.ts`): a method badge beside each path, the
    examples in a second column when the reading column is wide enough,
    and the usual "On this page" rail. The rail lists the routes nested
    by path, relative to the start every route of the page shares
    (`/login` on the Auth page, whose headings keep the full path), with
    the shared start of each deeper path written once above the routes
    under it. Every method badge is the same width so the paths line up,
    and the rail is sized to fit the longest path on one line.
  - The property lists become property rows (`tools/site/api-reference.ts`
    `layoutProperties`): name, location, type and a required mark on one
    line, the description under it, a nested object's fields folded with
    their count, and each response's body fields folded under its status
    mark. A row that folds is the fold's summary, so a tap anywhere on it
    opens the fields; every fold is closed on load and the page's script
    keeps at most one response's open at a time.
    Any other list, and the tables of pages generated before this format,
    pass through unchanged.
  - The example responses become one panel per status with a colored
    status mark, each holding the example body (JSON, or a text body in
    its own language; a binary body gets a sentence) and then, after a
    `Schema:` line, the body's schema: its JSON Schema for a JSON body
    (component references expanded in place), or a sentence naming the
    media type and the shape for any other body whose schema is a string,
    such as "A `text/plain` body: a string." (a non-JSON body with another
    schema keeps the JSON Schema block); the page's script shows the
    statuses as tabs in one card
    with an Example/Schema switch between the two. The example request's
    samples become one panel per language the same way, and the page's
    script shows them as a language picker. Picking a language or a view
    picks it for every route on the page and is kept in the browser's
    local storage, a display preference the privacy page lists; a page
    restored from the back/forward cache reads the choice again.
  - Like every generated page, each one ends with a Source on GitHub link
    to what it is generated from: `crates/bookclerkd/openapi.json` here.
  - Under **Web API** the sidebar lists every route group and the schemas
    page, not their routes; those are in the rail. The index, titled **Web API** like
    its sidebar entry and breadcrumb, puts its quick start beside the
    introduction and shows each route group as a card of badged routes.
  - The Markdown itself stays plain, so the pages read the same on GitHub.

Every relative link to a file in the tree must resolve, and links in a
generated page must stay inside the tree, or the build fails. The build
also refuses a page named `index.md` or in a folder named `index` (the
site serves a folder's `README.md` at the folder's URL and `<page>/index.md`
is the page's Markdown copy), and a page beside a folder of the same name
(make it that folder's `README.md`).

The Rust reference puts a module's docs at a different depth than its
source file, so a doc comment in a library crate must not link a file
relatively (a link target such as `../../docs/adr/x.md`). Write the path in a code span or
link an absolute URL instead; intra-doc links to Rust items are fine. The
build checks this before it starts, and so do the plan job's
`test_docs_markdown.py` tests on every pull request, because the build
itself runs only on `main`.

### Last updated dates

`last-updated.json` at the root holds the instant each page of `docs/`
last changed, in UTC to the second (`YYYY-MM-DDTHH:MM:SSZ`). The website
shows it as "Last updated", in the reader's own time zone.

- It is the author date of the newest commit that changed the page's
  content. A pure move (a rename git sees as unchanged) is followed back to
  the old path rather than counted. Author dates survive history rewrites
  that reset commit dates.
- The workflow checks out the full history and passes
  `--require-history`, so a shallow checkout fails the build. A local build
  from a shallow clone leaves the file out, with a warning.
- The build dates only hand-written pages. `docs-publish.py` adds the
  pages `generated.json` lists, since only it can compare them with the
  docs repository. A page whose content is unchanged there keeps its
  previous date, and a new or changed one gets the publish time. A
  generated page shows that date and names its source.
- Files and entries published before instants were written hold a date
  alone (`YYYY-MM-DD`, UTC). The site and the next publish still read them,
  and the site shows such a date as it is.

### Jobs and safety

- **`current`** has no secrets and a read-only token. It compares the
  pushed commit with the tip of `main` and lets the build start only for
  the newest.
- **`build`** has no secrets and a read-only token. It runs
  `scripts/docs-markdown.py` and uploads the tree as an artifact.
- **`publish`** checks out only `scripts/docs-publish.py` from the default
  branch. It mints the [Automation App](#automation-app) token for
  `bookclerk-docs` alone (contents: write), and writes one commit through
  the Git Data API, so GitHub signs it as the App. Pages over 32 KiB are
  uploaded as blobs first, so each create-tree call stays small. GitHub
  sometimes answers a create-tree call with HTTP 422 "Sorry, your request
  timed out" or a 5xx; the script retries those up to four times, waiting
  5, 10 and 20 seconds.

A manual run publishes only from `main`. The publish script refuses
redirects, so the token is only sent to `api.github.com`.

`docs-markdown.py` clears its output before each build. So it refuses:

- a scratch root (`--scratch-root`, default `target/docs-markdown/`) that
  isn't strictly inside the repository's `target/` or the system temp
  folder;
- an output folder that isn't strictly inside the scratch root;
- an existing output folder that lacks the marker file it writes;
- the filesystem root, the home folder, the repository root, `/mnt` and
  `/tmp`, as either the output or the scratch root.

### Build the tree locally

The tree lands in `target/docs-markdown/out/`:

```sh
python3 scripts/docs-markdown.py
```

The Rust reference is built on the workspace's own Rust (`rust` in
`.tool-versions`), the same release as every other build. rustdoc's JSON
output is still unstable, so the script sets `RUSTC_BOOTSTRAP` to the
documented crates' names, which unlocks `-Z unstable-options` for those
crates only; dependencies build as on any stable run.

- `RUST_JSON_FORMAT` in `docs-markdown.py` is the oldest rustdoc JSON format
  `rustdoc_markdown.py` reads (61). A newer format is read too, with a note,
  because rustdoc mostly appends fields the renderer ignores.
- A pull request that changes `rust-toolchain.toml` (every Rust bump),
  `docs-markdown.py`, `rustdoc_markdown.py` or this workflow also renders
  the Rust reference in the `api_docs` check, so a format change that does
  break rendering fails there, not in the publish on `main`. Adjust the
  renderer then, and raise `RUST_JSON_FORMAT` when it relies on the new
  format.

## Website checks

`site_audit` (`tools/site/audit/audit.ts`) builds the site, serves it
through the real Worker under `wrangler dev`, and audits it with the
runner's Chrome.

The homepage's catalog sheets come from
`tools/site/src/catalog-records.json`, which the build and the Worker bundle
but never publish. Its `series` entries share names/universe context
and contain ordered `books`; unrelated novels live under `standalones`.
On each homepage request the Worker selects four distinct groups with equal
probability, then one uniformly selected book per group, and writes those
four sheets into the page. Visitors get no extra request, and neither the
full catalog nor its source links reach the page. Shared
universes, including the Cosmere, count as one group; unrelated standalones
count individually. Longer series cannot dominate a stack. The build-time
stack in `index.html`, used only if the Worker is bypassed, also uses four
different groups.
Metadata includes source editions, verification dates, complete narrator
credits, integer runtimes in minutes and optional series position/universe.
A card names a store (Audible, Libro.fm or Chirp) only when that store sells
the same edition; each non-Audible store a record names needs its product
page under `listings`, and the Audible page is `sourceUrl`.
Tests check series coverage, metadata integrity, store listings, escaping and distinct
group sampling independent of series size; the browser audit checks group
diversity and every authored card for text/stamp overlap.
The complete stack drops and stamps
once it fits below the header. Cards remain hidden until that entrance;
unsupported animation, reduced motion and very short views retain static
artwork. The page never captures or repositions ordinary scrolling.
After the drop, wheel input over an actual sheet optionally cycles the
front record behind the stack and stamps the next record, but only once a
mouse or pen has rested on the stack for 450 ms. Wheel events that arrive
sooner restart that delay, so scrolling past the stack stays ordinary
scrolling. A sideways touch
or mouse drag does the same on release. Native vertical panning and pinch
zoom remain available. Independent gestures can cycle every record;
residual wheel momentum cannot start another turn.
Site tests run the shipped controller with an independent bounds oracle
and cover the hover delay, local wheel targeting, repeated order changes, drag displacement,
taps, vertical swipes, multi-touch, lost capture, timeout, resize, navigation
and reduced motion. The browser audit also exercises real wheel events and
Chromium touch input, including native vertical scrolling. Cards keep a fixed
aspect ratio and centered, fitted artwork areas. The Worker-chosen records remain
visible without JavaScript. Page transitions and FAQ expansion use CSS
with ordinary navigation and native disclosures as fallbacks.

The pre-release notice measures its full contents and collapses to the
badge and detail link when it would occupy more than two lines, regardless
of viewport width. It rechecks after resizing and web-font loading; mobile
CSS provides the compact fallback when scripts are unavailable.
Marketing pages share the docs header's sticky behavior. Their section
links account for the measured header height so headings remain visible
when navigation wraps.

Docs pages are read from this checkout's `docs/` through a local server
(`tools/site/audit/serve.ts` and `entry.ts`), not from the docs repository.
So the audit covers the docs as the pull request has them, and needs no
network. A docs key the local server fails renders the docs-unavailable
page. The [visual checks](ui/visual-testing.md#website-and-collector-pages)
screenshot the site through the same server.

| Pages | Lighthouse (mobile and desktop) |
| --- | --- |
| `/`, `/download`, `/docs/guide/getting-started`, `/docs/contributing/ci` | Performance ≥ 90, accessibility 100, best practices ≥ 95, SEO 100, CLS ≤ 0.05 |
| 404 and docs-unavailable | Accessibility 100 |

The 404 and docs-unavailable pages' SEO and best-practice misses, such as
the status code and `noindex`, are intended.

- **Retries.** A run that misses only on performance or CLS is repeated, up
  to three runs, and the run with the fewest misses kept. Lab scores vary on
  shared runners, and Chrome sometimes records a load with no navigation
  start (`NO_NAVSTART`), more often on pages whose
  `Cross-Origin-Opener-Policy` moves the load to a new browsing context
  group; that run has no performance score or CLS.
- **Accessibility.** axe-core then checks every page in light and dark
  color schemes, at 1350 and 390 px, against WCAG 2.0 to 2.2 A/AA and its
  best-practice rules. Any violation fails the check.
- **Results.** The results table goes to the job summary. A failed audit
  uploads the Lighthouse reports as the `site-audit` artifact.
- **Chrome starts.** Chrome is started once more when its first start
  never reaches the debugging port (busy runners). The tail of each failed
  start's `chrome-err.log` goes to the job log, and a copy
  (`chrome-err-<attempt>.log`) sits beside the reports when the audit
  fails.

To run it locally:

1. In `tools/site`, run `npm run build`.
2. In `tools/site/audit`, run `npm ci && node audit.ts`. `--chrome <path>`
   or `CHROME_PATH` picks the browser.

## Cloudflare Worker deploys

These workflows deploy Workers with `wrangler deploy`, sharing the
repository secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`:

| Workflow | Worker | Custom domain |
| --- | --- | --- |
| `site-deploy.yml` | `bookclerk-site` | `<DOMAIN>` |
| `diagnostics-collector-deploy.yml` | `bookclerk-diagnostics` | `diagnostics.<DOMAIN>` |
| `demo-deploy.yml` | `bookclerk-demo` | `demo.<DOMAIN>` |
| `link-deploy.yml` | `bookclerk-link` | `link.<DOMAIN>` |
| `catalog-deploy.yml` | `bookclerk-catalog` | `api.<DOMAIN>` |
| `discord-deploy.yml` | `bookclerk-discord` | `discord.<DOMAIN>` |
| `search-words-deploy.yml` | `bookclerk-search-words` | None: other Workers bind it |

`DOMAIN` is the organization variable (default `bookclerk.app` for the
site). With `DOMAIN` unset, the diagnostics collector and the demo are
served on the account's workers.dev subdomain instead (see
[Diagnostics](../server/diagnostics.md) and
[`tools/demo/README.md`](../../tools/demo/README.md)). The sign-in relay
needs both `DOMAIN` and the `HARDCOVER_CLIENT_ID` organization variable,
since its redirect URI is registered with Hardcover; without either, its
deploy posts a notice and deploys nothing (see
[`tools/link/README.md`](../../tools/link/README.md)). The global catalog
likewise deploys nothing until `DOMAIN` and its own Backblaze secrets,
`CATALOG_B2_KEY_ID` and `CATALOG_B2_APPLICATION_KEY`, are set (see
[`tools/catalog/README.md`](../../tools/catalog/README.md#deploy)).

The catalog workflow's `stage-search` and `verify-search` choices test a
temporary preview and the live API respectively. Neither deploys. After a
successful rehearsal, set `CATALOG_BOOK_SEARCH` to the staged manifest digest
and run the normal deploy from main. Restore its previous value or set
`off` and redeploy to roll back. See the
[verification steps](../../tools/catalog/README.md#book-search-verification).

The manual [Discord search replay](../../tools/discord/README.md#replay-catalog-search)
uses `discord-deploy.yml` with `replay` selected. It uses only the Cloudflare
secrets, starts an ephemeral preview with a read-only catalog binding and
skips deployment and Discord registration. Preview-only edits also skip
automatic deployment.

The Discord bot needs `DOMAIN` and the secrets `DISCORD_BOT_ID`,
`DISCORD_BOT_KEY` and `DISCORD_BOT_TOKEN`, and does the same without them.
Its deploy also registers the bot's commands and address with Discord and
adds the website to the bot's description, so the bot answers people as soon
as the first run ends (see
[`tools/discord/README.md`](../../tools/discord/README.md#deploy)).

The search-words Worker's deploy compiles its Wasm module in a job without the
Cloudflare token, then puts the embedding model in the R2 bucket
`bookclerk-models` if it isn't there (see
[`tools/search-words/README.md`](../../tools/search-words/README.md#the-model)).

These jobs hold deploy credentials, so they restore no
[cache](ci.md#who-may-write-the-cache) and never see the automation App's
key. In workers.dev mode the deploy job passes the Worker's URL to a second
job, `store-url`, which checks it again and stores it with the App's token.

After each deploy, a step reads the startup time Cloudflare measured from
wrangler's output and writes it to the run summary, with a warning past
500 ms (Cloudflare's limit is 1000 ms). See
[Worker startup time](ci.md#worker-startup-time).

### Validating global discovery

Run `catalog-deploy` on a review branch with `title_build=stage-discovery`.
The optional `field_sets` is a comma-separated list such as
`show=public-pod-1,series=public-ol-s-1`. Use `collection=base~update~bytes`
for an immutable cumulative update. The optional `routing` is the digest
and byte count from the verified shard builder separated by a dot.
The ephemeral Worker accepts only authenticated read benchmarks with
a short-lived extra credential. The workflow checks each selected
collection and measures autocomplete and ranked search when available.

Only after verifying the inventory, scores, filters, failure counts and
latency should the matching settings be copied to `CATALOG_FIELD_SETS`
and `CATALOG_ROUTING` for one main deployment. Both default to `off`.
Use `verify-discovery` on main to repeat the public fixtures. To roll back,
restore both previous values and redeploy. Keep any matching podcast and
book pins together with these values in the release record. A failed
deployment does not authorize deleting the previous files.

Use `usage` to request aggregate metrics for the last 15 minutes from
[Cloudflare Analytics](https://developers.cloudflare.com/analytics/graphql-api/tutorials/querying-workers-metrics/).
It prints numerical counters for the two Worker scripts, including unrelated
requests during that window. A token without analytics permission reports
unavailable. An empty window cannot establish CPU cost. No query logs,
session headers or client identifiers are requested.

### The demo deploy

The demo image is the same one `images-publish.yml` publishes as
`ghcr.io/<owner>/bookclerk-demo`, so the deploy reuses it rather than
building it twice:

1. When the published image for the deployed commit
   (`bookclerk-demo:sha-<12 hex>`) exists, the deploy checks its build
   provenance with `gh attestation verify`. The attestation must name
   `images-publish.yml` in this repository, the deployed commit, and a
   GitHub-hosted runner.
2. A verified image is deployed by digest: `wrangler deploy` builds a
   one-line Dockerfile on it and pushes that to Cloudflare's container
   registry, which can't pull from GHCR itself. This takes a few minutes.
3. When an exact image is missing on a push, release or manual deployment,
   the gate checks recent successful main-branch image publishes. It reuses
   an ancestor image only after verifying its immutable digest and build
   attestation against that ancestor and comparing committed runtime and
   seed inputs. Worker-only changes can reuse the whole image. A changed
   seed recipe reuses the runtime and rebuilds the seed. The Worker reports
   the deployment commit while the runtime retains its build identity.
4. Without one (a push that changes the demo, a fork that publishes no
   images), or when verification fails, the deploy builds the demo image
   from the deployed commit with `packaging/demo/docker-bake.hcl`, the build
   `images-publish.yml` runs, and deploys it the same way. This takes about
   an hour, and up to 100 minutes.

It runs when the demo changes on `main`, when a release is published, after
every `Publish images` run on `main` (the nightly publish, which is how crate
and plugin changes reach the demo), and on demand.

- A run after a publish or a release first asks the live demo's
  `/_demo/health` which commit it runs. It stops when it is the same one
  and an earlier run deployed that commit and passed its smoke check. Each
  run is named `Deploy demo <commit>` after the commit it deploys, since a
  run started by a publish has `main`'s newest commit as its own.
- A run after a publish deploys the commit that publish built. It stops
  when the live demo already runs a newer commit, so the demo never goes
  back, and when the publish pushed no demo image. It fails when the
  registry can't be read, rather than skipping the deploy.
- The Worker reports its version before migrations and smoke checks, so a
  half-finished deploy is retried.
- A repository without the two Cloudflare secrets gets a notice instead of
  a failure.
- With the optional `DISCORD_WEBHOOK_URL` secret (organization or
  repository), each deploy copies it to the Worker secret of the same name,
  which turns on the demo's
  [new-session alerts](../../tools/demo/README.md#discord-alerts). Unset, the
  Worker keeps whatever it has.

#### The daily seed refresh

The demo image carries a pre-seeded library whose store records and Discover
shelves are cached for a day. A container that boots from an older template
fetches them again, so its first pages are slow. The run after each nightly
publish keeps the seed current without moving the demo to newer code:

1. When the live demo already runs the published commit (the run would
   otherwise stop), it checks whether a run in the last 12 hours baked a
   seed: a push (which builds its image), a run after a publish (which
   deploys the image that publish just built) or another refresh. A release
   run doesn't count, since it can deploy an image built days earlier.
2. If none did, it verifies that commit's published demo image as above,
   and stops when there is none. A refresh never builds the release
   binaries.
3. It re-bakes only the seed on top of that image with
   `packaging/demo/Dockerfile.refresh` and the commit's own
   `packaging/demo/bake-seed.sh`, then deploys the result with that commit's
   Worker, as any other deploy.

The refresh rides on the nightly publish rather than a schedule of its own,
because GitHub starts scheduled runs hours late: a separate schedule would
often fire before the nightly deploy and bake a seed that deploy replaces.
A manual run with the **refresh** input checked re-bakes the live commit's
seed at once, without the 12-hour check. Its run is named
`Refresh demo seed`, so it never counts as a deploy of a commit.
It fails, rather than pass having baked nothing, when the refresh can't
run: the live demo reports no commit, or no verified published image fits
that commit. A commit whose image a push deployment built itself has no
published image until the next `Publish images` run, so run that first.

### API token permissions

The API token is scoped to the Workers by name, so it needs these for each
Worker the workflows deploy:

- **Workers, with the Editor role**, scoped to *Individual Workers* and
  naming the Worker (`bookclerk-site`, `bookclerk-diagnostics`,
  `bookclerk-demo`, `bookclerk-link`, `bookclerk-discord`). This is the current Workers permission. The legacy
  *Workers Scripts: Edit* maps to Editor on all Workers, which is broader
  than the deploys need.
- **Zone → Workers Routes → Edit** (Write in the API reference) on the
  `<DOMAIN>` zone, for the custom domain.

`bookclerk-diagnostics` also needs:

- **Account → Workers KV Storage → Edit**, for the deploy that first
  creates its `TRIAGE_BUDGET` namespace (the binding has no id, so wrangler
  creates it). Deploying bindings needs only Editor on the Worker, so this
  can be removed once the namespace exists.
- **Account → D1 → Edit**. The first deploy creates the dashboard's
  `DASHBOARD_DB` database (no id in the binding), and every deploy applies
  its migrations with `wrangler d1 migrations apply`, so this one stays.

`bookclerk-discord` also needs **Account → D1 → Edit**, for the same reasons
(its `ROUTING` database).

`bookclerk-demo` also needs:

- **Account → D1 → Edit**, for the same reasons (its `DB` database).
- **Account → Containers → Edit**, since every deploy pushes the image and
  updates the container application.
- **Account → Turnstile → Edit**, since every deploy finds or creates the
  `bookclerk-demo` widget, keeps its hostnames current and reads its keys
  (`tools/demo/scripts/worker-secrets.ts`).

`bookclerk-catalog` also needs:

- **Workers Editor for all Workers in the account**, not only for
  Individual Workers. Its deploys create and update a Workflow, and
  Cloudflare refused a token limited to named Workers with
  `workflows.api.error.authentication.not_entitled` (code 10105), although
  its API reference lists that role as enough.
- **Account → D1 → Edit**: the first deploy creates its `INTAKE` database, and
  every deploy applies its migrations.
- **Account → Containers → Edit**, since every deploy pushes the images of
  the import jobs and of the text model and updates their container
  applications.
- **Account → Queues → Edit**. Its first deploy creates the queues
  `bookclerk-catalog-embed` and `bookclerk-catalog-transcripts`, and every
  deploy updates their consumers.

`bookclerk-search-words` also needs:

- **Account → Workers R2 Storage → Edit**, since a deploy creates the model's
  bucket and uploads a model that isn't in it.

### First deploy of a new Worker

Editor can't create a Worker; creating one takes the **Admin** role on the
Workers product. So the first deploy of a new Worker needs one of these:

1. Create the Worker in the Cloudflare dashboard first, under its exact
   name (an empty "Hello World" Worker is fine, because the first deploy
   replaces it). Then add it to the token's Individual Workers scope.
2. Or temporarily give the token the Workers Admin role, run the first
   deploy, then remove the role again and add the new Worker to the
   Individual Workers scope.

See
[Workers roles and permissions](https://developers.cloudflare.com/workers/authorization/workers/).

After that, the two base permissions are enough (with Editor on all Workers
for the catalog), plus the per-Worker permissions that every deploy uses: R2
for `bookclerk-search-words`, D1 for `bookclerk-diagnostics`,
`bookclerk-demo`, `bookclerk-discord` and `bookclerk-catalog`, Containers for
the demo and the
catalog, and Turnstile for the demo.

> [!WARNING]
> Renaming a Worker in `wrangler.toml` creates a new Worker. That repeats
> this step and leaves the old one behind, so keep the names as they are.

### Moving to another Cloudflare account

Workers, their D1 databases, KV namespaces, Durable Objects, container
applications and Turnstile widgets can't be moved between Cloudflare
accounts. They are recreated in the new one. None of the `wrangler.toml`
files names a resource id, so a deploy into the new account creates them,
and the workflows read the account only from `CLOUDFLARE_ACCOUNT_ID`. No
workflow changes.

The new account needs **Workers Paid** before the demo can deploy, because
Containers are not on the Free plan. Durable Objects, Workers AI, D1 and KV
work on either plan.

1. Add the `<DOMAIN>` zone to the new account. It stays *Pending* and
   serves nothing until the domain moves, so its DNS records and settings
   (HSTS, minimum TLS version, Hotlink Protection, bot and AI-crawler
   settings, managed headers) can be copied over first. Don't copy the
   records that Worker custom domains and Email Routing create; they are
   made again.
2. Deploy `bookclerk-diagnostics` first, then `bookclerk-demo`, then
   `bookclerk-site` into the new account on its workers.dev subdomain,
   while the old account keeps serving. The demo's `USAGE` service
   binding only reaches a Worker in the same account, so the diagnostics
   Worker must be there first. A first deploy needs the Admin role (see
   [First deploy of a new Worker](#first-deploy-of-a-new-worker)), so the
   staging deploys are made by hand rather than by the workflows. Deploy
   the demo with `--var MAX_LIVE_SESSIONS:0` so it starts no containers.
   Without the `DASHBOARD_APP_*` secrets the diagnostics dashboard stays
   off, and its root answers with JSON. Once each Worker answers, turn its
   workers.dev and preview URLs off again (**Settings > Domains & Routes**),
   so nothing is served twice before the cutover.
3. Copy the data that has to survive: the diagnostics `DASHBOARD_DB`
   (`wrangler d1 export` from the old account, `wrangler d1 execute
   --file` into the new one) and the `OAUTH_KV` namespace, so MCP clients
   stay signed in. The demo's `DB`, the `TRIAGE_BUDGET` namespace and both
   Durable Objects hold only short-lived state and start empty. A trial
   copy can be made at any time, but the copy that counts is made last,
   right before the domain moves, into an emptied database: the old
   collector keeps taking writes until then. Reports that arrive after it
   are still in B2, and the collector's scheduled recovery picks them up.
   Repeat any MCP approval revoked after the final copy, since the copy
   still holds it.
4. Turn DNSSEC off on the old zone and let the old DS record expire.
5. Move the domain. A domain registered with Cloudflare Registrar moves
   with the Registrar's
   [inter-account move](https://developers.cloudflare.com/registrar/account-options/inter-account-transfer/),
   which the new account accepts. Elsewhere, change the nameservers at
   the registrar to the ones the new zone shows. Only the registration
   moves; the zone in the old account becomes *Moved Away*.
6. As soon as the new zone is *Active*, attach the custom domains
   (`<DOMAIN>`, `demo.<DOMAIN>`, `diagnostics.<DOMAIN>`). The old
   account's custom domains stop answering when the zone moves, and a
   custom domain can only be added on an active zone, so the sites are
   unreachable between the two. With HSTS preloaded, browsers refuse the
   site in that window rather than warn, so do it at a quiet hour.
7. Replace `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` with a token
   from the new account that has the
   [permissions above](#api-token-permissions), then run the three deploy
   workflows by hand. Turn Web Analytics, Email Routing and DNSSEC back on
   for the new zone.
8. Once everything has run cleanly for a while, delete the old Workers,
   databases, namespaces, container application, Turnstile widget and API
   token.

> [!NOTE]
> Sealed CI reports made before the move can't be opened afterwards. Their
> key, `SEALED_REPORTS_KEY`, exists only as a secret on the old Worker and
> can't be read back, so the first deploy in the new account makes a new
> one. The old reports expire within 90 days anyway (see the
> [sealed CI reports ADR](../adr/sealed-ci-reports.md)). Demo sessions and
> dashboard sign-ins also end, since `SESSION_KEY` and the dashboard
> sessions are new.

## IndexNow

`indexnow.yml` tells search engines which pages of the website are new or
changed, through [IndexNow](https://www.indexnow.org). Bing, Yandex,
Seznam, Naver and Yep share what it receives, so they need not wait to
recrawl the site.

It runs after each `site-deploy` run, daily, and on demand. A docs publish
needs no run of its own: the site shows published docs only once
`site-deploy` has run after it (see
[The website follows each publish](#the-website-follows-each-publish)), and
that deploy starts this workflow.

1. It reads every URL that the live `/sitemap.xml` index lists, and gives
   each one a fingerprint: its `<lastmod>`, or a SHA-256 of the page as
   Markdown for pages without one.
2. It compares them with the snapshot that the previous run kept as the
   `indexnow-snapshot` artifact. URLs that are new, changed or no longer
   listed are submitted, each at most once per UTC day. A change made after
   that day's submission waits for the next day's run. A dated page
   submitted on the day it is dated is submitted once more on a later day,
   since its date cannot show a second change that day.
3. Only once IndexNow accepts the URLs does it save the new snapshot, so a
   failed run is retried in full.

With no snapshot (the first run, or 90 days without an accepted run) only
pages whose sitemap `<lastmod>` is today or one of the 7 days before are
submitted, and every listed URL becomes the snapshot the next run compares
against. Search engines learn the older and undated pages from the sitemaps.

> [!NOTE]
> The snapshot is an artifact rather than an Actions cache entry. CI's
> build caches fill the repository's cache quota and push small entries out
> within minutes, so a cached snapshot was often missing and every URL was
> submitted again.

- **Setup.** Set the repository or organization variable `INDEXNOW_KEY` to
  8 to 128 letters, digits or `-`, for example `uuidgen | tr -d -`. The key
  is public by design: `site-deploy.yml` serves it as
  `https://<DOMAIN>/<key>.txt`, and IndexNow fetches that file to check that
  a submission came from the site. Deploy the site once, then run the
  workflow by hand.
- **Forks.** Without the variable the job is skipped, and the site has no
  key file.
- **Skipped runs.** A run warns and submits nothing when the site cannot
  be reached, the key file is missing, a section sitemap cannot be read, or
  `/sitemap.xml` is the build's fallback (the docs dates could not be read).
  An undated page that cannot be fetched keeps its previous fingerprint,
  with a warning. A refusal from IndexNow fails the run.
- **Locally.** In `tools/site`, run
  `INDEXNOW_KEY=<key> INDEXNOW_DRY_RUN=1 node indexnow-run.ts in.json out.json`
  to list the URLs that would be submitted, with no key file needed.

> [!NOTE]
> Cloudflare's Crawler Hints also sends IndexNow signals, but only for
> responses that miss the zone's cache. The docs pages are rendered by the
> Worker and skip that cache, so Crawler Hints covers the static files only.

## Next steps

- [Continuous integration](ci.md): the checks these workflows build on.
- [Fuzzing](fuzzing.md): the crash triage that shares the App and the
  bundle keys.
- [Release packaging](packaging.md): the workerd pin bump the App
  proposes.
