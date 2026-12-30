# Licensing and the CLA

This page says which license covers each part of Bookclerk, what you agree
to when you contribute, how the CLA check works, and how the Bookclerk name
may be used. The reasons behind these choices are in
[ADR: Project licensing](../adr/licensing.md) and
[ADR: FDK AAC and the license exception](../adr/fdk-aac-exception.md).

> [!NOTE]
> This page describes the project's licensing. It is not legal advice.

## Which license covers what

| Part | License |
| --- | --- |
| Everything not listed below: the hosts, helpers, built-in plugins, web app, tools and docs | [AGPL-3.0-or-later](../../LICENSE) |
| `bookclerk-plugin-sdk`, `bookclerk-plugin-abi` (including `plugin.capnp`), `bookclerk-plugin-abi-sql`, `bookclerk-plugin-abi-wire`, `bookclerk-plugin-manifest` and `bookclerk-paths` | MIT OR Apache-2.0 |
| The TypeScript and Python SDKs under `packages/` | MIT OR Apache-2.0 |
| The example plugins under `examples/` | MIT |
| `bookclerk-naming`, ported from Libation | GPL-3.0-only |
| `match_score` in `bookclerk-enrich`, ported from audiobookshelf | GPL-3.0-only |
| `normalize` in `bookclerk-resolve`, ported from audiobookshelf (title and author cleaning moved out of `match_score`) | GPL-3.0-only |
| Vendored code under `third_party/` and fonts under `ui/public/fonts/` | Their own licenses, next to them |
| The Thema scheme and the BISAC to Thema mapping, in `crates/bookclerk-genres/vocab/editeur/` | [EDItEUR's licence](https://doi.org/10.4400/nwgj) |
| `bookclerk-sentencepiece`, ported from the SentencePiece Lite runtime | Apache-2.0 |
| The WMA decoders in the media worker, the `karbon-audio-lgpl` crate (ported from FFmpeg) | LGPL-2.1-or-later |
| FFmpeg, which `bookclerk-libav` downloads and builds for tests on Linux only; no package holds it | LGPL-2.1-or-later |
| The AAC encoder and decoder in the media worker, the `fdk-aac-rs` crates (Fraunhofer's FDK AAC library, ported to Rust), and the C library itself, which tests on Linux compare them with (`fdk-aac-sys`) | [Software License for The Fraunhofer FDK AAC Codec Library for Android](https://android.googlesource.com/platform/external/aac/+/refs/heads/main/NOTICE) |
| The embedding models published as model packs (built from upstream files by `scripts/model_packs.py`, not in the repository): bookclerk-a8m-1, trained by the project from bekko-embedding-v1-a8m (MIT, © hotchpotch), whose notice travels with it. Sentences from [Tatoeba](https://tatoeba.org/) (CC BY 2.0 FR) and debates from [Europarl](https://www.statmt.org/europarl/) kept it steady in training; `components.toml` credits both | MIT |
| The speech models published as model packs (the published files with a description added by `scripts/model_packs.py`, not in the repository): parakeet-tdt-v3, NVIDIA's Parakeet TDT 0.6b v3 | CC-BY-4.0 |
| whisper-large-v3-turbo, OpenAI's Whisper large-v3-turbo, published as a model pack (graphs made by `scripts/model_packs.py` from the full-precision ONNX export, with 8-bit weights and one added output; not in the repository) | MIT |

The plugin SDKs and everything a third-party plugin built on them links
are permissive so plugin authors can license their plugins however they
like. They use the MIT OR
Apache-2.0 dual license (the user picks either; Apache-2.0 adds an explicit
patent grant), with both texts next to each package. A plugin runs as a separate,
jailed process and talks to the host only over the plugin ABI, so the
project does not treat plugins as derivative works of the host.

Code ported from a GPL-3.0 project is a derivative of it and keeps that
license. GPL-3.0 and AGPL-3.0 both allow combining the two (section 13 of
each), so Bookclerk ships as one program. Mark a new port the same way:
set the crate's `license` field, and say in the module docs where it came
from and which license it keeps.

The AGPL can be combined with the LGPL, which asks that people can use a
changed version of the library. `Cargo.lock` names the exact
`karbon-audio-lgpl` source a release links, and Bookclerk's own source is
offered with every release. To build the media worker with a changed copy,
point Cargo at it with a `[patch.crates-io]` entry in the workspace's
`Cargo.toml` and build as usual.

FDK AAC's license is free, but the GPL and AGPL can't be combined with it.
Bookclerk's own code therefore carries an additional permission under
section 7 of the AGPL that allows it. The text is in the
[README](../../README.md#license) and in
`packaging/notices/texts/fdk-aac-exception.txt`, and a test keeps the two
the same. The permission can't cover code ported from other projects under
the GPL alone, so the two never meet in one program:

- Only `bookclerk-media-worker` links `bookclerk-codecs`, the crate with FDK
  AAC. Other crates may use it as a dev-dependency, because tests aren't
  published.
- The media worker links no crate with ported GPL code. What it shares with
  the hosts goes in a crate of its own, as `bookclerk-language` does.

`cargo package-notices --check` reads both from Cargo and fails when a
program links FDK AAC and a crate whose `license` holds a GPL part.

Every crate states its license in `Cargo.toml`. A new crate inherits
AGPL-3.0-or-later from `[workspace.package]` unless it is plugin-facing.
First-party storefront guests are part of Bookclerk and also link
AGPL-licensed crates such as `bookclerk-storefront`,
`bookclerk-scan-delta` and `bookclerk-audible-catalog`; those crates are not
plugin-facing, and third-party plugins link only the SDK crates above.

## License files in packages

Every package holds four files at the top of its bundle: the desktop
installers, the server package, the release archives and the `bookclerk` and
`bookclerk-demo` images. The `bookclerk-dev` image holds only build tools, not
Bookclerk, so it has none.

| File | What |
| --- | --- |
| `LICENSE` | The project's license |
| `TRADEMARK.md` | The trademark policy |
| `THIRD-PARTY-NOTICES.txt` | The FDK AAC exception, then each third-party component in the package, its license and copyright, and the license texts |
| `SBOM.cdx.json` | A bill of materials in CycloneDX form: the same components with their versions, licenses and package URLs |

`crates/bookclerk-dev/src/notices.rs` writes the notices while a package is
built, from what that package contains, and `sbom.rs` beside it writes the bill
of materials from the same list:

- **Rust crates** linked for the package's target and features, from
  `cargo tree`, with every license file in the crate's source. That includes
  the C libraries a crate carries. A crate whose files hold no license terms
  gets the standard text of its license and a line with its authors.
- **npm packages** in the web app, from the list Vite writes to
  `ui/dist/third-party-licenses.json`, and in a plugin, from the
  `third-party-licenses.json` in the plugin's folder.
- **Everything no lockfile names**, such as `workerd` and the fonts, from
  [`packaging/notices/components.toml`](../../packaging/notices/components.toml).
  Each entry names the workspace crates, or the npm package of a `workerd`
  plugin, that bring the component into a package.

Each archive of `cargo package-plugins` has the same four files, and its
notices list only what that plugin contains. A plugin that bundles npm
packages commits `third-party-licenses.json`, which its build writes beside
the bundle (`licenses.ts` in the `scripts/` folder of `notifier-email`). CI rebuilds it with
the bundle and compares.

The bill of materials holds no date and no random id, so the same source makes
the same file. The `bookclerk` image has a second one,
`SBOM-system.cdx.json`, for its Debian packages
(`packaging/docker/system-sbom.sh`).

Packaging fails when a component has no license text or a bundle lacks one of
the files. The checks of the finished packages and images look for the files
again. CI also runs this, which builds no package:

```sh
cargo package-notices --check      # every target, package and plugin archive
cargo package-notices --out <folder>   # write the files to read them
```

The second command needs the built web app (`npm run build` in `ui/`).

### When the check fails

- **A crate has no license text.** Add the standard text to
  `packaging/notices/texts/` and to `STANDARD_TEXTS` in `notices.rs`. First
  check that the license can be combined with the AGPL.
- **A program links FDK AAC and a crate that does not allow it.** Move
  what the media worker needs into a crate without the ported code, or drop
  the dependency that brought `bookclerk-codecs` into a host.
- **A plugin's `third-party-licenses.json` is missing or out of date.** Run
  `npm run build` in the plugin's folder. A plugin that starts to bundle npm
  packages needs a build that writes the file, as `notifier-email` has.
- **You add a downloaded library, a font or ported code.** Add an entry to
  `components.toml`.
- **`workerd` moves to another version.** Its version follows the pin by
  itself. Its texts, in `workerd.txt`, change only when `workerd` takes on
  another library, so compare its dependencies from time to time.

## EDItEUR's Thema files

`bookclerk-genres` compiles in two files that EDItEUR publishes, the English
Thema scheme and the BISAC-to-Thema mapping.
[Its licence](https://doi.org/10.4400/nwgj) lets anyone use them and pass on
copies free of charge, on conditions that shape how the repository keeps
them:

- **Unmodified.** Shortening or changing them needs EDItEUR's written
  permission. The files are byte for byte the published ones, and a test
  checks their SHA-256. The matcher reads what it needs from them when it
  first runs.
- **Attributed.** The licence and the copyright line are in every package's
  notices.
- **Kept current.** `editeur-files.yml` compares them each month with the ones
  on [EDItEUR's Thema page](https://www.editeur.org/151/Thema/) and files an
  issue when one is replaced.

To take a new version:

1. Run `python3 scripts/editeur_files.py --update`.
2. Change the file names in `crates/bookclerk-genres/src/editeur.rs`.
3. Run `cargo test -p bookclerk-genres`. It fails when the vocabulary lists a
   Thema code the new version no longer has.

## What the AGPL asks of people who run Bookclerk

You can use, change, share and sell Bookclerk. If you distribute it, or let
people use a modified version over a network (for example, a hosted
Bookclerk), you must offer those users the source of your version under the
same license. Running an unmodified release for yourself or your household
asks nothing extra.

## Contributing: the CLA

Contributions are accepted under the
[Contributor License Agreement](../../CLA.md). You keep the copyright; you
give the project a broad license to your contribution, including the right
to offer it under other licenses later.

To sign:

1. Open your pull request.
2. The **CLA** check comments with a link to the agreement.
3. Read it, then post this exact comment on the pull request:

   ```text
   I have read the Bookclerk CLA and I agree to it.
   ```

4. The check reacts with 👀 when it sees your comment and 👍 once your
   signature is recorded, then passes. You never need to sign again.

If someone else in the pull request has not signed, the check stays red
until they do. Comment `@bookclerk recheck` to run it again. The mention
names the bot that reports the check, so the command can't be confused with
another tool's; any other comment containing "recheck" is ignored.

## The CLA check

The `CLA` workflow (`.github/workflows/cla.yml`) runs
`scripts/cla_check.py` on every pull request and on signature and
`@bookclerk recheck` comments. It checks out only the default branch and reads the
pull request through the API, so pull request code never runs with its
token.

Pull request events reach it in two steps, so the repository never needs
`pull_request_target`, which GitHub blocks by default on public
repositories:

1. The `CLA trigger` workflow (`.github/workflows/cla-trigger.yml`) runs on
   `pull_request`. It does nothing and gets a read-only token, like any
   other check on a fork pull request.
2. When it completes, the `CLA` workflow runs on `workflow_run` from the
   default branch, with the tokens it needs to comment and record
   signatures. It finds the pull request from the head commit, branch and
   repository that GitHub records for the trigger run, and takes nothing
   else from it.

A newer event on the same pull request cancels a trigger run still waiting
or running, and the `CLA` workflow ignores a cancelled trigger run, because
the newer one starts the check again. A trigger run cancelled by hand leaves
no check until someone comments a recheck.

A pull request that edits or deletes the trigger can only delay the check
or keep it from running, and a required **Bookclerk CLA** check that never arrives
keeps the pull request from merging.

> [!NOTE]
> When a fork pull request's workflows wait for a maintainer's approval
> (the repository's setting for first-time contributors), the trigger
> waits too, so the check and its comment appear once a maintainer
> approves the run. A signature comment still runs the check straight
> away.

Who must sign:

- The pull request author, the GitHub account linked to every commit, and
  every account a commit credits with a `Co-authored-by:` line. Everyone
  signs, maintainers and organization members included.
- Only tools are exempt. The project's bots (`dependabot[bot]`,
  `bookclerk[bot]` and `github-actions[bot]`) are recognized by their
  account id, account type and login (`BOT_ALLOWLIST` in the checker), never
  by the name in a commit, which anyone can set. A login alone is not
  enough, because a freed one can be registered again. The account of an AI coding assistant, whether a commit names it as
  the author or credits it as a co-author, is recognized by its address
  (`ASSISTANT_EMAILS` in the checker), which only that account can own.
  The pull request author still signs for what they submit.
- People are matched by GitHub account id, so a signature survives a
  renamed account.
- A commit whose author email belongs to no GitHub account fails the check,
  because nobody can sign for it. Add the email to your account, or amend
  the commit with an email it already has.
- A co-author whose email belongs to no account does not fail the check.
  The pull request author's signature covers only rights the author can
  grant. Section 4 of the CLA asks them to name work that is not their own,
  but naming it is not permission. Before merging such work, a maintainer
  checks that the co-author's rights were granted, or keeps the
  third-party license the work came under.
- A signature comment counts only from someone the pull request needs a
  signature from, and must be the sentence above exactly; spaces or line
  breaks around it are ignored. Every run reads the whole comment history,
  so a signature posted while another run was busy still counts.
- Each signature records a permalink to the CLA text it accepts
  (`claUrl`): `CLA.md` at the last commit on `main` that changed it. A
  later edit to `CLA.md` gives later signers a new link, so it does not
  blur what earlier signers agreed to, and there is no version number to
  bump by hand.
- The check runs when a pull request is opened, pushed to, reopened or
  closed, and when it moves to another base branch, because the new base can
  bring in commits from other authors without changing the head commit.

The result is the **Bookclerk CLA** check run on the pull request's head commit,
and one comment that lists who still has to sign, edited in place. Both
come from the [automation App](automation.md#automation-app), or from
`github-actions[bot]` in a repository without the App. Because the check is
a check run created through the Checks API rather than a commit status,
GitHub lists it under the App's own heading, with the App's name and logo,
like any other App's checks. While a check runs, it is in progress with
"Checking signatures…"; it then says who is left ("1 still to sign.") or
"Everyone has signed.", and **Details** opens the workflow run. To run it
again, press **Re-run** on the check or comment `@bookclerk recheck`. The
button needs no webhook: GitHub starts the `CLA` workflow for a re-run of a
check run that another App created. The comment also names who signed on
the pull request ("Signed on this pull request: @alice."). The check's own
page repeats that comment, and its duration runs from when the check
started to its verdict. GitHub's mobile app does not show an App's check
page and offers to open it in a browser; only GitHub Actions jobs list
steps there. Merge
queue runs report a passing **Bookclerk CLA** check, because each pull request
passed it to enter the queue.

Commits that already carry a **Bookclerk CLA** commit status, from before
the check became a check run, get each verdict as a status too. GitHub
requires both a check run and a status of a required name to pass, so the
old status would otherwise keep those pull requests blocked. A pull request with more than 250 commits
cannot be checked and fails closed.

The check belongs to the commit, not to the pull request. When other open
pull requests have the same head commit (from another author, or against
another base), the check passes only when every one of them passes, so
nobody can borrow a signed contributor's result. When one of them is
closed, the others decide the check again. When one is pushed to, the
commit it left keeps its last check until one of the others is checked
again; comment `@bookclerk recheck` there. More than 10 such pull requests fail
closed.

> [!NOTE]
> Anyone can open a pull request on the same head commit as yours and turn
> your check red. The check's comment names that pull request. A maintainer
> closes it, and the check is decided again without it; comment
> `@bookclerk recheck` if it is not.

Signatures are recorded in `signatures/cla.json` on the `cla-signatures`
branch, so recording one needs no pull request and no bypass of the main
branch rules. The branch holds only that file and shares no history with
`main`. The first signature starts it with a commit that has no parents
and no signer, holding an empty signature file, a `README.md` that says
what the branch is and how to set the check up in another repository, and
a `setup-rulesets.sh` that protects it (both copied from
[`scripts/cla_branch/`](../../scripts/cla_branch/README.md)). The signature
itself, and each later one, is one more commit on top, so no signer's name
is attached to the README or the script. Every commit is made
through the API by the [automation App](automation.md#automation-app), so
GitHub signs it for the App and nothing else needs to push there. Until the
branch exists, nobody has signed, so every pull request that needs a
signature fails the check.

Setup, once, by a repository administrator:

1. Don't create the `cla-signatures` branch yourself; the first signature
   creates it. To start over, delete the branch while its rulesets are
   disabled (or before you add them). Every signature on it is lost, so
   contributors sign again.
2. Make sure the automation App's secrets are set (see
   [the automation App](automation.md#automation-app)). Without them
   the check still decides and reports as `github-actions[bot]`, but it
   cannot record a new signature and reports an error instead.
3. Add two branch rulesets targeting `cla-signatures`, by hand or with
   `bash scripts/cla_branch/setup-rulesets.sh OWNER/REPO APP_SLUG` run
   with your own GitHub CLI login (the App never needs the Administration
   permission). A bypass exempts an actor only from the ruleset that lists
   it, so splitting the rules lets the App add commits while nobody, the
   App included, can rewrite them:
   - **Restrict creations** and **Restrict updates**, with only the
     automation App on the bypass list, so only the App can add commits.
   - **Restrict deletions**, **Block force pushes**, **Require linear
     history** and **Require signed commits**, with an empty bypass list.
     The App's commits already meet these, because each is one
     GitHub-signed commit on top of the branch.

   Every run of the check reads the rules that apply to `cla-signatures`
   and posts a workflow warning naming any of these that is missing.
4. After the check has run on a pull request, add the **Bookclerk CLA** check to the
   required checks in the main branch ruleset, with the automation App as
   its expected source, so no other app that can post checks or statuses
   can satisfy it. The `CLA check` job is only the workflow that reports it.
   A required check pinned to an App is met by that App's check run or
   commit status of the same name, so switching between the two needs no
   ruleset change.

> [!NOTE]
> When the check moves to another source (from GitHub Actions to the App,
> say), set the required check to **any source** first, merge the change,
> then pin the new source. A pinned source that never reports blocks every
> pull request.
>
> When the check's name changes (`CHECK_NAME` in `scripts/cla_check.py`),
> swap the required check right after the change merges. Every run uses the
> default branch's checker, so the change's own merge queue run still reports
> the old name, and open pull requests report the new one only once they are
> checked again (push, or comment `@bookclerk recheck`).

## The Bookclerk name and logo

None of the licenses grants trademark rights. The name, logo and mark are
covered by the [trademark policy](../../TRADEMARK.md), which the AGPL allows
as an additional term under section 7(e). In short: talk about Bookclerk and
redistribute unmodified releases freely, and give forks and modified hosted
versions a different name.

## Next steps

- Read the [Contributor License Agreement](../../CLA.md) before your first
  pull request.
- Read the [trademark policy](../../TRADEMARK.md) before naming a plugin,
  fork or service.
- See [Plugins](../plugins/README.md) to start building on the MIT OR
  Apache-2.0 SDKs.
