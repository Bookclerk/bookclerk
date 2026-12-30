# Release packaging

This page explains how Bookclerk is packaged: what ships in a platform
release, how the pinned Cloudflare `workerd` binary is kept current, the
plugin author tools, and how to build the archives yourself.

Platform installs, crates.io plugin installs and CI all use the same
artifact layout (see [Plugin registry](../plugins/registry.md)).

## What pulls from crates.io?

| Artifact | crates.io role | Installed automatically? |
| --- | --- | --- |
| **Host** (`bookclerk`, `bookclerkd`) | Not on crates.io today | No: an OS installer or GitHub Release |
| **Platform plugins** (`sqlite`, `local`, `embedder`, `media_download`, `metadata_files`) | May publish metadata crates later | **Bundled** in the platform install (`cargo package-platform`) |
| **Storefront plugins** (Audible, Libro, …) | A discovery index, when published | **Opt-in**, through `bookclerk plugins install` (which records a library install) |

crates.io is a **catalog**, not a runtime dependency resolver. Nothing is
compiled from crates.io on the operator's machine.

A crate with the name of a platform plugin is not that plugin: the host's
private grants for `sqlite` and `local` need the key the platform install
records. The PostgreSQL adapter (`bookclerk-plugin-database-postgres`) is
installed separately, so for it the crates.io name counts. Publish that
name, or reserve it, before a release lets people install it from there.

- `bookclerk plugins search` works today.
- `bookclerk plugins install` resolves a **prebuilt HTTPS archive** from
  the package's artifact URLs, verifies it, and records it as an installed
  version. Each host then fetches the archive for its own target, verifies
  its payload digest, and materializes it (see
  [Installing plugins](../server/plugins.md#installing-plugins)).

## What a platform release contains

A platform release ships, so a fresh install works without storefronts
or a Rust toolchain:

- the hosts;
- `bookclerk-jail`, `bookclerk-workerd` and `bookclerk-media-worker`;
- the pinned Cloudflare `workerd` binary;
- the platform plugins (sqlite, local, embedder, media_download and metadata_files) under
  `plugins/<plugin-key-fs-id>/`, recorded in `install-ledger.json`;
- the web app, in `ui/dist`;
- `LICENSE`, `TRADEMARK.md`, `THIRD-PARTY-NOTICES.txt` and `SBOM.cdx.json` (see
  [License files in packages](licensing.md#license-files-in-packages)).

This bundle is the one source of every package: the desktop app's runtime, the
server package and the container image are each made from it.

On startup the host installs those bundled plugins from the `plugins/`
folder beside its executable into `$BOOKCLERK_FILES_DIR/plugins/`, and
stamps its own ledger. So any files folder works with a release, including
a container volume (see [Running Bookclerk → Docker](../server/operations.md#docker)).

`cargo build-app --platform` and `cargo ensure-workerd` fetch the pinned
`workerd` into `target/<profile>/`. The download is tried up to four times,
waiting 2, 4 and 8 seconds between tries, when the connection drops, a try
takes longer than five minutes, or the server answers 5xx, 408 or 429. Any
other answer, a redirect loop, or a digest that does not match the pin fails
at once. Reference Echo examples are never
packaged.

### Cloudflare `workerd` pin

The release tag and per-architecture sha256 digests live in
[`crates/bookclerk-workerd/workerd-pin.json`](../../crates/bookclerk-workerd/workerd-pin.json).
The Rust `pin.rs`, the SDK stub copies and the pinned date quoted in
[plugin.toml](../plugins/manifest.md#workerd) are generated from it by
`scripts/sync-workerd-pin.py`.

> [!IMPORTANT]
> Don't float "latest" on every `cargo dev`. Hosts and packages must share
> one audited binary.

A daily GitHub Actions job (`.github/workflows/workerd-pin-bump.yml`)
proposes bumps:

1. `scripts/bump-workerd-pin.py` picks the newest Cloudflare `workerd`
   release that is at least **7 days** old. That is the same supply-chain
   cooldown as Dependabot's `cooldown.default-days: 7` in
   `.github/dependabot.yml`. It writes `workerd-pin.json`, then
   regenerates `pin.rs` and the SDK stubs.
2. The `test` job makes the same bump, installs `capnproto` (needed to
   compile `plugin.capnp`), rebuilds `bookclerk-workerd`, runs
   `cargo ensure-workerd`, then runs `scripts/test-workerd-echo.sh` against
   the Echo workerd example guests. It runs a binary nobody has reviewed
   yet, so it holds no secret and hands nothing on.
3. The `publish` job makes the bump once more with
   `scripts/ci/workerd-bump.sh` and stops unless the resulting git tree is
   the one step 1 chose. It then opens `deps/workerd-pin` with the
   automation App token and turns on auto-merge, so the merge queue lands it once its required checks pass
   (see [Automation App](automation.md#automation-app)).

To check by hand, without writing anything:

```sh
python3 scripts/bump-workerd-pin.py --check --cooldown-days 7
python3 scripts/sync-workerd-pin.py --check
```

#### The Pyodide bundle

Python isolates load the Pyodide runtime bundle when they start. workerd
would download it on its own connection, but the jail gives workerd no
network, so the bundle is pinned too: `pyodide_bundle` in
`workerd-pin.json` names the file and its sha256.

- `cargo ensure-workerd` (and every caller of `ensure_workerd`) downloads it
  from `pyodide-capnp-bin.edgeworker.net` into `pyodide-bundles/` beside the
  binary and checks the digest. Platform packages carry the same directory.
- The launcher passes that directory to workerd with
  `--pyodide-bundle-disk-cache-dir`, and the gateway jail may only read it.
- A Python plugin refuses to start, naming the missing path, when the bundle
  is not there.

Each workerd release names its own bundle, so a pin bump moves both.
`scripts/bump-workerd-pin.py` reads `build/python_metadata.bzl` from the
release's source tree and takes the bundle with the same Pyodide version and
date as the pinned one, together with its sha256.

When the release lists no such bundle, the bump stops with an error and
changes nothing. To move to another Pyodide version:

1. Choose one of the bundles in that release's `build/python_metadata.bzl`.
   A plugin's compatibility date and flags decide which one workerd asks for.
2. Put its file name and its sha256, as hex digits, under `pyodide_bundle` in
   `workerd-pin.json`. The file name is
   `pyodide_<pyodide_version>_<pyodide_date>_<backport>.capnp.bin`.
3. Run `python3 scripts/bump-workerd-pin.py --write`. It finds the chosen
   version now and updates the release, the bundle and the generated files.

A Python plugin that needs another bundle than the pinned one fails to start,
and its error names the bundle URL workerd asked for.

### Plugin author tools (`check` / `fmt` / `sync-embed` / `package` / `smoke`)

Each language SDK bakes in the same authoring CLI, so there is no
multi-architecture tool binary to ship. Commands and flags match across
languages, and each SDK is **self-contained** for its workerd guest
language (embedding and runtime settings):

| Launcher | Example |
| --- | --- |
| Rust | `cargo plugin -- check .` / `cargo plugin -- smoke .` / `cargo plugin -- test .` / `cargo plugin -- package --out dist .` |
| TypeScript | `npx bookclerk-plugin check .` / `npx bookclerk-plugin smoke .` |
| Python | `python -m bookclerk_plugin_sdk check .` / `python -m bookclerk_plugin_sdk smoke .` |

`smoke`:

1. Downloads the pinned Cloudflare `workerd` binary. TypeScript and Python
   don't need the Rust `bookclerk-workerd` launcher.
2. Materializes Cap'n Proto and the bridge, including a per-isolate
   `BRIDGE_TOKEN`.
3. POSTs `describe` (plus the role's `health` route) with
   `Authorization: Bearer …`.

`test` (Rust CLI only) runs the plugin's own suite once per database
capability profile; see
[Database limits](../plugins/database-limits.md#the-suite-under-every-profile).

The Rust CLI lives in the **`bookclerk-plugin-tools`** crate (`cargo plugin`
runs its `bookclerk-plugin` binary), and uses the `bookclerk-workerd`
library for `smoke`. Guest plugins depend only on `bookclerk-plugin-sdk`,
so they never pull in workerd download dependencies.
`scripts/sync-workerd-pin.py` keeps the pin and bridge copies in sync
(`--check` in CI).

**Workerd packaging.** Authors import the language package
(`@bookclerk/plugin-sdk/workerd`, `bookclerk_plugin_sdk.workerd`), and
`bookclerk-workerd` injects those modules into the isolate.

- The Python SDK also requires, and writes,
  `compatibility_flags = ["python_workers", "disable_python_external_sdk"]`
  for `.py` mains.
- The optional `sync-embed` vendors SDK sources for offline trees.

The shared contracts are
[`plugin.capnp`](../../crates/bookclerk-plugin-abi/schema/plugin.capnp),
[`plugin-toml.json`](../../crates/bookclerk-plugin-abi/schema/plugin-toml.json),
and the fixtures under
[`crates/bookclerk-plugin-abi/fixtures/tools/`](../../crates/bookclerk-plugin-abi/fixtures/tools/).

## Local packaging (current OS/arch)

Platform and host bundles need `ui/dist`. `cargo package-hosts` rebuilds it when the
SPA sources are stale, or run `cd ui && npm ci && npm run build`.

```sh
cargo package-plugins      # product plugin archives (no examples) → target/dist/plugins/
cargo package-hosts        # hosts + jail + media-worker + bookclerk-workerd + workerd → target/dist/
cargo package-platform     # hosts + helpers + pinned workerd + platform plugins → target/dist/
cargo package-desktop      # the desktop app's installers → target/release/bundle/
cargo package-server       # the Linux server's .deb → target/release/bundle/server/
cargo package-notices --check   # every package can carry its license notices; builds none
```

Archive names follow the [Plugin registry](../plugins/registry.md):

```text
bookclerk-plugin-source-audible-0.1.0-linux-x64-gnu.tar.gz
bookclerk-platform-0.1.0-linux-x64-gnu.tar.gz
```

Each output folder includes `SHA256SUMS*` files for verification.

## Container images

[`.github/workflows/images-publish.yml`](../../.github/workflows/images-publish.yml)
publishes three images to `ghcr.io/<owner>/`, where `<owner>` is the
repository's owner. A fork publishes to its own namespace with its own
`GITHUB_TOKEN`.

| Image | Built from | Architectures |
| --- | --- | --- |
| `bookclerk` | `packaging/docker/Dockerfile` | `amd64`, `arm64` |
| `bookclerk-dev` | `.devcontainer/Dockerfile` | `amd64`, `arm64` |
| `bookclerk-demo` | `packaging/demo/Dockerfile` | `amd64` |

The `bookclerk-dev` image carries inline cache metadata, so the Dev
Container's `build.cacheFrom` reuses its layers. The demo image builds on
the production builder and runtime, all three in one build from
[`packaging/demo/docker-bake.hcl`](../../packaging/demo/docker-bake.hcl).
That build links with thin LTO and parallel codegen units. Shipped images
keep `Cargo.toml`'s fat LTO: `packaging/docker/Dockerfile` takes the
settings as build arguments that default to it. The demo's sample-data
seed links the host's library crates, so it builds with exactly the
package set `cargo package-platform` built (`cargo build-app --platform
--print`), where those crates are already compiled. The storefronts build
in a separate Cargo invocation, because building them beside the seed
would change those crates' features and recompile them. The demo image's
last stage seeds the demo library at build time
(`packaging/demo/bake-seed.sh`): it runs the seed and `bookclerkd` with
network access to the storefronts' public catalogs, downloads the default
embedding model and embeds the sample library with it, downloads the covers
a new session shows first into the cover cache, then strips every
per-container secret, so building the demo image needs outbound network
(see [`tools/demo/README.md`](../../tools/demo/README.md)). The model
ships as a layer of its own (`/opt/bookclerk/models`, 120 MB), which a
seed refresh reuses, and the build fails when the model could not be
installed, so a demo never ships without it.
The bake ends by starting `bookclerkd` on a copy of the library in another
folder, as a container does, and fails when a plugin does not start there.
The hosted demo's deploy pulls the
published demo image without signing in, so the package must be public.
When the image for the deployed commit exists and its attestation
verifies, the deploy uses it instead of building it again. Otherwise a
push or manual deploy builds the image itself, and a deploy started by a
publish that pushed no demo image stops (see
[The demo deploy](automation.md#the-demo-deploy)).

Each architecture builds on a native runner and is checked before it is
pushed, then the architectures are joined into one index:

- The production image boots twice through `packaging/docker/smoke.sh`. Its
  own [health check](../server/operations.md#health-check) must call it
  healthy, and its owner must be able to use it (see
  [Using a new library](#using-a-new-library)). The script also looks for the
  [license files](licensing.md#license-files-in-packages) in it. The demo's
  build checks for them itself.
- The Dev Container's tools run as the dev user.

A fat-LTO release build links `bookclerkd` last, on its own
(`links_daemon_last` in `crates/bookclerk-dev/src/plugins.rs`). That link
peaks near 11 GiB and the CLI's near 5 GiB. Run side by side with the
helpers' links, they outgrow the 16 GiB runner, and the job can end with "The
hosted runner lost communication with the server". `bookclerk-dev` therefore
builds every library and every other binary first, then runs the same build
again, which only has `bookclerkd` left to link. Builds with thin LTO, such as the
demo's, stay one step. A platform build on your own computer gets the same
order.

The production build also gives an arm64 runner 16 GiB of swap first
(`.github/actions/image-build`), because those runners have none of their
own. A build that still overflows memory then finishes slower instead of being
stopped mid-link, which would cancel the nightly publish and leave the demo on
an older commit. The amd64 runners keep their own 4 GiB of swap.

### Tags

- **`sha-<12 hex>`**: built from that `main` commit, and never moved. The
  per-architecture `sha-<12 hex>-<arch>` tags are the index's inputs.
- **`edge`**: the newest build from `main`.
- **`<version>`, `<major>.<minor>`, `<major>`, `latest`**: added when a
  `v<major>.<minor>.<patch>` release is published and its files
  [check out](#preparing-a-release), by retagging that
  commit's images, by the digests that were tested. Leading zeros and suffixes are
  refused by `scripts/image_release_tags.py`.

### When it runs

The workflow runs:

- nightly when `main` has moved (an image already published from that
  commit, with [provenance](#provenance-and-permissions) that proves it, is
  not rebuilt);
- on a published release whose commit is on `main` (see
  [release tags](#release-tags));
- on `main` pushes that change the Dev Container's inputs;
- by hand (a run on any branch but `main` is a dry run).

A pull request that changes the workflow,
[`.github/actions/image-build`](../../.github/actions/image-build/action.yml)
or `scripts/image_release_tags.py` builds and checks every image with a read-only token, and pushes nothing.
Both paths run the same build steps from that action.

### Provenance and permissions

Every published index gets a GitHub build-provenance attestation. It is
signed through Sigstore with the workflow's OIDC identity and stored in the
registry. To check one, replace `<owner>` with the repository's owner:

```sh
gh attestation verify oci://ghcr.io/<owner>/bookclerk:edge --owner <owner>
```

The workflow signs only what the same run built. A tag in the registry can
be moved by anyone who can write to the packages, so the jobs hand each
other digests instead: each build job passes on the digest it pushed, the
publish job joins those, and the attest job signs the index the publish job
made. An image already in the registry counts as published only when its
attestation names this workflow, the commit and a GitHub-hosted runner.
Without one it is built again, and a release never puts its version tags on
it.

If the attest job fails, use **Re-run failed jobs** within a day, while the
run's digests are kept. A later run finds no provenance and builds the
image again.

The image and installer builds restore no [cache](ci.md#who-may-write-the-cache).
Only the push jobs hold `packages: write`. Only the attest job holds
`id-token: write` and `attestations: write`.

### Package descriptions

GitHub has no README per package: a package that belongs to a repository
always shows that repository's README. What each package can have of its own
is one plain-text description of at most 512 characters, shown under its name
([GitHub's documentation](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry#labelling-container-images)).

- **Images:** [`descriptions.json`](../../.github/actions/image-build/descriptions.json)
  beside the build action has one entry per image. A new image needs an
  entry, or its build fails.
- **Model packs:** `summary` in `scripts/model-packs/models.json`. The
  address the model was built from is added after it. A changed summary
  changes the pack's manifest, so pin the new digest too
  (`model_packs.py pin --write`). The model's files stay the same, and
  nodes download nothing again.

GitHub reads the description from the package's newest version, and for a
multi-arch image from the index, not from the images' labels. Storing the
attestation adds an index of its own (tagged `sha256-<digest>`), which then is
the newest version. So the workflows write the description on the image's
index and, last, on the attestation's index. If that last step fails, the run
only warns, and the page shows no description until the next publish.

### Making the packages public

The first publish creates each package as **private**, so `docker pull`
without signing in is refused. An organization owner makes each package
public once. A package appears only after its first publish: pushes to
`main` publish only `bookclerk-dev`, so `bookclerk` and `bookclerk-demo`
first appear after the nightly run or a manual run (see
[When it runs](#when-it-runs)).

1. Open `https://github.com/orgs/<owner>/packages/container/<image>/settings`
   (for example `https://github.com/orgs/bookclerk/packages/container/bookclerk/settings`).
2. Under **Danger Zone**, choose **Change visibility**, then **Public**.
3. Type the package name to confirm.
4. Repeat for `bookclerk-dev` and `bookclerk-demo`.

> [!NOTE]
> The organization setting that lets members create public packages
> (**Settings** > **Packages** > **Package creation**) only decides which
> visibilities new packages may get. It does not change packages that
> already exist.

> [!WARNING]
> GitHub does not let a public package go back to private. Later publishes
> keep the package's visibility, so this step is needed only once.

## Model packs

[`.github/workflows/model-packs.yml`](../../.github/workflows/model-packs.yml)
builds the embedding models the `embedder` plugin serves and the speech
models the optional `transcriber` plugin serves, and publishes
each as an OCI artifact, `ghcr.io/bookclerk/models/<model id>`. A model
pack is not part of a release package. Publishing only makes the packs
available: a node does not download them yet, and the plugin lists no
models until it does (see
[Model packs](../internals/model-packs.md)).

- The upstream files, and the digests the build must produce, are pinned
  in `scripts/model-packs/models.json`, with the text its
  [package page](#package-descriptions) shows. A build that produces other
  bytes fails, on a pull request as on `main`.
- The upstream files are cached under a key made of their pins, so a run
  downloads them only when a pin changes or the cache was evicted. A
  restored copy is measured against the pins like a download, and a
  download that fails with a server error or a broken connection is tried
  again after 5, 20 and 60 seconds.
- A pack `main` has already built, checked and found to be the pinned
  build is reused while the build recipe is unchanged, so the run skips
  the converter and the build. The recipe is `models.json`, the builder,
  its Python lock and the converter's build script; a pull request that
  changes any of them gets a full build. The check against the published model and the pin comparison run on a
  reused pack too, and on `main` the publish and attest jobs still run:
  publishing a pack the registry already holds uploads nothing.
- A model whose upstream files are over 1 GiB (`whisper-large-v3-turbo`)
  uses neither cache: every run downloads its files and builds its pack.
- A pull request that touches the builder, the pack layout, the tokenizer
  or the plugin builds and checks the model, once it is ready for
  review. A push to `main` on the same paths, and a manual run from
  `main`, also publish and attest them.
- The build job holds `contents: read`. The publish and attest jobs get
  `packages: write`: one uploads the pack, the other stores the
  attestation beside it in the registry. Only the attest job gets
  `id-token: write` and `attestations: write`.
- The first publish of a model creates its package, such as
  `models/bookclerk-a8m-1`, as private. An organization owner makes it public
  once, as for the images
  ([Making the packages public](#making-the-packages-public)); the
  settings page of that one is
  `https://github.com/orgs/bookclerk/packages/container/models%2Fbookclerk-a8m-1/settings`.
  The package that holds a model's own source files
  (`models/bookclerk-a8m-1-weights`, see
  [Source files kept in the registry](../internals/model-packs.md#source-files-kept-in-the-registry))
  is made public the same way, before the pull request that pins it
  can pass.

[Embedding model packs](../internals/model-packs.md) describes the build,
its checks and how to run it on a development machine.

## Desktop packages

The desktop app's packages (see
[Packages](ui/README.md#packages)) are built by
[`.github/workflows/desktop-packages.yml`](../../.github/workflows/desktop-packages.yml):
a `.deb` and an AppImage on Linux, an NSIS installer on Windows, and a
`.dmg` on macOS. Each is a full release build on its own runner. The Linux
job also builds the [server package](#server-package).

It writes to nothing but its own run. Two workflows call it:

- the images workflow, nightly and by hand on `main` (see
  [When it runs](#when-it-runs)), for each platform missing an installer
  archive for the commit;
- [`release-prepare.yml`](#preparing-a-release), for the commit a release is
  made from.

A pull request runs it only when it changes the workflow or the packaging
configuration (`tauri.packaging*.json`, `packaging/desktop/`,
`packaging/server/`, `packaging/systemd/`, `packaging/notices/`,
`packaging/platform/`, `packaging/smoke/`, `packaging/sign/`, and
`package.rs`, `server_package.rs`, `notices.rs`, `sbom.rs` and `signing.rs` in
`crates/bookclerk-dev/src/`).
CI's [desktop job](ci.md#desktop-job) covers the window's code on every pull
request. A change that breaks how the packaged app finds its runtime shows
up in the next nightly build.

Every build checks each expected installer format, then installs each package
on its runner and checks what it gives a person:

- `packaging/desktop/smoke.sh` (Linux and macOS) and `smoke.ps1` (Windows)
  run the `bookclerk` command as each package offers it, and open a new
  library through the packaged, jailed database plugin. The Windows script
  also checks that installing and uninstalling leave the rest of the user's
  `PATH` as it was. No window opens, since the runners have no screen.
- `packaging/platform/smoke.py` unpacks the platform archive on each system,
  starts `bookclerkd` from it and [uses a new library](#using-a-new-library),
  twice, then updates one and goes back. The desktop app holds the same
  programs.
- `packaging/server/smoke.sh` installs the server package and checks the
  service, as described [below](#server-package).
- Each script also looks for the
  [license files](licensing.md#license-files-in-packages) in what was
  installed.

It then uploads the packages as a workflow artifact named for the operating system and full commit SHA,
kept for 14 days. Nightly and manual main builds can reuse an unexpired
archive with a SHA-256 digest from a scheduled or manual image publish on
that revision. A failed macOS job can therefore be retried independently
of the Linux and Windows jobs and the container images.

The macOS and Windows packaging jobs use ThinLTO and 16 codegen units for
their Rust release builds; Linux keeps the release profile's fat LTO. With
fat LTO, a cold macOS build was still compiling the Tauri app when its
210-minute allowance expired
([log](https://github.com/Bookclerk/bookclerk/actions/runs/46623939059/job/142560594717)),
and so was a Windows build at 150 minutes
([log](https://github.com/Bookclerk/bookclerk/actions/runs/51471187792/job/159060586634)).
The macOS job also samples processes every minute, checks the DMG and
uploads the archive for the tested commit.

### Server package

`cargo package-server` builds `bookclerk-server_<version>_<arch>.deb`, for
Debian and Ubuntu computers without a screen. It depends on no webview. It
needs `dpkg-dev`, runs on 64-bit Linux only, and holds:

| Path                                        | What                                                                                                     |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `/usr/lib/bookclerk/`                       | The `cargo package-platform` bundle plus `ui/dist`                                                       |
| `/usr/bin/bookclerk`                        | The command on the service's library, run as the service's user (`packaging/server/bookclerk.sh`)        |
| `/usr/lib/systemd/system/bookclerkd.service` | The unit in `packaging/systemd/`                                                                        |
| `/usr/share/doc/bookclerk-server/`          | `copyright`, which names the license files in `/usr/lib/bookclerk/`, and `config.example.toml`           |

- **Installing** creates the `bookclerk` user and `/var/lib/bookclerk`, then
  enables and starts the service. The daemon's default address is loopback,
  so nothing beyond the computer reaches it.
- **Upgrading** restarts the service. A service the administrator disabled
  stays disabled.
- **Removing or purging** keeps `/var/lib/bookclerk`, which holds the
  library's key and may hold the books.
- It **conflicts** with the desktop app's package, `bookclerk`: both install
  `/usr/bin/bookclerk`, and a computer is one install.
- Its library dependencies come from `dpkg-shlibdeps`, so a package installs
  on the release it was built on or a newer one: Ubuntu 24.04 or Debian 13
  and later when built on Ubuntu 24.04.

`packaging/server/smoke.sh <package>` installs it on a throwaway computer
with systemd and checks all of this. It uses a new library, updates to the same
package under a higher version, goes back, removes and installs again, and
looks for the same book each time. The published packages are for x86-64.
To get one for a 64-bit Arm server, run `cargo package-server` on it.

### Using a new library

`packaging/smoke/library.py` does what a library's first owner does, through
the web API. The checks of the image, the platform archives and the server
package run it. Those of the desktop installers only start the installed
command (`version`, `library accounts`), since they install the same programs as
the archive:

1. **`first`**, on a new install: the web app is served, a wrong operator token
   is refused, the right one signs in, an Owner is created and signs in, and an
   audiobook the script makes itself is uploaded, stored and listed.
2. **`again`**, after a restart, an update or a return to an earlier version:
   the same Owner signs in with the same password and finds the same book, with
   the same bytes on disk.

It takes the jailed database, storage and media helpers to pass, so a package
that lacks one, or can't confine it, fails.

**Updates.** `packaging/docker/upgrade.sh <older image> <newer image>` starts
the newer image on the library the older one made. The
[Docker image workflow](ci.md#other-workflows) runs it from the published
image to the pull request's, and a release from `latest`. Before the first
release the older image is `edge`, and a pull request may change the database
layout, which no build reshapes
([schema versioning](../adr/schema-versioning.md)). Then the script expects the
newer image to refuse, and the older one to still open the library. From the
first release on, a refusal fails the check.

`packaging/platform/smoke.py <archive> [<older archive>]` does the same with
the platform archive on each system, from the latest release's archive. Before
the first release a second copy of the new archive stands in for it.

Both then **go back**: the older version starts on the updated library and must
find the book. It may refuse only when the newer version changed the released
layout, which the check reports as a notice, since a
[recovery point](../server/install.md#going-back-to-an-earlier-version) is the
way back then.

### No build cache

The package builds keep no Rust cache. Three release caches would not fit
beside CI's caches in the repository's 10 GB, and a nightly build has no
one waiting on it.

## Release tags

Publishing a release starts the image publish, the docs publish, the
website deploy and the Audiobookshelf integration test, each for the
commit the release's `v*` tag names. Those runs use that commit's own copy
of each workflow, so whoever can create or move a `v*` tag decides what
gets built, signed and published as a release. Three layers keep that to
reviewed code:

1. **Rulesets.** Only repository administrators may create a `v*` tag,
   and nobody may move or delete one. The automation App can write
   contents, but it can't tag a release. To set them up, run this once
   as an administrator, with your own GitHub CLI login:

   ```bash
   bash scripts/setup-release-rulesets.sh Bookclerk/bookclerk
   ```

   It creates, or updates in place, the **Release tags: creators** and
   **Release tags: history** rulesets. An administrator still publishes
   releases from the web UI as before, since that creates the tag.
2. **Immutable releases.** Turn on **Settings → General → Releases →
   Enable release immutability**, so a published release's tag and assets
   can't change afterwards.
3. **The commit must be on `main`.** The image and docs publishes start
   with [`.github/actions/release-on-main`](../../.github/actions/release-on-main/action.yml),
   which fails unless the default branch contains the release's commit.
   The website deploy builds its code from the default branch and takes
   only the release's `docs/` pages from the tag.

> [!NOTE]
> The check in step 3 runs from the tagged commit's own workflow, so it
> catches a tag put on the wrong commit by mistake, not a forged one: a
> commit written to drop the check would skip it. The rulesets are the
> control that stops that.

## Preparing a release

[`.github/workflows/release-prepare.yml`](../../.github/workflows/release-prepare.yml)
builds, tests and gathers everything a release ships before anything is
published. A failed check leaves nothing to publish.

1. Set the version in `Cargo.toml` and let that commit land on `main`.
2. Run the **Publish images** workflow on that commit, or wait for the nightly
   run. The release tags those images; it does not build others.
3. Rehearse. This changes nothing outside the run:

   ```sh
   gh workflow run release-prepare.yml -f version=<version>
   ```

4. When the rehearsal passes, create the draft:

   ```sh
   gh workflow run release-prepare.yml -f version=<version> -f draft=true
   ```

5. Read the run and the draft on the repository's **Releases** page. Write what
   changed, then choose **Publish release**. That creates the tag, so an
   administrator does it (see [Release tags](#release-tags)).

The run:

- refuses a commit that is not on `main`, a version other than
  `Cargo.toml`'s, and a version already tagged;
- pulls the commit's `bookclerk` image by digest on amd64 and arm64, after
  checking its provenance, uses a new library with it and updates one from the
  published image. A rehearsal on a commit without published images warns and
  skips this; a draft is refused;
- builds and checks the [packages](#desktop-packages) on all three systems;
- runs the tests a release waits for by name
  (`scripts/ci/release-blockers.sh`): a refused settings change keeps what
  someone else saved, and moving or deleting a file never takes the one that
  replaced it. The run is the record that they passed on that commit;
- gathers the files with `scripts/release_assets.py`, which fails when one is
  missing, doubled, empty or unexpected, and writes `SHA256SUMS`.

With `draft=true`, one more job signs a provenance attestation for each file
and creates the draft. Only that job can write to a release.

| File of a release | What |
| --- | --- |
| `Bookclerk_<version>_…` | The desktop app: `.deb`, AppImage, Windows installer and `.dmg` |
| `bookclerk-server_<version>_amd64.deb` | The server package |
| `bookclerk-platform-<version>-<target>` | The platform archive for each system |
| `bookclerk-<version>-<target>.cdx.json` | The bill of materials of the packages for that system |
| `bookclerk-<version>-images.json` | The digest of each container image that was tested. A rehearsal without images leaves it out |
| `SHA256SUMS` | The digest of every other file |

Publishing starts the image workflow. Before the images get the version's tags,
`scripts/ci/verify-release.sh` downloads the release's files and checks that
`release-prepare.yml` made them from that commit and that none was changed,
added or left out. A release put together any other way gets no image tags. The
tags then go on the images `bookclerk-<version>-images.json` names, after
another check of their provenance. If one is gone, the workflow fails: it never
builds another in its place.

### Signing

The first release ships without platform certificates: Windows and macOS warn
before the first start. The provenance attestations above are signed, and say
where a file was built, but neither system reads them. The packaging is ready
for certificates later:

- **Programs inside a package** are signed by `cargo package-platform`
  (`crates/bookclerk-dev/src/signing.rs`), before a plugin's receipt and the
  archive record their digests. The Tauri CLI signs only the app and the
  installer around them.
- **macOS**: every program gets the hardened runtime, which notarization asks
  for, and only `workerd` may compile code while it runs
  (`packaging/sign/workerd.entitlements`). `APPLE_SIGNING_IDENTITY` names the
  certificate. Without it the signatures are ad hoc: they name nobody, and
  macOS still warns, but each build runs under the rules a signed one will.
- **Windows**: `BOOKCLERK_WINDOWS_SIGN_THUMBPRINT` names a certificate in the
  user's store, and `BOOKCLERK_WINDOWS_SIGN_TIMESTAMP_URL` a time-stamping
  server. A pull request that changes the packaging signs with a certificate
  made for that run, which only its runner trusts.
- **Linux**: packages carry no signature inside. `SHA256SUMS` and the
  attestations cover them.

`packaging/sign/verify.sh` (macOS) and `packaging/sign/verify.ps1` (Windows)
check every program of the archive and of the installed app, and fail when one
is unsigned or changed. The Windows check always compares the signer with the
certificate it is given. The macOS one does so only with
`APPLE_SIGNING_IDENTITY` set, since an ad hoc signature names nobody. Still to come with the
certificates: their secrets in the release workflow, and notarizing the
platform archive for macOS (the Tauri CLI notarizes the app).

## Next steps

- [`crates/bookclerk-dev/README.md`](../../crates/bookclerk-dev/README.md):
  the development workflow aliases.
- [Plugin registry](../plugins/registry.md): the crates.io taxonomy.
- [Repository automation](automation.md): the jobs that build and bump
  these.
